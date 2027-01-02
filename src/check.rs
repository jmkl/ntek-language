//! Static type checker (spec §13).
//!
//! Runs before any execution. Passes:
//!   1. collect `json Name = {..};` schemas (two-phase, so they can refer to each other)
//!   2. collect function signatures (so calls may precede definitions)
//!   3. walk top-level items in order, checking bodies with a scope stack
//!
//! Besides accepting/rejecting, the checker records side tables the
//! interpreter relies on (keyed by source span, see [`expr_key`]):
//!   - `coercions`:    runtime conversions (int -> float, null -> none,
//!                     T -> some, T -> ok, option -> json)
//!   - `object_types`: object literals that instantiate a named schema
//!
//! Current limits: fail-fast (first error only); functions and `json`
//! declarations are only allowed at the top level.

use std::collections::{HashMap, HashSet};

use crate::ast::*;
use crate::error::{Error, Result};
use crate::host::HostRegistry;
use crate::span::Span;
use crate::types::{EnumSchema, FnSig, ObjectSchema, ParamSig, Type, VariantFields, VariantSchema};

/// Identifies an expression node by its source byte range.
pub type ExprKey = (usize, usize);

/// The map type for hot interpreter lookups: `FxHashMap` when the
/// `fast-hash` feature is on (spans and identifiers are not
/// attacker-chosen keys, so SipHash's collision resistance is not
/// needed), plain `HashMap` otherwise.
#[cfg(feature = "fast-hash")]
pub type FastMap<K, V> = rustc_hash::FxHashMap<K, V>;
#[cfg(not(feature = "fast-hash"))]
pub type FastMap<K, V> = std::collections::HashMap<K, V>;

pub fn expr_key(e: &Expr) -> ExprKey {
    (e.span.start, e.span.end)
}

/// Names that user code may not define as functions.
/// Built-ins a script may shadow with its own function (or the app with a
/// host function of the same name).
pub const SOFT_BUILTINS: &[&str] = &[
    "abs",
    "min",
    "max",
    "floor",
    "ceil",
    "round",
    "sqrt",
    "pow",
    "sin",
    "cos",
    "atan2",
    "rand",
    "rand_int",
    "rand_range",
    "rand_float",
    "base64_encode",
    "base64_decode",
    "hex_encode",
    "hex_decode",
    "utf8_bytes",
    "utf8_from_bytes",
    "map",
    "filter",
    "fold",
    "sort_by",
    "spawn",
    "sleep_ms",
];

const BUILTIN_FNS: &[&str] = &[
    "format",
    "fmt",
    "str",
    "print",
    "write",
    "flush",
    "typeof",
    "int",
    "float",
    "json_parse",
    "serialize",
    "serialize_pretty",
    "decode",
    "deserialize",
    "ord",
    "chr",
];

/// Built-in method names per type family: a user method must not reuse
/// one (`fn vec::len` would silently shadow `len` for every vec).
const VEC_METHODS: &[&str] = &[
    "len", "is_empty", "push", "pop", "insert", "remove", "reverse", "sort", "extend", "clear",
    "contains", "index_of", "first", "last", "get", "slice", "join", "map", "filter", "fold",
    "sort_by",
];
const STR_METHODS: &[&str] = &[
    "len",
    "is_empty",
    "is_digit",
    "is_alphabet",
    "is_alnum",
    "is_whitespace",
    "is_upper",
    "is_lower",
    "to_upper",
    "to_lower",
    "trim",
    "trim_start",
    "trim_end",
    "contains",
    "starts_with",
    "ends_with",
    "find",
    "replace",
    "split",
    "chars",
    "slice",
    "repeat",
    "to_int",
    "to_float",
    "find_pat",
    "match_pat",
    "captures",
    "matches",
];
const JSON_METHODS: &[&str] = &[
    "len", "keys", "values", "has", "get", "remove", "push", "is_null", "as_int", "as_float",
    "as_str", "as_bool", "as_vec",
];

/// The built-in methods a method prefix (`vec`, `str`, a schema name, ...)
/// already provides, if any.
fn builtin_methods(type_name: &str, info: &TypeInfo) -> Option<&'static [&'static str]> {
    match type_name {
        "vec" => Some(VEC_METHODS),
        "str" => Some(STR_METHODS),
        "json" => Some(JSON_METHODS),
        "option" | "result" => Some(&["unwrap_or"]),
        "task" => Some(&["join", "join_timeout", "cancel"]),
        // A schema value is json and keeps the json methods.
        _ if info.objects.contains_key(type_name) => Some(JSON_METHODS),
        _ => None,
    }
}

/// Everything later stages need to know about a checked program.
#[derive(Debug, Default)]
pub struct TypeInfo {
    pub enums: HashMap<String, EnumSchema>,
    /// `match` patterns that are a bare enum variant rather than a variable.
    pub variant_patterns: HashSet<ExprKey>,
    pub objects: HashMap<String, ObjectSchema>,
    pub functions: FastMap<String, FnSig>,
    /// Runtime conversions attached to expressions, keyed by span:
    /// a bit set of `COERCE_*` (int -> float, null -> none, T -> some,
    /// T -> ok, option -> json). One map so the interpreter does a
    /// single lookup per evaluated expression instead of one per
    /// conversion kind.
    pub coercions: FastMap<ExprKey, u8>,
    pub object_types: HashMap<ExprKey, String>,
    /// Target type of each `decode<T>(..)` / `deserialize<T>(..)` expression.
    pub decode_types: HashMap<ExprKey, Type>,
    /// Resolved signature of each lambda expression, keyed by span.
    pub fn_types: HashMap<ExprKey, Type>,
    /// `for i, x in vec` statements (index/element) as opposed to
    /// `for key, value in json` (keyed by the statement's source range).
    pub foreach_indexed: HashSet<ExprKey>,
    /// Named-argument binding for script-function calls: for each
    /// call (keyed by span), parameter index -> source argument index
    /// (`None` = filled from the parameter's default at runtime).
    pub call_orders: HashMap<ExprKey, Vec<Option<usize>>>,
    /// Names of opaque host-defined types registered by the host.
    pub host_types: HashSet<String>,
    /// Declared types of `@global` declarations, by name. The engine
    /// store checks a persisted value against this before seeding.
    pub global_types: HashMap<String, Type>,
    /// Names declared with `@js name(...) { ... }@`.
    pub js_names: HashSet<String>,
    /// Per-file module bindings (from the program), indexed by
    /// file id — used to resolve qualified paths and type names.
    /// All declaration maps above are keyed by canonical
    /// module-qualified names (`""` prefix for the root script).
    pub modules: Vec<ModuleInfo>,
    /// `Path` expressions resolved to an enum's canonical name,
    /// keyed by source span (the interpreter only needs the
    /// canonical enum identity for the value it builds).
    pub paths: HashMap<ExprKey, String>,
    /// `Path` expressions resolved to a non-enum item's canonical
    /// key (a module's `let`/`const`/`@global` value).
    pub item_paths: HashMap<ExprKey, String>,
    /// `defer` expressions mapped to the callee's resolved
    /// canonical name (module-qualified for script functions,
    /// bare for host/builtin functions) — the name the captured
    /// `Value::Deferred` carries to the host.
    pub defer_names: HashMap<ExprKey, String>,
    /// Method calls resolved to a schema method (`fn Point::len`),
    /// keyed by the call's span: the interpreter calls that function
    /// with the receiver as first argument instead of a built-in method.
    pub method_calls: FastMap<ExprKey, String>,
}

/// `coercions` flags: an int stored in a float slot.
pub const COERCE_FLOAT: u8 = 1;
/// `coercions` flags: `null` stored where `none` is expected.
pub const COERCE_NULL_NONE: u8 = 2;
/// `coercions` flags: a `T` stored where `some(T)` is expected.
pub const COERCE_WRAP_SOME: u8 = 4;
/// `coercions` flags: a `T` stored where `ok(T)` is expected.
pub const COERCE_WRAP_OK: u8 = 8;
/// `coercions` flags: an `option<T>` stored in a dynamic `json` slot,
/// taking its JSON form (`some(v)` -> `v`, `none` -> `null`).
pub const COERCE_OPTION_JSON: u8 = 16;

impl TypeInfo {
    /// Attach a runtime conversion to an expression.
    fn coerce_flag(&mut self, key: ExprKey, flag: u8) {
        *self.coercions.entry(key).or_insert(0) |= flag;
    }
}

pub fn check(program: &Program, host: &HostRegistry) -> Result<TypeInfo> {
    let (info, errors) = check_all(program, host);
    match errors.into_iter().next() {
        Some(e) => Err(e),
        None => Ok(info),
    }
}

/// Like [`check`], but recovers between top-level declarations: one
/// error is collected per broken declaration/statement instead of
/// bailing on the first. Errors *within* a declaration still stop at
/// the first problem inside it. Used by the LSP and `ntek check`;
/// plain compilation keeps first-error semantics via [`check`].
pub fn check_all(program: &Program, host: &HostRegistry) -> (TypeInfo, Vec<Error>) {
    let mut c = Checker {
        host,
        info: TypeInfo::default(),
        scopes: vec![HashMap::new()],
        ret: None,
        loop_depth: 0,
        lambda_rets: Vec::new(),
        errors: Vec::new(),
    };
    c.info.host_types = host.type_names().cloned().collect();
    c.info.modules = if program.modules.is_empty() {
        vec![ModuleInfo::default()]
    } else {
        program.modules.clone()
    };
    c.collect_enums(program);
    c.collect_objects(program);
    c.collect_functions(program);
    c.collect_js(program);
    for stmt in &program.items {
        match &stmt.kind {
            StmtKind::Object(_) | StmtKind::Enum(_) | StmtKind::Js(_) => {}
            StmtKind::Fn(f) => {
                if let Err(e) = c.check_fn(f) {
                    c.errors.push(e);
                    c.reset_item_state();
                }
            }
            StmtKind::Var(v) => {
                if let Err(e) = c.check_stmt(stmt) {
                    c.errors.push(e);
                    c.reset_item_state();
                    // Bind the name(s) anyway (as dynamic json) so later
                    // uses don't cascade "unknown variable" errors.
                    for name in v.names() {
                        let key = c.own_key(name.span, &name.name);
                        c.scopes[0].entry(key).or_insert(VarInfo {
                            ty: Type::Json,
                            mutable: v.mutable,
                        });
                    }
                }
            }
            _ => {
                if let Err(e) = c.check_stmt(stmt) {
                    c.errors.push(e);
                    c.reset_item_state();
                }
            }
        }
    }
    let errors = std::mem::take(&mut c.errors);
    (c.info, errors)
}

/// Canonical candidate keys for a bare item name referenced from
/// file `file`: the file's own module key first, then a selective
/// import, then (root script only) the bare name.
fn item_candidates(modules: &[ModuleInfo], file: u16, name: &str) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(m) = modules.get(file as usize) {
        if !m.prefix.is_empty() {
            out.push(format!("{}::{name}", m.prefix));
        }
        if let Some(sel) = m.selective.get(name) {
            out.push(sel.clone());
        }
        if m.prefix.is_empty() {
            out.push(name.to_string());
        }
    } else if file == 0 {
        out.push(name.to_string());
    }
    out
}

/// Canonical key for a qualified path string (`mod::Item`,
/// `mod::sub::Item`) referenced from file `file`, if its first
/// segment is a module binding of that file.
fn qualified_key(modules: &[ModuleInfo], file: u16, path: &str) -> Option<String> {
    let (first, rest) = path.split_once("::")?;
    let m = modules.get(file as usize)?;
    let prefix = m.bindings.get(first)?;
    Some(format!("{prefix}::{rest}"))
}

/// Resolve a syntactic type to a semantic one.
pub fn resolve_type(te: &TypeExpr, info: &TypeInfo) -> Result<Type> {
    match &te.kind {
        TypeExprKind::Named(name) => {
            if let Some(prim) = Type::from_primitive_name(name) {
                return Ok(prim);
            }
            let keys: Vec<String> = if name.contains("::") {
                qualified_key(&info.modules, te.span.file, name)
                    .into_iter()
                    .collect()
            } else {
                item_candidates(&info.modules, te.span.file, name)
            };
            for key in &keys {
                if info.enums.contains_key(key) {
                    return Ok(Type::Enum(key.clone()));
                }
                if info.objects.contains_key(key) {
                    return Ok(Type::Object(key.clone()));
                }
            }
            if !name.contains("::") && info.host_types.contains(name) {
                Ok(Type::Host(name.clone()))
            } else {
                Err(Error::type_error(format!("unknown type `{name}`"), te.span))
            }
        }
        TypeExprKind::Task(inner) => Ok(Type::Task(Box::new(resolve_type(inner, info)?))),
        TypeExprKind::Vec(inner) => Ok(Type::Vec(Box::new(resolve_type(inner, info)?))),
        TypeExprKind::Option(inner) => Ok(Type::Option(Box::new(resolve_type(inner, info)?))),
        TypeExprKind::Result(ok, err) => Ok(Type::Result(
            Box::new(resolve_type(ok, info)?),
            Box::new(resolve_type(err, info)?),
        )),
        TypeExprKind::Tuple(elems) => Ok(Type::Tuple(
            elems
                .iter()
                .map(|t| resolve_type(t, info))
                .collect::<Result<Vec<_>>>()?,
        )),
        TypeExprKind::Function { params, ret } => Ok(Type::Function(
            params
                .iter()
                .map(|p| resolve_type(p, info))
                .collect::<Result<Vec<_>>>()?,
            Box::new(resolve_type(ret, info)?),
        )),
    }
}

// ---------------------------------------------------------------------------

struct VarInfo {
    ty: Type,
    mutable: bool,
}

struct Checker<'a> {
    host: &'a HostRegistry,
    info: TypeInfo,
    scopes: Vec<HashMap<String, VarInfo>>,
    /// `Some(ret)` while checking a function body, `None` at script level.
    ret: Option<Type>,
    /// Nesting depth of loops currently being checked (`break`/`continue`).
    loop_depth: usize,
    /// One slot per enclosing block lambda checked without an expected
    /// return type: `check_return` records the first `return` expression's
    /// type there, and that becomes the lambda's return type.
    lambda_rets: Vec<Option<Type>>,
    /// Collected errors (one per broken declaration; see [`check_all`]).
    errors: Vec<Error>,
}

fn terr(message: impl Into<String>, span: Span) -> Error {
    Error::type_error(message, span)
}

impl<'a> Checker<'a> {
    // ---- pass 1 & 2: declarations ----------------------------------------

    fn collect_enums(&mut self, program: &Program) {
        let reserved = |name: &str| {
            Type::from_primitive_name(name).is_some()
                || matches!(name, "vec" | "option" | "result" | "task")
        };
        // Pass 1: reserve every enum name, so a variant's field type can
        // name its own enum (recursive values) or one declared later.
        for stmt in &program.items {
            if let StmtKind::Enum(en) = &stmt.kind {
                let name = &en.name.name;
                let key = self.own_key(en.name.span, name);
                if key == *name && reserved(name) {
                    self.errors.push(terr(
                        format!("`{name}` is a reserved type name"),
                        en.name.span,
                    ));
                    continue;
                }
                if self.info.enums.contains_key(&key) {
                    self.errors.push(terr(
                        format!("type `{name}` is already declared"),
                        en.name.span,
                    ));
                    continue;
                }
                self.info.enums.insert(
                    key.clone(),
                    EnumSchema {
                        name: key,
                        variants: Vec::new(),
                    },
                );
            }
        }
        // Pass 2: resolve the variants and their field types.
        let mut done: HashSet<String> = HashSet::new();
        for stmt in &program.items {
            if let StmtKind::Enum(en) = &stmt.kind {
                let name = &en.name.name;
                let key = self.own_key(en.name.span, name);
                if !done.insert(key.clone()) {
                    continue; // duplicate declaration: reported in pass 1
                }
                if key == *name && reserved(name) {
                    continue; // reported in pass 1
                }
                let mut variants = Vec::new();
                for v in &en.variants {
                    let has_named = v.fields.iter().any(|f| f.name.is_some());
                    let has_tuple = v.fields.iter().any(|f| f.name.is_none());
                    if has_named && has_tuple {
                        self.errors.push(terr(
                            format!(
                                "variant `{}` cannot mix tuple and named fields",
                                v.name.name
                            ),
                            v.name.span,
                        ));
                        continue;
                    }
                    let shape = if v.fields.is_empty() {
                        VariantFields::Unit
                    } else if has_named {
                        let mut named = Vec::with_capacity(v.fields.len());
                        let mut ok = true;
                        for f in &v.fields {
                            let n = f.name.as_ref().expect("named checked above").name.clone();
                            match resolve_type(&f.ty, &self.info) {
                                Ok(t) => named.push((n, t)),
                                Err(e) => {
                                    self.errors.push(e);
                                    ok = false;
                                    break;
                                }
                            }
                        }
                        if !ok {
                            continue;
                        }
                        VariantFields::Named(named)
                    } else {
                        let mut tuple = Vec::with_capacity(v.fields.len());
                        let mut ok = true;
                        for f in &v.fields {
                            match resolve_type(&f.ty, &self.info) {
                                Ok(t) => tuple.push(t),
                                Err(e) => {
                                    self.errors.push(e);
                                    ok = false;
                                    break;
                                }
                            }
                        }
                        if !ok {
                            continue;
                        }
                        VariantFields::Tuple(tuple)
                    };
                    variants.push(VariantSchema {
                        name: v.name.name.clone(),
                        fields: shape,
                    });
                }
                self.info.enums.insert(
                    key.clone(),
                    EnumSchema {
                        name: key,
                        variants,
                    },
                );
            }
        }
    }

    fn collect_objects(&mut self, program: &Program) {
        // Register every name first so schemas can reference each other.
        for stmt in &program.items {
            if let StmtKind::Object(o) = &stmt.kind {
                let name = &o.name.name;
                let key = self.own_key(o.name.span, name);
                if key == *name
                    && (Type::from_primitive_name(name).is_some()
                        || matches!(name.as_str(), "vec" | "option" | "result" | "task"))
                {
                    self.errors.push(terr(
                        format!("`{name}` is a reserved type name"),
                        o.name.span,
                    ));
                    continue;
                }
                if self.info.objects.contains_key(&key) || self.info.enums.contains_key(&key) {
                    self.errors.push(terr(
                        format!("type `{name}` is already declared"),
                        o.name.span,
                    ));
                    continue;
                }
                self.info.objects.insert(
                    key.clone(),
                    ObjectSchema {
                        name: key,
                        fields: Vec::new(),
                    },
                );
            }
        }
        // Then resolve field types (failed fields become dynamic json
        // so the schema stays usable and errors do not cascade).
        for stmt in &program.items {
            if let StmtKind::Object(o) = &stmt.kind {
                let mut fields: Vec<(String, Type)> = Vec::new();
                for f in &o.fields {
                    if fields.iter().any(|(n, _)| *n == f.name.name) {
                        self.errors.push(terr(
                            format!("duplicate field `{}` in `{}`", f.name.name, o.name.name),
                            f.name.span,
                        ));
                        continue;
                    }
                    match self.resolve_value(&f.ty) {
                        Ok(ty) => fields.push((f.name.name.clone(), ty)),
                        Err(e) => {
                            self.errors.push(e);
                            fields.push((f.name.name.clone(), Type::Json));
                        }
                    }
                }
                let key = self.own_key(o.name.span, &o.name.name);
                if let Some(schema) = self.info.objects.get_mut(&key) {
                    schema.fields = fields;
                }
            }
        }
    }

    fn collect_functions(&mut self, program: &Program) {
        for stmt in &program.items {
            let StmtKind::Fn(f) = &stmt.kind else {
                continue;
            };
            let name = &f.name.name;
            let key = self.own_key(f.name.span, name);
            if key == *name
                && (BUILTIN_FNS.contains(&name.as_str()) || self.host.get(name).is_some())
            {
                self.errors.push(terr(
                    format!("`{name}` conflicts with a built-in or host function"),
                    f.name.span,
                ));
                continue;
            }
            if self.info.functions.contains_key(&key) {
                self.errors.push(terr(
                    format!("function `{name}` is already declared"),
                    f.name.span,
                ));
                continue;
            }
            // A method must not reuse a built-in method name of its type:
            // `fn vec::len` would silently shadow `len` for every vec.
            if let Some((type_name, method)) = key.rsplit_once("::") {
                if let Some(builtin) = builtin_methods(type_name, &self.info) {
                    if builtin.contains(&method) {
                        self.errors.push(terr(
                            format!(
                                "method `{key}` conflicts with the built-in `{type_name}` method `{method}`; rename it"
                            ),
                            f.name.span,
                        ));
                        continue;
                    }
                }
            }

            // Failed pieces become dynamic json placeholders so the
            // signature (and parameter count) stays aligned for the
            // body check and for callers, without cascading errors.
            let mut params: Vec<ParamSig> = Vec::new();
            for p in &f.params {
                if params.iter().any(|q| q.name == p.name.name) {
                    self.errors.push(terr(
                        format!("duplicate parameter `{}`", p.name.name),
                        p.name.span,
                    ));
                }
                let ty = match self.resolve_value(&p.ty) {
                    Ok(ty) => ty,
                    Err(e) => {
                        self.errors.push(e);
                        Type::Json
                    }
                };
                params.push(ParamSig {
                    name: p.name.name.clone(),
                    ty,
                    has_default: p.default.is_some(),
                });
            }
            let ret = match &f.ret {
                Some(t) => match resolve_type(t, &self.info) {
                    Ok(ty) if ty == Type::Void || !contains_void(&ty) => ty,
                    Ok(_) => {
                        self.errors
                            .push(terr("`void` cannot be nested inside another type", t.span));
                        Type::Json
                    }
                    Err(e) => {
                        self.errors.push(e);
                        Type::Json
                    }
                },
                None => Type::Void,
            };
            self.info.functions.insert(
                key.clone(),
                FnSig {
                    name: key,
                    params,
                    ret,
                },
            );
        }
    }

    /// `@js` declarations get a signature returning `js` and a
    /// function-typed binding in the global scope, so calls check
    /// like function-value calls (positional, no labels) and the bare
    /// name can be passed to `serialize(..)`. Bodies are raw text and
    /// are not checked.
    fn collect_js(&mut self, program: &Program) {
        for stmt in &program.items {
            let StmtKind::Js(j) = &stmt.kind else {
                continue;
            };
            let name = &j.name.name;
            let key = self.own_key(j.name.span, name);
            if key == *name
                && (BUILTIN_FNS.contains(&name.as_str()) || self.host.get(name).is_some())
            {
                self.errors.push(terr(
                    format!("`{name}` conflicts with a built-in or host function"),
                    j.name.span,
                ));
                continue;
            }
            if self.info.functions.contains_key(&key) {
                self.errors.push(terr(
                    format!("function `{name}` is already declared"),
                    j.name.span,
                ));
                continue;
            }
            let mut params: Vec<ParamSig> = Vec::new();
            for p in &j.params {
                if params.iter().any(|q| q.name == p.name.name) {
                    self.errors.push(terr(
                        format!("duplicate parameter `{}`", p.name.name),
                        p.name.span,
                    ));
                }
                let ty = match self.resolve_value(&p.ty) {
                    Ok(ty) => ty,
                    Err(e) => {
                        self.errors.push(e);
                        Type::Json
                    }
                };
                params.push(ParamSig {
                    name: p.name.name.clone(),
                    ty,
                    has_default: false,
                });
            }
            let param_tys: Vec<Type> = params.iter().map(|p| p.ty.clone()).collect();
            self.info.js_names.insert(key.clone());
            self.info.functions.insert(
                key.clone(),
                FnSig {
                    name: key.clone(),
                    params,
                    ret: Type::Js,
                },
            );
            self.scopes[0].entry(key).or_insert(VarInfo {
                ty: Type::Function(param_tys, Box::new(Type::Js)),
                mutable: false,
            });
        }
    }

    /// A type that may describe a stored value (anything but `void`).
    fn resolve_value(&self, te: &TypeExpr) -> Result<Type> {
        let ty = resolve_type(te, &self.info)?;
        if contains_void(&ty) {
            Err(terr("`void` cannot be used as a value type", te.span))
        } else {
            Ok(ty)
        }
    }

    // ---- pass 3: bodies -----------------------------------------------------

    fn check_fn(&mut self, f: &FnDecl) -> Result<()> {
        let key = self.own_key(f.name.span, &f.name.name);
        let Some(sig) = self.info.functions.get(&key).cloned() else {
            return Err(terr("internal error: missing signature", f.name.span));
        };

        // Defaults are checked in the global scope only.
        for (p, ps) in f.params.iter().zip(&sig.params) {
            if let Some(d) = &p.default {
                self.check_expr_to(d, &ps.ty, "default argument")?;
            }
        }

        let mut scope = HashMap::new();
        for ps in &sig.params {
            scope.insert(
                ps.name.clone(),
                VarInfo {
                    ty: ps.ty.clone(),
                    mutable: true,
                },
            );
        }
        self.scopes.push(scope);
        let saved = self.ret.replace(sig.ret.clone());
        let result = if sig.ret == Type::Void {
            self.check_block(&f.body)
        } else {
            self.check_block_value(&f.body, &sig.ret.clone())
                .map_err(|e| {
                    // Keep the familiar message for a body that simply never
                    // produces the return value.
                    if e.message.starts_with("expected a `") {
                        terr(
                            format!(
                                "function `{}` must return `{}` on every path",
                                f.name.name, sig.ret
                            ),
                            e.span.unwrap_or(f.name.span),
                        )
                    } else {
                        e
                    }
                })
        };
        self.ret = saved;
        self.scopes.pop();
        result
    }

    /// Check a block whose final statement must produce `expected` (a
    /// function body or a branch used as a value): earlier statements
    /// check normally; the last one is a tail expression, an `if`/`match`
    /// used as a value, or must return on every path.
    fn check_block_value(&mut self, b: &Block, expected: &Type) -> Result<()> {
        // A `void` block needs no value on its tail.
        if *expected == Type::Void {
            return self.check_block(b);
        }
        self.scopes.push(HashMap::new());
        let r = self.check_block_value_inner(b, expected);
        self.scopes.pop();
        r
    }

    fn check_block_value_inner(&mut self, b: &Block, expected: &Type) -> Result<()> {
        let Some((last, rest)) = b.stmts.split_last() else {
            return Err(terr(
                format!("expected a `{expected}` value, found an empty block"),
                b.span,
            ));
        };
        for s in rest {
            self.check_stmt(s)?;
        }
        if self.check_tail(last, expected)? {
            return Ok(());
        }
        self.check_stmt(last)?;
        if stmt_returns(last) {
            return Ok(());
        }
        Err(terr(
            format!("expected a `{expected}` value on every path"),
            last.span,
        ))
    }

    /// Check `s` as the value-producing tail of a block, if it can be
    /// one. Returns whether it was handled.
    fn check_tail(&mut self, s: &Stmt, expected: &Type) -> Result<bool> {
        match &s.kind {
            StmtKind::TailExpr(e) => {
                self.check_expr_to(e, expected, "return value")?;
                Ok(true)
            }
            StmtKind::If(i)
                if *expected != Type::Void
                    && matches!(i.cond, IfCond::Expr(_))
                    && i.else_branch.is_some() =>
            {
                self.check_if_value(i, expected)?;
                Ok(true)
            }
            StmtKind::Match { scrutinee, arms }
                if *expected != Type::Void
                    && arms.iter().all(|a| matches!(a.body, ArmBody::Expr(_))) =>
            {
                let got = self.check_match(s.span, scrutinee, arms, true, Some(expected))?;
                if !expected.accepts(&got) {
                    if *expected == Type::Float && got == Type::Int {
                        for a in arms {
                            if let ArmBody::Expr(body) = &a.body {
                                self.info.coerce_flag(expr_key(body), COERCE_FLOAT);
                            }
                        }
                    } else {
                        return Err(terr(
                            format!("return value: expected `{expected}`, found `{got}`"),
                            s.span,
                        ));
                    }
                }
                Ok(true)
            }
            StmtKind::Block(b) if *expected != Type::Void => {
                self.check_block_value(b, expected)?;
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    /// `if cond { .. } else { .. }` in value position: both branches must
    /// produce `expected` (or return), and an `else` is required.
    fn check_if_value(&mut self, i: &IfStmt, expected: &Type) -> Result<()> {
        self.check_if_expr(i, Some(expected)).map(|_| ())
    }

    /// `if` used as an expression (`let x = if c { 1 } else { 2 };`).
    /// With an expected type each branch is checked against it; without,
    /// both branch tail types are inferred and unified. A branch that
    /// returns on every path contributes no value type.
    fn check_if_expr(&mut self, i: &IfStmt, expected: Option<&Type>) -> Result<Type> {
        let IfCond::Expr(cond) = &i.cond else {
            return Err(terr(
                "`if let` cannot be used as a value",
                i.then_block.span,
            ));
        };
        self.check_cond(cond)?;
        let Some(else_branch) = i.else_branch.as_deref() else {
            return Err(terr(
                "an `if` used as a value needs an `else`",
                i.then_block.span,
            ));
        };
        let unify = |a: Option<Type>, b: Option<Type>, span: Span| -> Result<Type> {
            match (a, b) {
                (None, None) => Ok(Type::Void),
                (Some(t), None) | (None, Some(t)) => Ok(t),
                (Some(x), Some(y)) if x == y => Ok(x),
                (Some(x), Some(y)) if x == Type::Json => {
                    let _ = y;
                    Ok(x)
                }
                (Some(x), Some(y)) if y == Type::Json => {
                    let _ = x;
                    Ok(y)
                }
                (Some(x), Some(y)) => Err(terr(
                    format!(
                        "`if` branches have incompatible types `{x}` and `{y}`; annotate the binding"
                    ),
                    span,
                )),
            }
        };
        match expected {
            Some(t) => {
                let t = t.clone();
                self.check_block_value(&i.then_block, &t)?;
                match else_branch {
                    ElseBranch::Block(b) => self.check_block_value(b, &t)?,
                    ElseBranch::If(inner) => {
                        self.check_if_expr(inner, Some(&t))?;
                    }
                }
                Ok(t)
            }
            None => {
                let then_ty = self.check_block_tail(&i.then_block)?;
                let else_ty = match else_branch {
                    ElseBranch::Block(b) => self.check_block_tail(b)?,
                    ElseBranch::If(inner) => Some(self.check_if_expr(inner, None)?),
                };
                unify(then_ty, else_ty, i.then_block.span)
            }
        }
    }

    /// Check a block whose tail must produce a value, inferring its type:
    /// `None` when the block returns on every path instead.
    fn check_block_tail(&mut self, b: &Block) -> Result<Option<Type>> {
        self.scopes.push(HashMap::new());
        let r = self.check_block_tail_inner(b);
        self.scopes.pop();
        r
    }

    fn check_block_tail_inner(&mut self, b: &Block) -> Result<Option<Type>> {
        let Some((last, rest)) = b.stmts.split_last() else {
            return Err(terr("expected a value, found an empty block", b.span));
        };
        for s in rest {
            self.check_stmt(s)?;
        }
        match &last.kind {
            StmtKind::TailExpr(e) => Ok(Some(self.check_expr(e, None)?)),
            StmtKind::If(i) if matches!(i.cond, IfCond::Expr(_)) => {
                Ok(Some(self.check_if_expr(i, None)?))
            }
            StmtKind::Match { scrutinee, arms }
                if arms.iter().all(|a| matches!(a.body, ArmBody::Expr(_))) =>
            {
                Ok(Some(
                    self.check_match(last.span, scrutinee, arms, true, None)?,
                ))
            }
            StmtKind::Block(inner) => self.check_block_tail(inner),
            _ => {
                self.check_stmt(last)?;
                if stmt_returns(last) {
                    Ok(None)
                } else {
                    Err(terr("expected a value", last.span))
                }
            }
        }
    }

    // ---- scopes -------------------------------------------------------------

    fn lookup(&self, name: &str) -> Option<&VarInfo> {
        self.scopes.iter().rev().find_map(|s| s.get(name))
    }

    /// Canonical key of a declaration named `name` made in the file
    /// that `span` belongs to (bare for the root script).
    fn own_key(&self, span: Span, name: &str) -> String {
        match self.info.modules.get(span.file as usize) {
            Some(m) if !m.prefix.is_empty() => format!("{}::{name}", m.prefix),
            _ => name.to_string(),
        }
    }

    /// Candidate canonical keys for a bare item referenced at
    /// `span` (see [`item_candidates`]).
    fn candidates(&self, name: &str, span: Span) -> Vec<String> {
        item_candidates(&self.info.modules, span.file, name)
    }

    /// Variable lookup honouring namespaces: locals (scopes above
    /// the global one) win by bare name; otherwise the referencing
    /// file's own-module and selective-import keys are tried in the
    /// global scope.
    fn lookup_at(&self, name: &str, span: Span) -> Option<&VarInfo> {
        for s in self.scopes.iter().skip(1).rev() {
            if let Some(v) = s.get(name) {
                return Some(v);
            }
        }
        if let Some(global) = self.scopes.first() {
            for key in self.candidates(name, span) {
                if let Some(v) = global.get(&key) {
                    return Some(v);
                }
            }
        }
        None
    }

    /// The canonical key under which a script function `name`
    /// referenced at `span` is registered, if any.
    fn fn_key(&self, name: &str, span: Span) -> Option<String> {
        self.candidates(name, span)
            .into_iter()
            .find(|k| self.info.functions.contains_key(k))
    }

    /// Resolve a qualified path's module prefix: segments
    /// `[alias, rest..]` where `alias` is a module binding of the
    /// referencing file. Returns `(target prefix, rest segments)`.
    fn path_module<'b>(&self, segments: &'b [Ident], span: Span) -> Option<(String, &'b [Ident])> {
        let m = self.info.modules.get(span.file as usize)?;
        let prefix = m.bindings.get(&segments[0].name)?;
        Some((prefix.clone(), &segments[1..]))
    }

    /// Canonical key of the enum named by path segments ending in
    /// the enum name (`Color`, or `mod::Color` with the variant
    /// still to come as the following segment).
    fn enum_key_for_path(&self, segments: &[Ident], span: Span) -> Option<String> {
        if segments.len() == 1 {
            return self
                .candidates(&segments[0].name, span)
                .into_iter()
                .find(|k| self.info.enums.contains_key(k));
        }
        if segments.len() == 2 {
            if let Some((prefix, _)) = self.path_module(segments, span) {
                let key = format!("{}::{}", prefix, segments[1].name);
                if self.info.enums.contains_key(&key) {
                    return Some(key);
                }
            }
        }
        None
    }

    /// Undo per-item checking state after an error, keeping the global
    /// scope (top-level bindings declared so far) intact.
    fn reset_item_state(&mut self) {
        self.scopes.truncate(1);
        self.ret = None;
        self.loop_depth = 0;
    }

    /// Declare a binding in the innermost scope. A later declaration of
    /// the same name shadows the earlier one (Rust-style `let`
    /// shadowing): from here on the name resolves to the new binding,
    /// with its new type, and the old one becomes unreachable.
    fn declare(&mut self, ident: &Ident, ty: Type, mutable: bool) -> Result<()> {
        // Directly at the top level (global scope innermost) the
        // binding is stored under its canonical module key; locals
        // keep their bare names.
        let key = if self.scopes.len() == 1 {
            self.own_key(ident.span, &ident.name)
        } else {
            ident.name.clone()
        };
        if let Some(scope) = self.scopes.last_mut() {
            scope.insert(key, VarInfo { ty, mutable });
        }
        Ok(())
    }

    /// Declare the bindings of a `let`/`const` pattern against the
    /// initializer's type. `_` binds nothing (and may repeat); tuple
    /// patterns destructure `tuple<..>` element-wise (a dynamic `json`
    /// annotation binds every name as `json`).
    fn bind_pattern(&mut self, pat: &BindPat, ty: &Type, mutable: bool, span: Span) -> Result<()> {
        match pat {
            BindPat::Name(id) => {
                if id.name == "_" {
                    return Ok(());
                }
                self.declare(id, ty.clone(), mutable)
            }
            BindPat::Tuple(pats) => {
                let elems: Vec<Type> = match ty {
                    Type::Tuple(ts) => ts.clone(),
                    Type::Json => vec![Type::Json; pats.len()],
                    other => {
                        return Err(terr(
                            format!("cannot destructure `{other}`; expected a `tuple<..>`"),
                            span,
                        ));
                    }
                };
                if elems.len() != pats.len() {
                    return Err(terr(
                        format!(
                            "tuple has {} element(s), but the pattern binds {}",
                            elems.len(),
                            pats.len()
                        ),
                        span,
                    ));
                }
                for (p, t) in pats.iter().zip(elems) {
                    self.bind_pattern(p, &t, mutable, span)?;
                }
                Ok(())
            }
        }
    }

    fn check_block(&mut self, b: &Block) -> Result<()> {
        self.scopes.push(HashMap::new());
        let r = self.check_stmts(&b.stmts);
        self.scopes.pop();
        r
    }

    /// Check a block in a scope that already contains one extra binding.
    fn check_block_binding(
        &mut self,
        b: &Block,
        name: &Ident,
        ty: Type,
        mutable: bool,
    ) -> Result<()> {
        self.check_block_bindings(b, vec![(name.clone(), ty)], mutable)
    }

    /// Check a block in a scope that already contains several bindings.
    fn check_block_bindings(
        &mut self,
        b: &Block,
        bindings: Vec<(Ident, Type)>,
        mutable: bool,
    ) -> Result<()> {
        self.scopes.push(HashMap::new());
        let mut result = Ok(());
        for (id, ty) in bindings {
            if let Err(e) = self.declare(&id, ty, mutable) {
                result = Err(e);
                break;
            }
        }
        if result.is_ok() {
            result = self.check_stmts(&b.stmts);
        }
        self.scopes.pop();
        result
    }

    fn check_stmts(&mut self, stmts: &[Stmt]) -> Result<()> {
        for s in stmts {
            self.check_stmt(s)?;
        }
        Ok(())
    }

    // ---- statements ---------------------------------------------------------

    fn check_stmt(&mut self, stmt: &Stmt) -> Result<()> {
        match &stmt.kind {
            StmtKind::Var(v) => {
                if v.global && self.scopes.len() != 1 {
                    return Err(terr(
                        "`@global` declarations are only allowed at the top level",
                        v.names()[0].span,
                    ));
                }
                let ty = match &v.ty {
                    Some(annotation) => {
                        let ty = self.resolve_value(annotation)?;
                        self.check_expr_to(&v.init, &ty, "initializer")?;
                        ty
                    }
                    // `let x = 50;` takes the type of the initializer.
                    None => {
                        let ty = self.check_expr(&v.init, None)?;
                        if ty == Type::Void {
                            return Err(terr(
                                "cannot infer a type from a `void` expression",
                                v.init.span,
                            ));
                        }
                        ty
                    }
                };
                if v.global {
                    let name = &v.names()[0];
                    let key = self.own_key(name.span, &name.name);
                    self.info.global_types.insert(key, ty.clone());
                }
                self.bind_pattern(&v.pattern, &ty, v.mutable, stmt.span)
            }
            StmtKind::Object(o) => Err(terr(
                "object types may only be declared at the top level",
                o.name.span,
            )),
            StmtKind::Enum(en) => Err(terr(
                "enums may only be declared at the top level",
                en.name.span,
            )),
            StmtKind::Import(path) => Err(terr(
                "`import` is resolved before checking; it must appear at the top level of a script",
                path.first().map(|p| p.span).unwrap_or(stmt.span),
            )),
            StmtKind::ImportSelective { path, .. } => Err(terr(
                "`import` is resolved before checking; it must appear at the top level of a script",
                path.first().map(|p| p.span).unwrap_or(stmt.span),
            )),
            StmtKind::Match { scrutinee, arms } => self
                .check_match(stmt.span, scrutinee, arms, false, None)
                .map(|_| ()),
            StmtKind::Fn(f) => Err(terr(
                "functions may only be declared at the top level",
                f.name.span,
            )),
            StmtKind::Js(j) => Err(terr(
                "`@js` declarations are only allowed at the top level",
                j.name.span,
            )),
            StmtKind::Expr(e) => {
                self.check_expr(e, None)?;
                Ok(())
            }
            // Outside value position a tail expression is discarded, but
            // its type still feeds an enclosing lambda's return inference.
            StmtKind::TailExpr(e) => {
                let t = self.check_expr(e, None)?;
                if let Some(slot) = self.lambda_rets.last_mut() {
                    if slot.is_none() && t != Type::Void {
                        *slot = Some(t);
                    }
                }
                Ok(())
            }
            StmtKind::Return(e) => self.check_return(stmt.span, e.as_ref()),
            StmtKind::Break => {
                if self.loop_depth == 0 {
                    return Err(terr("`break` can only be used inside a loop", stmt.span));
                }
                Ok(())
            }
            StmtKind::Continue => {
                if self.loop_depth == 0 {
                    return Err(terr("`continue` can only be used inside a loop", stmt.span));
                }
                Ok(())
            }
            StmtKind::If(i) => self.check_if(i),
            StmtKind::While { cond, body } => {
                self.check_cond(cond)?;
                self.loop_depth += 1;
                let r = self.check_block(body);
                self.loop_depth -= 1;
                r
            }
            StmtKind::For { var, range, body } => {
                for bound in [&range.start, &range.end] {
                    let t = self.check_expr(bound, None)?;
                    if t != Type::Int {
                        return Err(terr(
                            format!("range bounds must be `int`, found `{t}`"),
                            bound.span,
                        ));
                    }
                }
                self.loop_depth += 1;
                let r = self.check_block_binding(body, var, Type::Int, false);
                self.loop_depth -= 1;
                r
            }
            StmtKind::ForEach { vars, iter, body } => {
                let it = self.check_expr(iter, None)?;
                let bindings: Vec<(Ident, Type)> = match (&it, vars.len()) {
                    (Type::Vec(t), 1) => vec![(vars[0].clone(), (**t).clone())],
                    (Type::Vec(t), 2) => {
                        self.info
                            .foreach_indexed
                            .insert((stmt.span.start, stmt.span.end));
                        vec![
                            (vars[0].clone(), Type::Int),
                            (vars[1].clone(), (**t).clone()),
                        ]
                    }
                    (Type::Json, 1) => vec![(vars[0].clone(), Type::Json)],
                    (Type::Json, 2) => {
                        vec![(vars[0].clone(), Type::Str), (vars[1].clone(), Type::Json)]
                    }
                    _ => {
                        return Err(terr(
                            format!(
                                "cannot iterate over `{it}` with {} loop variable(s)",
                                vars.len()
                            ),
                            iter.span,
                        ));
                    }
                };
                // Loop variables bind together, so they must be
                // distinct (shadowing applies to separate `let`s,
                // not to the two names of one `for`).
                if vars.len() == 2 && vars[0].name == vars[1].name {
                    return Err(terr(
                        format!(
                            "loop variable `{}` is already declared by this `for`",
                            vars[1].name
                        ),
                        vars[1].span,
                    ));
                }
                self.loop_depth += 1;
                let r = self.check_block_bindings(body, bindings, false);
                self.loop_depth -= 1;
                r
            }
            StmtKind::Block(b) => self.check_block(b),
        }
    }

    fn check_return(&mut self, span: Span, value: Option<&Expr>) -> Result<()> {
        match (self.ret.clone(), value) {
            // Script-level `return` hands a value back to the host; inside
            // a block lambda with no expected type it also decides that
            // lambda's return type (and constrains later returns).
            (None, Some(e)) => {
                let t = self.check_expr(e, None)?;
                if let Some(slot) = self.lambda_rets.last_mut() {
                    if slot.is_none() && t != Type::Void {
                        *slot = Some(t.clone());
                        self.ret = Some(t);
                    }
                }
                Ok(())
            }
            (None, None) => Ok(()),
            (Some(Type::Void), Some(_)) => {
                Err(terr("cannot return a value from a `void` function", span))
            }
            (Some(Type::Void), None) => Ok(()),
            (Some(ret), Some(e)) => self.check_expr_to(e, &ret, "return value"),
            (Some(ret), None) => Err(terr(
                format!("expected a return value of type `{ret}`"),
                span,
            )),
        }
    }

    /// Check a lambda body against resolved parameter types (from an
    /// expected function type or a builtin's element type) and an
    /// optional expected return type; records and returns the signature.
    /// The lambda gets a fresh `ret`/loop context: `return`, `?`, and
    /// `break`/`continue` inside it refer to the lambda itself.
    fn check_lambda(
        &mut self,
        e: &Expr,
        params: &[LambdaParam],
        body: &LambdaBody,
        param_tys: Option<&[Type]>,
        ret_hint: Option<&Type>,
    ) -> Result<Type> {
        if let Some(pt) = param_tys {
            if pt.len() != params.len() {
                return Err(terr(
                    format!(
                        "function value expects {} parameter(s), got {}",
                        pt.len(),
                        params.len()
                    ),
                    e.span,
                ));
            }
        }
        let mut tys = Vec::with_capacity(params.len());
        for (i, p) in params.iter().enumerate() {
            let declared = match &p.ty {
                Some(te) => Some(resolve_type(te, &self.info)?),
                None => None,
            };
            let hinted = param_tys.and_then(|pt| pt.get(i).cloned());
            match (declared, hinted) {
                (Some(d), Some(h)) if d != h => {
                    return Err(terr(
                        format!(
                            "lambda parameter `{}` declared as `{d}` but expected `{h}`",
                            p.name.name
                        ),
                        p.name.span,
                    ));
                }
                (Some(d), _) => tys.push(d),
                (None, Some(h)) => tys.push(h),
                (None, None) => {
                    return Err(terr(
                        format!(
                            "lambda parameter `{}` needs a type annotation (no expected function type)",
                            p.name.name
                        ),
                        p.name.span,
                    ));
                }
            }
        }

        let saved_ret = self.ret.take();
        let saved_loops = self.loop_depth;
        self.loop_depth = 0;
        self.scopes.push(HashMap::new());
        let mut result: Result<Type> = Ok(Type::Void);
        let mut failed = false;
        for (p, ty) in params.iter().zip(&tys) {
            if let Err(err) = self.declare(&p.name, ty.clone(), true) {
                result = Err(err);
                failed = true;
                break;
            }
        }
        if !failed {
            result = match body {
                LambdaBody::Expr(inner) => {
                    self.ret = ret_hint.cloned();
                    match self.check_expr(inner, ret_hint) {
                        Ok(bt) => match ret_hint {
                            // A `void` slot discards the body's value, so any
                            // body type is fine (a callback may still return
                            // a value the host reads).
                            Some(r) if *r == Type::Void => Ok(Type::Void),
                            Some(r) => match self.coerce(inner, &bt, r, "lambda return") {
                                Ok(()) => Ok(r.clone()),
                                Err(err) => Err(err),
                            },
                            None => Ok(bt),
                        },
                        Err(err) => Err(err),
                    }
                }
                LambdaBody::Block(b) => match ret_hint {
                    Some(r) => {
                        self.ret = Some(r.clone());
                        match self.check_block_value(b, &r.clone()) {
                            Ok(()) => Ok(r.clone()),
                            Err(err) => Err(err),
                        }
                    }
                    None => {
                        // No expected type: the lambda's return type is
                        // the tail expression's type, or the first
                        // `return expr;` type (recorded while the block
                        // checks, so it may use the block's own locals).
                        self.ret = None;
                        self.lambda_rets.push(None);
                        let checked = self.check_block(b);
                        let inferred = self.lambda_rets.pop().flatten().unwrap_or(Type::Void);
                        match checked {
                            Ok(()) => Ok(inferred),
                            Err(err) => Err(err),
                        }
                    }
                },
            };
        }
        self.scopes.pop();
        self.ret = saved_ret;
        self.loop_depth = saved_loops;
        let ret = result?;
        let sig = Type::Function(tys, Box::new(ret));
        self.info.fn_types.insert(expr_key(e), sig.clone());
        Ok(sig)
    }

    /// Check a lambda (or fn-typed expression) against expected parameter
    /// types for a higher-order builtin; returns the resolved signature.
    fn check_lambda_arg(
        &mut self,
        e: &Expr,
        param_tys: &[Type],
        ret_hint: Option<&Type>,
        what: &str,
    ) -> Result<Type> {
        if let ExprKind::Lambda { params, body } = &e.kind {
            return self.check_lambda(e, params, body, Some(param_tys), ret_hint);
        }
        let want = Type::Function(
            param_tys.to_vec(),
            Box::new(ret_hint.cloned().unwrap_or(Type::Json)),
        );
        let t = self.check_expr(e, Some(&want))?;
        if t == want || t == Type::Json {
            Ok(want)
        } else {
            Err(terr(
                format!("`{what}` expects a function `{want}`, found `{t}`"),
                e.span,
            ))
        }
    }

    fn vec_elem_type(&mut self, e: &Expr, what: &str) -> Result<Type> {
        match self.check_expr(e, None)? {
            Type::Vec(t) => Ok(*t),
            Type::Json => Ok(Type::Json),
            t => Err(terr(
                format!("`{what}` expects a vector, found `{t}`"),
                e.span,
            )),
        }
    }

    fn check_cond(&mut self, e: &Expr) -> Result<()> {
        let t = self.check_expr(e, None)?;
        if t != Type::Bool {
            return Err(terr(
                format!("condition must be `bool`, found `{t}`"),
                e.span,
            ));
        }
        Ok(())
    }

    fn check_if(&mut self, i: &IfStmt) -> Result<()> {
        match &i.cond {
            IfCond::Expr(e) => {
                self.check_cond(e)?;
                self.check_block(&i.then_block)?;
            }
            IfCond::Let { pattern, value } => {
                let vt = self.check_expr(value, None)?;
                let mut binds = Vec::new();
                self.check_pat(pattern, &vt, &mut binds)?;
                if vt == Type::Void && !binds.is_empty() {
                    return Err(terr("cannot bind a `void` value", value.span));
                }
                let bindings: Vec<(Ident, Type)> = binds
                    .into_iter()
                    .map(|(name, ty)| {
                        (
                            Ident {
                                name,
                                span: pattern.span,
                            },
                            ty,
                        )
                    })
                    .collect();
                self.check_block_bindings(&i.then_block, bindings, false)?;
            }
        }
        match i.else_branch.as_deref() {
            Some(ElseBranch::Block(b)) => self.check_block(b),
            Some(ElseBranch::If(inner)) => self.check_if(inner),
            None => Ok(()),
        }
    }

    // ---- expressions --------------------------------------------------------

    /// Check `e` and require it to be storable in a slot of type `target`.
    fn check_expr_to(&mut self, e: &Expr, target: &Type, what: &str) -> Result<()> {
        // For an `option<T>`/`result<T, E>` slot, literals are shaped like `T` —
        // except constructors (`ok(..)` etc.), which need the full slot type.
        let hint: &Type = if matches!(e.kind, ExprKind::Construct { .. }) {
            target
        } else {
            match target {
                Type::Option(inner) => &**inner,
                Type::Result(inner, _) => &**inner,
                other => other,
            }
        };
        let got = self.check_expr(e, Some(hint))?;
        self.coerce(e, &got, target, what)
    }

    fn coerce(&mut self, e: &Expr, got: &Type, target: &Type, what: &str) -> Result<()> {
        // `void` into `void` is fine (a void lambda body in a void slot);
        // `accepts` deliberately rejects void everywhere else.
        if *target == Type::Void && *got == Type::Void {
            return Ok(());
        }
        if let Type::Option(inner) = target {
            // The `null` literal is `none` wherever an `option<T>` is expected.
            if matches!(&e.kind, ExprKind::Ident(n) if n == "null") && self.lookup("null").is_none()
            {
                self.info.coerce_flag(expr_key(e), COERCE_NULL_NONE);
                return Ok(());
            }
            // A plain `T` is accepted for an `option<T>` and becomes `some(..)`.
            if !target.accepts(got) && !matches!(got, Type::Option(_)) && inner.accepts(got) {
                self.coerce(e, got, inner, what)?;
                self.info.coerce_flag(expr_key(e), COERCE_WRAP_SOME);
                return Ok(());
            }
        }
        if let Type::Result(inner, _) = target {
            // A plain `T` is accepted for a `result<T, E>` and becomes `ok(..)`.
            if !target.accepts(got) && !matches!(got, Type::Result(..)) && inner.accepts(got) {
                self.coerce(e, got, inner, what)?;
                self.info.coerce_flag(expr_key(e), COERCE_WRAP_OK);
                return Ok(());
            }
        }
        if !target.accepts(got) {
            return Err(terr(
                format!("{what}: expected `{target}`, found `{got}`"),
                e.span,
            ));
        }
        if *target == Type::Float && *got == Type::Int {
            self.info.coerce_flag(expr_key(e), COERCE_FLOAT);
        }
        // Into dynamic json, an option is stored as the JSON it stands
        // for: `some(v)` loses its wrapper, `none` becomes `null`.
        // (A typed `option<T>` slot keeps the real option.)
        if *target == Type::Json && matches!(got, Type::Option(_)) {
            self.info.coerce_flag(expr_key(e), COERCE_OPTION_JSON);
        }
        Ok(())
    }

    /// `expected` is a hint that lets object and array literals pick a schema.
    fn check_expr(&mut self, e: &Expr, expected: Option<&Type>) -> Result<Type> {
        match &e.kind {
            ExprKind::Int(_) => Ok(Type::Int),
            ExprKind::Float(_) => Ok(Type::Float),
            ExprKind::Str(_) => Ok(Type::Str),
            ExprKind::Bool(_) => Ok(Type::Bool),
            ExprKind::Ident(name) => self.check_ident(e, name),
            ExprKind::Array(items) => self.check_array(e, items, expected),
            ExprKind::Tuple(items) => self.check_tuple(e, items, expected),
            ExprKind::Object(fields) => self.check_object(e, fields, expected),
            ExprKind::Unary { op, expr: inner } => {
                let t = self.check_expr(inner, None)?;
                match op {
                    UnaryOp::Not if t == Type::Bool => Ok(Type::Bool),
                    UnaryOp::Neg if t.is_numeric() => Ok(t),
                    _ => Err(terr(
                        format!(
                            "operator `{}` cannot be applied to `{t}`",
                            if *op == UnaryOp::Not { "!" } else { "-" }
                        ),
                        e.span,
                    )),
                }
            }
            ExprKind::Binary { op, lhs, rhs } => {
                let l = self.check_expr(lhs, None)?;
                let r = self.check_expr(rhs, None)?;
                binary_type(*op, &l, &r).ok_or_else(|| {
                    terr(
                        format!(
                            "operator `{}` cannot be applied to `{l}` and `{r}`",
                            op_symbol(*op)
                        ),
                        e.span,
                    )
                })
            }
            ExprKind::Assign { op, target, value } => self.check_assign(e, *op, target, value),
            ExprKind::Ternary {
                cond,
                then,
                otherwise,
            } => {
                self.check_cond(cond)?;
                let a = self.check_expr(then, expected)?;
                let b = self.check_expr(otherwise, expected)?;
                let result = if a.accepts(&b) {
                    a.clone()
                } else if b.accepts(&a) {
                    b.clone()
                } else {
                    return Err(terr(
                        format!("ternary branches have incompatible types `{a}` and `{b}`"),
                        e.span,
                    ));
                };
                if result == Type::Float {
                    if a == Type::Int {
                        self.info.coerce_flag(expr_key(then), COERCE_FLOAT);
                    }
                    if b == Type::Int {
                        self.info.coerce_flag(expr_key(otherwise), COERCE_FLOAT);
                    }
                }
                Ok(result)
            }
            ExprKind::Question(inner) => {
                let t = self.check_expr(inner, None)?;
                let ret = self.ret.clone().ok_or_else(|| {
                    terr(
                        "`?` can only be used inside a function returning `result<…>` or `option<…>`",
                        e.span,
                    )
                })?;
                match (&t, &ret) {
                    (Type::Result(ok, err), Type::Result(_, ret_err)) => {
                        if err != ret_err {
                            return Err(terr(
                                format!(
                                    "`?` error type `{err}` does not match the function's return error type `{ret_err}`"
                                ),
                                e.span,
                            ));
                        }
                        Ok((**ok).clone())
                    }
                    (Type::Option(inner_t), Type::Option(_)) => Ok((**inner_t).clone()),
                    (Type::Json, Type::Result(_, _) | Type::Option(_)) => Ok(Type::Json),
                    _ => Err(terr(
                        format!(
                            "cannot use `?` on `{t}` in a function returning `{ret}` (operand must be a matching `result<…>` or `option<…>`)"
                        ),
                        e.span,
                    )),
                }
            }
            // Transparent outside call binding (labels are peeled by
            // call handling; reaching one here means a stray label,
            // which call-site guards reject with a clear message).
            ExprKind::NamedArg { expr, .. } => self.check_expr(expr, expected),
            ExprKind::Construct { kind, arg } => match kind {
                CtorKind::None => match expected {
                    Some(Type::Option(_)) => Ok(expected.cloned().unwrap()),
                    Some(Type::Json) => Ok(Type::Json),
                    _ => Err(terr(
                        "`none` needs an expected `option<…>` type (annotate the slot)",
                        e.span,
                    )),
                },
                CtorKind::Some => match expected {
                    Some(Type::Option(t)) => {
                        let arg = arg.as_deref().expect("some(..) carries an argument");
                        self.check_expr_to(arg, t, "some value")?;
                        Ok(Type::Option(t.clone()))
                    }
                    Some(Type::Json) => {
                        let arg = arg.as_deref().expect("some(..) carries an argument");
                        self.check_expr(arg, None)?;
                        Ok(Type::Json)
                    }
                    _ => {
                        let arg = arg.as_deref().expect("some(..) carries an argument");
                        let t = self.check_expr(arg, None)?;
                        Ok(Type::Option(Box::new(t)))
                    }
                },
                CtorKind::Ok => match expected {
                    Some(Type::Result(t, _)) => {
                        let arg = arg.as_deref().expect("ok(..) carries an argument");
                        self.check_expr_to(arg, t, "ok value")?;
                        Ok(expected.cloned().unwrap())
                    }
                    Some(Type::Json) => {
                        let arg = arg.as_deref().expect("ok(..) carries an argument");
                        self.check_expr(arg, None)?;
                        Ok(Type::Json)
                    }
                    _ => Err(terr(
                        "`ok(..)` needs an expected `result<…>` type (annotate the slot)",
                        e.span,
                    )),
                },
                CtorKind::Err => match expected {
                    Some(Type::Result(_, err_t)) => {
                        let arg = arg.as_deref().expect("err(..) carries an argument");
                        self.check_expr_to(arg, err_t, "err value")?;
                        Ok(expected.cloned().unwrap())
                    }
                    Some(Type::Json) => {
                        let arg = arg.as_deref().expect("err(..) carries an argument");
                        self.check_expr(arg, None)?;
                        Ok(Type::Json)
                    }
                    _ => Err(terr(
                        "`err(..)` needs an expected `result<…>` type (annotate the slot)",
                        e.span,
                    )),
                },
            },
            ExprKind::Try(inner) => {
                let (inner_hint, result_ty) = match expected {
                    Some(Type::Result(ok_t, err_t)) => {
                        if **err_t != Type::Str {
                            return Err(terr(
                                format!(
                                    "`try` produces `str` errors, but the expected error type is `{err_t}`"
                                ),
                                e.span,
                            ));
                        }
                        (Some(&**ok_t), expected.cloned().unwrap())
                    }
                    _ => (
                        None,
                        Type::Result(Box::new(Type::Json), Box::new(Type::Str)),
                    ),
                };
                let t = self.check_expr(inner, inner_hint)?;
                if let Some(ok_t) = inner_hint {
                    self.coerce(inner, &t, ok_t, "try value")?;
                    Ok(result_ty)
                } else {
                    Ok(Type::Result(Box::new(t), Box::new(Type::Str)))
                }
            }
            ExprKind::Lambda { params, body } => {
                let (pt, rh) = match expected {
                    Some(Type::Function(pt, rh)) => (Some(pt.as_slice()), Some(&**rh)),
                    _ => (None, None),
                };
                self.check_lambda(e, params, body, pt, rh)
            }
            ExprKind::Path { segments } => self.check_path_expr(e, segments),
            ExprKind::Match { scrutinee, arms } => {
                self.check_match(e.span, scrutinee, arms, true, expected)
            }
            ExprKind::If(i) => self.check_if_expr(i, expected),
            ExprKind::Template(pieces) => {
                for piece in pieces {
                    if let TemplatePiece::Expr(inner, _) = piece {
                        let t = self.check_expr(inner, None)?;
                        if t == Type::Void {
                            return Err(terr("cannot interpolate a `void` value", inner.span));
                        }
                    }
                }
                Ok(Type::Str)
            }
            ExprKind::Decode { from_text, ty, arg } => {
                let target = self.resolve_value(ty)?;
                if contains_result(&target) {
                    return Err(terr("`result` values cannot be decoded from json", ty.span));
                }
                if *from_text {
                    self.check_expr_to(arg, &Type::Str, "argument")?;
                } else {
                    self.check_expr_to(arg, &Type::Json, "argument")?;
                }
                self.info.decode_types.insert(expr_key(e), target.clone());
                Ok(Type::Result(Box::new(target), Box::new(Type::Str)))
            }
            ExprKind::Call { callee, args } => match &callee.kind {
                ExprKind::Ident(name) => self.check_named_call(e, name, args),
                ExprKind::Path { segments } => self.check_path_call(e, segments, args),
                ExprKind::Field { target, name } => {
                    self.check_method_call(e, target, &name.name, args)
                }
                _ => {
                    let ct = self.check_expr(callee, None)?;
                    match ct {
                        Type::Function(params, ret) => {
                            if let Some(label) = first_label(args) {
                                return Err(terr(
                                    format!(
                                        "named arguments are not supported for function values (parameter `{}`)",
                                        label.name
                                    ),
                                    label.span,
                                ));
                            }
                            expect_arity(e, "function value", args.len(), params.len())?;
                            for (arg, ty) in args.iter().zip(&params) {
                                self.check_expr_to(arg, ty, "argument")?;
                            }
                            Ok(*ret)
                        }
                        Type::Json => {
                            if let Some(label) = first_label(args) {
                                return Err(terr(
                                    format!(
                                        "named arguments are not supported here (parameter `{}`)",
                                        label.name
                                    ),
                                    label.span,
                                ));
                            }
                            for a in args {
                                self.check_expr(a, None)?;
                            }
                            Ok(Type::Json)
                        }
                        _ => Err(terr(
                            "only named functions and methods can be called",
                            callee.span,
                        )),
                    }
                }
            },
            ExprKind::Defer { name, args } => {
                // `defer` captures a call *by name*; a variable of that
                // name would not survive the round trip through data.
                if !name.name.contains("::") && self.lookup_at(&name.name, name.span).is_some() {
                    return Err(terr(
                        format!(
                            "`defer` captures a call by name, but `{}` is a variable here",
                            name.name
                        ),
                        name.span,
                    ));
                }
                if let Some(label) = first_label(args) {
                    return Err(terr(
                        format!(
                            "named arguments are not supported in `defer` (parameter `{}`)",
                            label.name
                        ),
                        label.span,
                    ));
                }
                // Same resolution as a normal call — script function,
                // builtin, then the host registry — but the expression
                // yields the captured-call data (`json`), not the callee's
                // return type.
                self.check_named_call(e, &name.name, args)?;
                let resolved = self.defer_canonical(name);
                self.info.defer_names.insert(expr_key(e), resolved);
                Ok(Type::Json)
            }
            ExprKind::Index { target, index } => {
                let tt = self.check_expr(target, None)?;
                let it = self.check_expr(index, None)?;
                match tt {
                    Type::Vec(t) => {
                        if it != Type::Int {
                            return Err(terr(
                                format!("index must be `int`, found `{it}`"),
                                index.span,
                            ));
                        }
                        Ok(*t)
                    }
                    Type::Tuple(elems) => {
                        if it != Type::Int {
                            return Err(terr(
                                format!("a tuple index must be `int`, found `{it}`"),
                                index.span,
                            ));
                        }
                        // A literal index is bounds-checked and precisely
                        // typed; a dynamic one yields `json`.
                        if let ExprKind::Int(n) = &index.kind {
                            if *n < 0 || (*n as usize) >= elems.len() {
                                return Err(terr(
                                    format!(
                                        "index {n} out of range (tuple has {} element(s))",
                                        elems.len()
                                    ),
                                    index.span,
                                ));
                            }
                            Ok(elems[*n as usize].clone())
                        } else {
                            Ok(Type::Json)
                        }
                    }
                    Type::Json => {
                        if it != Type::Int && it != Type::Str {
                            return Err(terr(
                                format!("a json index must be `int` or `str`, found `{it}`"),
                                index.span,
                            ));
                        }
                        Ok(Type::Json)
                    }
                    Type::Str => {
                        if it != Type::Int {
                            return Err(terr(
                                format!("a string index must be `int`, found `{it}`"),
                                index.span,
                            ));
                        }
                        Ok(Type::Str)
                    }
                    other => Err(terr(format!("type `{other}` cannot be indexed"), e.span)),
                }
            }
            ExprKind::Slice { target, start, end } => {
                if let Some(b) = start {
                    self.check_expr_to(b, &Type::Int, "slice bound")?;
                }
                if let Some(b) = end {
                    self.check_expr_to(b, &Type::Int, "slice bound")?;
                }
                let tt = self.check_expr(target, None)?;
                match tt {
                    Type::Vec(t) => Ok(Type::Vec(t)),
                    Type::Json => Ok(Type::Json),
                    Type::Str => Err(terr(
                        "a `str` cannot be sliced with `[a..b]` (use `.slice(a, b)`)",
                        e.span,
                    )),
                    other => Err(terr(format!("type `{other}` cannot be sliced"), e.span)),
                }
            }
            ExprKind::StructCtor { path, fields } => {
                // `Shape::Rect { w: 2, h: 3 }` — named-style variant
                // construction.
                if path.len() < 2 {
                    return Err(terr(
                        "named variant construction needs the enum name: `Shape::Rect { .. }`",
                        e.span,
                    ));
                }
                let last = &path[path.len() - 1];
                let shown = path
                    .iter()
                    .map(|s| s.name.as_str())
                    .collect::<Vec<_>>()
                    .join("::");
                let Some(enum_key) = self.enum_key_for_path(&path[..path.len() - 1], e.span) else {
                    return Err(terr(format!("`{shown}` is not an enum variant"), e.span));
                };
                let Some(decl) = self
                    .info
                    .enums
                    .get(&enum_key)
                    .and_then(|en| en.variants.iter().find(|v| &v.name == &last.name))
                    .map(|v| v.fields.clone())
                else {
                    return Err(terr(
                        format!("enum `{enum_key}` has no variant `{}`", last.name),
                        e.span,
                    ));
                };
                let VariantFields::Named(fs) = &decl else {
                    let prefix = path[..path.len() - 1]
                        .iter()
                        .map(|s| s.name.as_str())
                        .collect::<Vec<_>>()
                        .join("::");
                    return Err(terr(
                        format!(
                            "variant `{}` does not have named fields; call it as `{}::{}(...)`",
                            last.name, prefix, last.name
                        ),
                        e.span,
                    ));
                };
                let mut seen: Vec<&str> = Vec::new();
                for f in fields {
                    let ObjectField::Field { name, value } = f else {
                        return Err(terr("variant construction does not take `..base`", e.span));
                    };
                    let Some(fty) = fs
                        .iter()
                        .find(|(n, _)| *n == name.name)
                        .map(|(_, t)| t.clone())
                    else {
                        return Err(terr(
                            format!("variant `{}` has no field `{}`", last.name, name.name),
                            name.span,
                        ));
                    };
                    if seen.contains(&name.name.as_str()) {
                        return Err(terr(
                            format!("duplicate field `{}` in variant construction", name.name),
                            name.span,
                        ));
                    }
                    seen.push(&name.name);
                    self.check_expr_to(value, &fty, "field value")?;
                }
                if seen.len() != fs.len() {
                    let missing: Vec<String> = fs
                        .iter()
                        .map(|(n, _)| n.as_str())
                        .filter(|n| !seen.contains(n))
                        .map(|n| format!("`{n}`"))
                        .collect();
                    return Err(terr(
                        format!(
                            "missing field(s) {} in `{}` construction",
                            missing.join(", "),
                            last.name
                        ),
                        e.span,
                    ));
                }
                // The runtime resolves this span to the canonical enum
                // key (see the StructCtor eval arm).
                self.info.paths.insert(expr_key(e), enum_key.clone());
                Ok(Type::Enum(enum_key))
            }
            ExprKind::Field { target, name } => {
                let tt = self.check_expr(target, None)?;
                match &tt {
                    // Positional access on a tuple: `pair.0`, `pair.1`.
                    Type::Tuple(elems) => match name.name.parse::<usize>() {
                        Ok(i) => elems.get(i).cloned().ok_or_else(|| {
                            terr(
                                format!(
                                    "tuple has {} element(s); no field `.{}{}`",
                                    elems.len(),
                                    name.name,
                                    ""
                                ),
                                name.span,
                            )
                        }),
                        Err(_) => Err(terr(
                            format!("type `{tt}` has no field `{}`", name.name),
                            name.span,
                        )),
                    },
                    Type::Object(obj) => {
                        let found = self
                            .info
                            .objects
                            .get(obj)
                            .and_then(|s| s.fields.iter().find(|(n, _)| *n == name.name))
                            .map(|(_, t)| t.clone());
                        found.ok_or_else(|| {
                            terr(
                                format!("type `{obj}` has no field `{}`", name.name),
                                name.span,
                            )
                        })
                    }
                    Type::Json => Ok(Type::Json),
                    other => Err(terr(
                        format!("type `{other}` has no field `{}`", name.name),
                        name.span,
                    )),
                }
            }
        }
    }

    /// The canonical name a `defer` callee resolves to: the full
    /// module-qualified key for script functions (so the captured
    /// data is unambiguous across modules — a bare name inside an
    /// imported module becomes `apps::photoshop::color_knob`),
    /// the written name for host/builtin/prelude callees.
    fn defer_canonical(&self, name: &Ident) -> String {
        if let Some((first, rest)) = name.name.split_once("::") {
            if first == "thread" {
                return name.name.clone();
            }
            if let Some(m) = self.info.modules.get(name.span.file as usize) {
                if let Some(prefix) = m.bindings.get(first) {
                    return format!("{prefix}::{rest}");
                }
            }
            return name.name.clone();
        }
        self.fn_key(&name.name, name.span)
            .unwrap_or_else(|| name.name.clone())
    }

    /// A non-call path expression: an enum variant
    /// (`Color::Red`, `mod::Color::Red`) or a module item used as a
    /// value (`mod::BASE`, a closure-valued `let`).
    fn check_path_expr(&mut self, e: &Expr, segments: &[Ident]) -> Result<Type> {
        let last = &segments[segments.len() - 1];
        // Enum variant: the segments before the last name the enum.
        if let Some(enum_key) = self.enum_key_for_path(&segments[..segments.len() - 1], e.span) {
            let is_unit = self
                .info
                .enums
                .get(&enum_key)
                .and_then(|en| en.variants.iter().find(|v| v.name == last.name))
                .map(|v| v.is_unit());
            match is_unit {
                Some(true) => {
                    self.info.paths.insert(expr_key(e), enum_key.clone());
                    return Ok(Type::Enum(enum_key));
                }
                Some(false) => {
                    let prefix = segments[..segments.len() - 1]
                        .iter()
                        .map(|s| s.name.as_str())
                        .collect::<Vec<_>>()
                        .join("::");
                    return Err(terr(
                        format!(
                            "variant `{}` carries data; construct it as `{}::{}(...)` with its field values",
                            last.name, prefix, last.name
                        ),
                        e.span,
                    ));
                }
                None => {
                    return Err(terr(
                        format!("enum `{enum_key}` has no variant `{}`", last.name),
                        last.span,
                    ));
                }
            }
        }
        // Module item as a value: `mod::name`.
        if segments.len() == 2 {
            if let Some((prefix, _)) = self.path_module(segments, e.span) {
                let key = format!("{}::{}", prefix, segments[1].name);
                if self.info.functions.contains_key(&key) {
                    return Err(terr(
                        format!(
                            "`{}` is a function; call it as `{}::{}(...)`",
                            segments[1].name, segments[0].name, segments[1].name
                        ),
                        e.span,
                    ));
                }
                if let Some(global) = self.scopes.first() {
                    if let Some(v) = global.get(&key) {
                        let ty = v.ty.clone();
                        self.info.item_paths.insert(expr_key(e), key);
                        return Ok(ty);
                    }
                }
                return Err(terr(
                    format!(
                        "module `{}` has no item `{}`",
                        segments[0].name, segments[1].name
                    ),
                    e.span,
                ));
            }
        }
        if segments[0].name == "thread" {
            return Err(terr(
                format!(
                    "`thread::{}` is a function; call it as `thread::{}(...)`",
                    last.name, last.name
                ),
                e.span,
            ));
        }
        Err(terr(
            format!("unknown enum `{}`", segments[0].name),
            segments[0].span,
        ))
    }

    fn check_ident(&self, e: &Expr, name: &str) -> Result<Type> {
        if let Some(v) = self.lookup_at(name, e.span) {
            return Ok(v.ty.clone());
        }
        // `null` is the json null value.
        if name == "null" {
            return Ok(Type::Json);
        }
        // Type names are values of type `type` (e.g. `typeof(x) == int`).
        if matches!(name, "int" | "float" | "bool" | "str") {
            return Ok(Type::Descriptor);
        }
        if self.fn_key(name, e.span).is_some()
            || self.host.get(name).is_some()
            || BUILTIN_FNS.contains(&name)
        {
            return Err(terr(
                format!("`{name}` is a function; call it as `{name}(...)`"),
                e.span,
            ));
        }
        Err(terr(format!("undefined variable `{name}`"), e.span))
    }

    fn check_array(&mut self, e: &Expr, items: &[Expr], expected: Option<&Type>) -> Result<Type> {
        if let Some(Type::Vec(inner)) = expected {
            for it in items {
                self.check_expr_to(it, inner, "vector element")?;
            }
            return Ok(Type::Vec(inner.clone()));
        }
        // JSON arrays may mix element types.
        if matches!(expected, Some(Type::Json)) {
            for it in items {
                self.check_expr_to(it, &Type::Json, "json array element")?;
            }
            return Ok(Type::Vec(Box::new(Type::Json)));
        }
        let Some(first_expr) = items.first() else {
            return Err(terr(
                "an empty vector needs a known element type (annotate the variable or parameter)",
                e.span,
            ));
        };
        let first = self.check_expr(first_expr, None)?;
        if first == Type::Void {
            return Err(terr("a vector cannot contain `void`", first_expr.span));
        }
        for it in &items[1..] {
            self.check_expr_to(it, &first, "vector element")?;
        }
        Ok(Type::Vec(Box::new(first)))
    }

    /// `(a, b, c)` — a tuple literal. With a same-arity `tuple<..>`
    /// expectation each element is checked against its slot (so match
    /// arms and return positions unify element-wise); otherwise the
    /// element types are inferred.
    fn check_tuple(&mut self, e: &Expr, items: &[Expr], expected: Option<&Type>) -> Result<Type> {
        if let Some(Type::Tuple(slots)) = expected {
            if slots.len() == items.len() {
                let mut tys = Vec::with_capacity(items.len());
                for (item, slot) in items.iter().zip(slots) {
                    let got = self.check_expr(item, Some(slot))?;
                    self.coerce(item, &got, slot, "tuple element")?;
                    tys.push(slot.clone());
                }
                return Ok(Type::Tuple(tys));
            }
        }
        let mut tys = Vec::with_capacity(items.len());
        for item in items {
            let t = self.check_expr(item, None)?;
            if t == Type::Void {
                return Err(terr("a tuple cannot contain `void`", item.span));
            }
            tys.push(t);
        }
        let _ = e;
        Ok(Type::Tuple(tys))
    }

    fn check_object(
        &mut self,
        e: &Expr,
        fields: &[ObjectField],
        expected: Option<&Type>,
    ) -> Result<Type> {
        // Named entries, and the (last-only) `..base` spread.
        let mut named: Vec<(&Ident, &Expr)> = Vec::new();
        let mut spread: Option<&Expr> = None;
        let mut seen: HashSet<&str> = HashSet::new();
        for f in fields {
            match f {
                ObjectField::Field { name, value } => {
                    if !seen.insert(name.name.as_str()) {
                        return Err(terr(format!("duplicate field `{}`", name.name), name.span));
                    }
                    named.push((name, value));
                }
                ObjectField::Spread(base) => spread = Some(base),
            }
        }

        // The spread base is checked against the shape we are building,
        // so `{ x: 10, ..p }` in a `Point` slot requires a `Point` base.
        let shape: Option<Type> = match expected {
            Some(t @ Type::Object(_)) => Some(t.clone()),
            // An explicit `json` annotation stays dynamic.
            Some(Type::Json) => None,
            _ => None,
        };
        let base_ty = match spread {
            Some(base) => Some(self.check_expr(base, shape.as_ref())?),
            None => None,
        };
        let schema_name: Option<String> = match (&shape, &base_ty) {
            (Some(Type::Object(name)), _) => Some(name.clone()),
            (None, Some(Type::Object(name))) if !matches!(expected, Some(Type::Json)) => {
                Some(name.clone())
            }
            _ => None,
        };

        if let Some(name) = schema_name {
            let Some(schema) = self.info.objects.get(&name).cloned() else {
                return Err(terr(format!("unknown type `{name}`"), e.span));
            };
            if let (Some(base), Some(bt)) = (spread, &base_ty) {
                if *bt != Type::Object(name.clone()) {
                    return Err(terr(
                        format!("`..` spread needs a `{name}` value, found `{bt}`"),
                        base.span,
                    ));
                }
            }
            for (id, value) in &named {
                let Some((_, fty)) = schema.fields.iter().find(|(n, _)| *n == id.name) else {
                    return Err(terr(
                        format!("`{name}` has no field `{}`", id.name),
                        id.span,
                    ));
                };
                self.check_expr_to(value, fty, "field value")?;
            }
            // A spread base already carries every field.
            if spread.is_none() {
                for (n, _) in &schema.fields {
                    if !named.iter().any(|(id, _)| id.name == *n) {
                        return Err(terr(format!("missing field `{n}` for `{name}`"), e.span));
                    }
                }
            }
            self.info.object_types.insert(expr_key(e), name.clone());
            return Ok(Type::Object(name));
        }

        // Dynamic json object: every field value is itself json.
        let json = Type::Json;
        for (_, value) in &named {
            let t = self.check_expr(value, Some(&json))?;
            if t == Type::Void {
                return Err(terr("a field cannot hold `void`", value.span));
            }
            // Same conversion a json-typed slot applies (options stored
            // as their JSON form).
            self.coerce(value, &t, &json, "field value")?;
        }
        Ok(Type::Json)
    }

    fn check_assign(
        &mut self,
        e: &Expr,
        op: AssignOp,
        target: &Expr,
        value: &Expr,
    ) -> Result<Type> {
        let tt = self.check_expr(target, None)?;
        self.reject_str_index(target)?;
        self.require_mutable_place(target, "assign to")?;
        match compound_op(op) {
            None => self.check_expr_to(value, &tt, "assignment")?,
            Some(bop) => {
                let vt = self.check_expr(value, None)?;
                let result = binary_type(bop, &tt, &vt).ok_or_else(|| {
                    terr(
                        format!(
                            "operator `{}=` cannot be applied to `{tt}` and `{vt}`",
                            op_symbol(bop)
                        ),
                        e.span,
                    )
                })?;
                if !tt.accepts(&result) {
                    return Err(terr(format!("cannot store `{result}` into `{tt}`"), e.span));
                }
            }
        }
        Ok(tt)
    }

    /// Indexing a string yields a value, not a place (strings are
    /// immutable): `s[i] = ..` is a type error, not a runtime one.
    fn reject_str_index(&mut self, target: &Expr) -> Result<()> {
        match &target.kind {
            ExprKind::Index { target: base, .. } => {
                let bt = self.check_expr(base, None)?;
                if bt == Type::Str {
                    return Err(terr(
                        "cannot assign through a string index (strings are immutable)",
                        target.span,
                    ));
                }
                self.reject_str_index(base)
            }
            ExprKind::Field { target: base, .. } => self.reject_str_index(base),
            _ => Ok(()),
        }
    }

    /// The root variable of a place expression must be a `let`, not a `const`.
    fn require_mutable_place(&self, target: &Expr, verb: &str) -> Result<()> {
        let Some(root) = place_root(target) else {
            return Err(terr("invalid assignment target", target.span));
        };
        match self.lookup_at(root, target.span) {
            Some(v) if v.mutable => Ok(()),
            Some(_) => Err(terr(
                format!(
                    "cannot {verb} `{root}`: it is immutable (declared with `const` or a loop variable)"
                ),
                target.span,
            )),
            None => Err(terr(format!("undefined variable `{root}`"), target.span)),
        }
    }

    // ---- calls --------------------------------------------------------------

    /// `spawn(closure)` / `thread::spawn(closure)`: the argument
    /// must be a closure (a lambda or a function-valued variable);
    /// yields `task<ret>`.
    fn check_spawn(&mut self, e: &Expr, args: &[Expr]) -> Result<Type> {
        expect_arity(e, "spawn", args.len(), 1)?;
        let ty = self.check_expr(&args[0], None)?;
        match ty {
            Type::Function(params, ret) if params.is_empty() => Ok(Type::Task(ret)),
            Type::Function(_, _) => Err(terr(
                "`spawn` expects a closure that takes no arguments (bind values with a lambda: `spawn(|| f(x))`)",
                args[0].span,
            )),
            other => Err(terr(
                format!("`spawn` expects a closure, found `{other}`"),
                args[0].span,
            )),
        }
    }

    /// `sleep_ms(ms)` / `thread::sleep_ms(ms)`: yields `void`.
    fn check_sleep_ms(&mut self, e: &Expr, args: &[Expr]) -> Result<Type> {
        expect_arity(e, "sleep_ms", args.len(), 1)?;
        self.check_expr_to(&args[0], &Type::Int, "argument")?;
        Ok(Type::Void)
    }

    /// Calls through a path: prelude `thread::spawn` /
    /// `thread::sleep_ms`, or a qualified script function
    /// `mod::f(...)`, or a function-valued module item.
    fn check_path_call(&mut self, e: &Expr, segments: &[Ident], args: &[Expr]) -> Result<Type> {
        if segments.len() == 2 && segments[0].name == "thread" {
            return match segments[1].name.as_str() {
                "spawn" => self.check_spawn(e, args),
                "sleep_ms" => self.check_sleep_ms(e, args),
                other => Err(terr(format!("unknown thread function `{other}`"), e.span)),
            };
        }
        // Enum variant constructor: `Shape::Circle(1.5)` (tuple-style
        // fields). Named-style construction is `Shape::Rect { .. }`.
        if segments.len() >= 2 {
            let last = &segments[segments.len() - 1];
            if let Some(enum_key) = self.enum_key_for_path(&segments[..segments.len() - 1], e.span)
            {
                let shown = segments
                    .iter()
                    .map(|s| s.name.as_str())
                    .collect::<Vec<_>>()
                    .join("::");
                let fields = self
                    .info
                    .enums
                    .get(&enum_key)
                    .and_then(|en| en.variants.iter().find(|v| &v.name == &last.name))
                    .map(|v| v.fields.clone());
                let Some(fields) = fields else {
                    return Err(terr(
                        format!("enum `{enum_key}` has no variant `{}`", last.name),
                        e.span,
                    ));
                };
                return match fields {
                    VariantFields::Unit => Err(terr(
                        format!(
                            "variant `{}` carries no data; drop its arguments",
                            last.name
                        ),
                        e.span,
                    )),
                    VariantFields::Tuple(ts) => {
                        if first_label(args).is_some() {
                            return Err(terr(
                                "variant constructors do not take named arguments",
                                e.span,
                            ));
                        }
                        expect_arity(e, &shown, args.len(), ts.len())?;
                        for (a, t) in args.iter().zip(ts.iter()) {
                            self.check_expr_to(a, t, "argument")?;
                        }
                        // The runtime resolves this call's span to the
                        // canonical enum key (see eval_path_call).
                        self.info.paths.insert(expr_key(e), enum_key.clone());
                        Ok(Type::Enum(enum_key))
                    }
                    VariantFields::Named(_) => Err(terr(
                        format!(
                            "variant `{}` has named fields; construct it as `{}` with `{{ field: value }}` entries",
                            last.name, shown
                        ),
                        e.span,
                    )),
                };
            }
        }
        let display = segments
            .iter()
            .map(|s| s.name.as_str())
            .collect::<Vec<_>>()
            .join("::");
        if segments.len() >= 2 {
            if let Some((prefix, rest)) = self.path_module(segments, e.span) {
                let rest_name = rest
                    .iter()
                    .map(|s| s.name.as_str())
                    .collect::<Vec<_>>()
                    .join("::");
                let key = format!("{prefix}::{rest_name}");
                if self.info.functions.contains_key(&key) {
                    return self.check_script_call(e, &key, &display, args);
                }
                if segments.len() == 2 {
                    if let Some(global) = self.scopes.first() {
                        if let Some(v) = global.get(&key) {
                            let ty = v.ty.clone();
                            return match ty {
                                Type::Function(params, ret) => {
                                    if let Some(label) = first_label(args) {
                                        return Err(terr(
                                            format!(
                                                "named arguments are not supported for function values (parameter `{}`)",
                                                label.name
                                            ),
                                            label.span,
                                        ));
                                    }
                                    expect_arity(e, &display, args.len(), params.len())?;
                                    for (arg, ty) in args.iter().zip(&params) {
                                        self.check_expr_to(arg, ty, "argument")?;
                                    }
                                    Ok(*ret)
                                }
                                _ => Err(terr(format!("`{display}` is not a function"), e.span)),
                            };
                        }
                    }
                }
                return Err(terr(format!("unknown function `{display}`"), e.span));
            }
            // Not a module path: `Point::len(..)` calls a method as a
            // plain function (the type name is the prefix). Restricted to
            // type names, so an unimported module's canonical name stays
            // inaccessible (`math::double` needs `import math;`).
            let first = &segments[0].name;
            let is_type = Type::from_primitive_name(first).is_some()
                || matches!(
                    first.as_str(),
                    "vec" | "option" | "result" | "task" | "tuple"
                )
                || self.candidates(first, e.span).iter().any(|k| {
                    self.info.objects.contains_key(k)
                        || self.info.enums.contains_key(k)
                        || self.info.host_types.contains(k)
                });
            if is_type {
                if let Some(key) = self.fn_key(&display, e.span) {
                    return self.check_script_call(e, &key, &display, args);
                }
            }
        }
        Err(terr(format!("unknown function `{display}`"), e.span))
    }

    /// Check a call against a registered script-function signature
    /// (positional or named arguments), recording the named-arg
    /// binding for the interpreter.
    fn check_script_call(
        &mut self,
        e: &Expr,
        key: &str,
        display: &str,
        args: &[Expr],
    ) -> Result<Type> {
        let sig = self.info.functions.get(key).cloned().expect("script sig");
        if first_label(args).is_none() {
            let required = sig.required_params();
            if args.len() < required || args.len() > sig.params.len() {
                let want = if required == sig.params.len() {
                    format!("{required}")
                } else {
                    format!("{required} to {}", sig.params.len())
                };
                return Err(terr(
                    format!("`{display}` expects {want} argument(s), got {}", args.len()),
                    e.span,
                ));
            }
            for (arg, p) in args.iter().zip(&sig.params) {
                self.check_expr_to(arg, &p.ty, "argument")?;
            }
            return Ok(sig.ret);
        }
        let mut order: Vec<Option<usize>> = vec![None; sig.params.len()];
        let mut bound = vec![false; sig.params.len()];
        let mut next_pos = 0usize;
        for (ai, arg) in args.iter().enumerate() {
            let (label, value) = peel_named(arg);
            let pi = match label {
                Some(l) => match sig.params.iter().position(|p| p.name == l.name) {
                    Some(pi) => pi,
                    None => {
                        return Err(terr(
                            format!("`{display}` has no parameter `{}`", l.name),
                            l.span,
                        ));
                    }
                },
                None => {
                    while next_pos < sig.params.len() && bound[next_pos] {
                        next_pos += 1;
                    }
                    if next_pos >= sig.params.len() {
                        return Err(terr(
                            format!(
                                "`{display}` expects at most {} argument(s), got {}",
                                sig.params.len(),
                                args.len()
                            ),
                            e.span,
                        ));
                    }
                    next_pos
                }
            };
            if bound[pi] {
                let sp = label.map(|l| l.span).unwrap_or(arg.span);
                return Err(terr(
                    format!(
                        "argument `{}` given twice in call to `{display}`",
                        sig.params[pi].name
                    ),
                    sp,
                ));
            }
            bound[pi] = true;
            order[pi] = Some(ai);
            self.check_expr_to(value, &sig.params[pi].ty, "argument")?;
        }
        for (pi, p) in sig.params.iter().enumerate() {
            if !bound[pi] && !p.has_default {
                return Err(terr(
                    format!("missing argument `{}` for `{display}`", p.name),
                    e.span,
                ));
            }
        }
        self.info.call_orders.insert(expr_key(e), order);
        Ok(sig.ret)
    }

    fn check_named_call(&mut self, e: &Expr, name: &str, args: &[Expr]) -> Result<Type> {
        // Qualified deferred names (`defer mod::f(..)`) arrive here
        // with the joined path as `name`.
        if name.contains("::") {
            let segments: Vec<Ident> = name
                .split("::")
                .map(|s| Ident {
                    name: s.to_string(),
                    span: e.span,
                })
                .collect();
            return self.check_path_call(e, &segments, args);
        }
        if let Some(var_ty) = self.lookup_at(name, e.span).map(|v| v.ty.clone()) {
            return match var_ty {
                Type::Function(params, ret) => {
                    if let Some(label) = first_label(args) {
                        return Err(terr(
                            format!(
                                "named arguments are not supported for function values (parameter `{}`)",
                                label.name
                            ),
                            label.span,
                        ));
                    }
                    expect_arity(e, name, args.len(), params.len())?;
                    for (arg, ty) in args.iter().zip(&params) {
                        self.check_expr_to(arg, ty, "argument")?;
                    }
                    Ok(*ret)
                }
                _ => Err(terr(
                    format!("`{name}` is a variable, not a function"),
                    e.span,
                )),
            };
        }

        let overridden = SOFT_BUILTINS.contains(&name)
            && (self.fn_key(name, e.span).is_some() || self.host.get(name).is_some());

        // Labels are supported only for script-defined functions
        // (handled further below); everywhere else they are an error
        // with the label's own span.
        if let Some(label) = first_label(args) {
            let script_fn_ok = self.fn_key(name, e.span).is_some()
                && !(SOFT_BUILTINS.contains(&name) && !overridden);
            if !script_fn_ok {
                return Err(terr(
                    format!(
                        "named arguments are not supported for `{name}` (parameter `{}`)",
                        label.name
                    ),
                    label.span,
                ));
            }
        }

        match name {
            "abs" | "min" | "max" | "floor" | "ceil" | "round" | "sqrt" | "pow" | "sin" | "cos"
            | "atan2"
                if !overridden =>
            {
                let want = if matches!(name, "min" | "max" | "pow" | "atan2") {
                    2
                } else {
                    1
                };
                expect_arity(e, name, args.len(), want)?;
                let mut all_int = true;
                let mut first = Type::Int;
                for (i, a) in args.iter().enumerate() {
                    let t = self.check_expr(a, None)?;
                    if !t.is_numeric() {
                        return Err(terr(
                            format!("`{name}` expects numbers, found `{t}`"),
                            a.span,
                        ));
                    }
                    all_int &= t == Type::Int;
                    if i == 0 {
                        first = t;
                    }
                }
                return Ok(match name {
                    "abs" => first,
                    "min" | "max" => {
                        if all_int {
                            Type::Int
                        } else {
                            Type::Float
                        }
                    }
                    "floor" | "ceil" | "round" => Type::Int,
                    _ => Type::Float,
                });
            }
            "rand" if !overridden => {
                expect_arity(e, name, args.len(), 0)?;
                return Ok(Type::Float);
            }
            "rand_int" if !overridden => {
                expect_arity(e, name, args.len(), 1)?;
                let t = self.check_expr(&args[0], None)?;
                if t != Type::Int {
                    return Err(terr(
                        format!("`rand_int` expects an int max, found `{t}`"),
                        args[0].span,
                    ));
                }
                return Ok(Type::Int);
            }
            "rand_range" if !overridden => {
                expect_arity(e, name, args.len(), 2)?;
                self.check_expr_to(&args[0], &Type::Int, "min")?;
                self.check_expr_to(&args[1], &Type::Int, "max")?;
                return Ok(Type::Int);
            }
            "rand_float" if !overridden => {
                expect_arity(e, name, args.len(), 2)?;
                self.check_expr_to(&args[0], &Type::Float, "min")?;
                self.check_expr_to(&args[1], &Type::Float, "max")?;
                return Ok(Type::Float);
            }
            "base64_encode" | "hex_encode" if !overridden => {
                expect_arity(e, name, args.len(), 1)?;
                self.check_expr_to(&args[0], &Type::Str, "argument")?;
                return Ok(Type::Str);
            }
            "base64_decode" | "hex_decode" if !overridden => {
                expect_arity(e, name, args.len(), 1)?;
                self.check_expr_to(&args[0], &Type::Str, "argument")?;
                return Ok(Type::Result(Box::new(Type::Str), Box::new(Type::Str)));
            }
            "utf8_bytes" if !overridden => {
                expect_arity(e, name, args.len(), 1)?;
                self.check_expr_to(&args[0], &Type::Str, "argument")?;
                return Ok(Type::Vec(Box::new(Type::Int)));
            }
            "utf8_from_bytes" if !overridden => {
                expect_arity(e, name, args.len(), 1)?;
                self.check_expr_to(&args[0], &Type::Vec(Box::new(Type::Int)), "argument")?;
                return Ok(Type::Result(Box::new(Type::Str), Box::new(Type::Str)));
            }
            "str" => {
                expect_arity(e, name, args.len(), 1)?;
                let t = self.check_expr(&args[0], None)?;
                if t == Type::Void {
                    return Err(terr("`str` cannot take a `void` value", args[0].span));
                }
                return Ok(Type::Str);
            }
            "write" => return self.check_write(e, args),
            "flush" => return self.check_flush(e, args),
            "print" => return self.check_print(e, args),
            "typeof" => {
                expect_arity(e, "typeof", args.len(), 1)?;
                let t = self.check_expr(&args[0], None)?;
                if t == Type::Void {
                    return Err(terr("`typeof` cannot take a `void` value", args[0].span));
                }
                return Ok(Type::Descriptor);
            }
            "ord" => {
                expect_arity(e, "ord", args.len(), 1)?;
                self.check_expr_to(&args[0], &Type::Str, "argument")?;
                return Ok(Type::Int);
            }
            "chr" => {
                expect_arity(e, "chr", args.len(), 1)?;
                self.check_expr_to(&args[0], &Type::Int, "argument")?;
                return Ok(Type::Option(Box::new(Type::Str)));
            }
            "int" | "float" => {
                expect_arity(e, name, args.len(), 1)?;
                let t = self.check_expr(&args[0], None)?;
                if !t.is_numeric() {
                    return Err(terr(
                        format!("`{name}` expects a number, found `{t}`"),
                        args[0].span,
                    ));
                }
                return Ok(if name == "int" {
                    Type::Int
                } else {
                    Type::Float
                });
            }
            "json_parse" => {
                expect_arity(e, name, args.len(), 1)?;
                self.check_expr_to(&args[0], &Type::Str, "argument")?;
                return Ok(Type::Result(Box::new(Type::Json), Box::new(Type::Str)));
            }
            "serialize" | "serialize_pretty" => {
                expect_arity(e, name, args.len(), 1)?;
                let bare_js = matches!(&args[0].kind, ExprKind::Ident(n) if self.candidates(n, args[0].span).iter().any(|k| self.info.js_names.contains(k)));
                let ty = self.check_expr(&args[0], Some(&Type::Json))?;
                // A `json` slot accepts every non-void type (enums
                // included); `js` values (and bare `@js` names) join
                // them, rendered as JavaScript source at runtime.
                if ty == Type::Void && !bare_js {
                    return Err(terr(
                        format!("argument: expected `json`, found `{ty}`"),
                        args[0].span,
                    ));
                }
                return Ok(Type::Str);
            }
            "map" if !overridden => {
                expect_arity(e, name, args.len(), 2)?;
                let elem = self.vec_elem_type(&args[0], name)?;
                let sig = self.check_lambda_arg(&args[1], &[elem], None, name)?;
                let Type::Function(_, ret) = sig else {
                    unreachable!()
                };
                return Ok(Type::Vec(ret));
            }
            "filter" if !overridden => {
                expect_arity(e, name, args.len(), 2)?;
                let elem = self.vec_elem_type(&args[0], name)?;
                self.check_lambda_arg(&args[1], &[elem.clone()], Some(&Type::Bool), name)?;
                return Ok(Type::Vec(Box::new(elem)));
            }
            "fold" if !overridden => {
                expect_arity(e, name, args.len(), 3)?;
                let elem = self.vec_elem_type(&args[0], name)?;
                let init = self.check_expr(&args[1], None)?;
                self.check_lambda_arg(&args[2], &[init.clone(), elem], Some(&init), name)?;
                return Ok(init);
            }
            "sort_by" if !overridden => {
                expect_arity(e, name, args.len(), 2)?;
                let elem = self.vec_elem_type(&args[0], name)?;
                let sig = self.check_lambda_arg(&args[1], &[elem.clone()], None, name)?;
                let Type::Function(_, key) = &sig else {
                    unreachable!()
                };
                if !matches!(
                    &**key,
                    Type::Int | Type::Float | Type::Str | Type::Bool | Type::Json
                ) {
                    return Err(terr(
                        format!(
                            "`sort_by` keys must be `int`, `float`, `str` or `bool`, found `{key}`"
                        ),
                        args[1].span,
                    ));
                }
                return Ok(Type::Vec(Box::new(elem)));
            }
            "spawn" if !overridden => {
                return self.check_spawn(e, args);
            }
            "sleep_ms" if !overridden => {
                return self.check_sleep_ms(e, args);
            }
            _ => {}
        }

        if let Some(sig) = self
            .fn_key(name, e.span)
            .and_then(|k| self.info.functions.get(&k).cloned())
        {
            if first_label(args).is_none() {
                let required = sig.required_params();
                if args.len() < required || args.len() > sig.params.len() {
                    let want = if required == sig.params.len() {
                        format!("{required}")
                    } else {
                        format!("{required} to {}", sig.params.len())
                    };
                    return Err(terr(
                        format!("`{name}` expects {want} argument(s), got {}", args.len()),
                        e.span,
                    ));
                }
                for (arg, p) in args.iter().zip(&sig.params) {
                    self.check_expr_to(arg, &p.ty, "argument")?;
                }
                return Ok(sig.ret);
            }

            // Named arguments: positional args fill the next unbound
            // parameters in order; labels bind by parameter name.
            // Unbound parameters must have defaults.
            let mut order: Vec<Option<usize>> = vec![None; sig.params.len()];
            let mut bound = vec![false; sig.params.len()];
            let mut next_pos = 0usize;
            for (ai, arg) in args.iter().enumerate() {
                let (label, value) = peel_named(arg);
                let pi = match label {
                    Some(l) => match sig.params.iter().position(|p| p.name == l.name) {
                        Some(pi) => pi,
                        None => {
                            return Err(terr(
                                format!("`{name}` has no parameter `{}`", l.name),
                                l.span,
                            ));
                        }
                    },
                    None => {
                        while next_pos < sig.params.len() && bound[next_pos] {
                            next_pos += 1;
                        }
                        if next_pos >= sig.params.len() {
                            return Err(terr(
                                format!(
                                    "`{name}` expects at most {} argument(s), got {}",
                                    sig.params.len(),
                                    args.len()
                                ),
                                e.span,
                            ));
                        }
                        next_pos
                    }
                };
                if bound[pi] {
                    let sp = label.map(|l| l.span).unwrap_or(arg.span);
                    return Err(terr(
                        format!(
                            "argument `{}` given twice in call to `{name}`",
                            sig.params[pi].name
                        ),
                        sp,
                    ));
                }
                bound[pi] = true;
                order[pi] = Some(ai);
                self.check_expr_to(value, &sig.params[pi].ty, "argument")?;
            }
            for (pi, p) in sig.params.iter().enumerate() {
                if !bound[pi] && !p.has_default {
                    return Err(terr(
                        format!("missing argument `{}` for `{name}`", p.name),
                        e.span,
                    ));
                }
            }
            self.info.call_orders.insert(expr_key(e), order);
            return Ok(sig.ret);
        }

        let host: &'a HostRegistry = self.host;
        if let Some(hf) = host.get(name) {
            if let Some(label) = first_label(args) {
                return Err(terr(
                    format!(
                        "host function `{name}` does not accept named arguments (parameter `{}`)",
                        label.name
                    ),
                    label.span,
                ));
            }
            expect_arity(e, name, args.len(), hf.params.len())?;
            for (arg, ty) in args.iter().zip(&hf.params) {
                self.check_expr_to(arg, ty, "argument")?;
            }
            return Ok(hf.ret.clone());
        }

        Err(terr(format!("unknown function `{name}`"), e.span))
    }
    /// `write(value)`. String literals with `{}` placeholders were turned into
    /// a single template expression by the parser, so by now `write` takes
    /// exactly one value.
    fn check_write(&mut self, e: &Expr, args: &[Expr]) -> Result<Type> {
        expect_arity(e, "write", args.len(), 1)?;
        let t = self.check_expr(&args[0], None)?;
        if t == Type::Void {
            return Err(terr("cannot write a `void` value", args[0].span));
        }
        Ok(Type::Void)
    }

    fn check_flush(&mut self, e: &Expr, args: &[Expr]) -> Result<Type> {
        expect_arity(e, "write", args.len(), 0)?;
        Ok(Type::Void)
    }

    /// `print(value)`. String literals with `{}` placeholders were turned into
    /// a single template expression by the parser, so by now `print` takes
    /// exactly one value.
    fn check_print(&mut self, e: &Expr, args: &[Expr]) -> Result<Type> {
        expect_arity(e, "print", args.len(), 1)?;
        let t = self.check_expr(&args[0], None)?;
        if t == Type::Void {
            return Err(terr("cannot print a `void` value", args[0].span));
        }
        Ok(Type::Void)
    }

    // ---- match -----------------------------------------------------------------

    fn check_match(
        &mut self,
        span: Span,
        scrutinee: &Expr,
        arms: &[MatchArm],
        as_value: bool,
        expected: Option<&Type>,
    ) -> Result<Type> {
        let st = self.check_expr(scrutinee, None)?;
        if st == Type::Void {
            return Err(terr("cannot match on a `void` value", scrutinee.span));
        }

        let mut arm_results: Vec<(Type, &Expr)> = Vec::new();
        // Block arms of a value match: checked after the expression arms
        // (their block tail is the arm's value, see below). The arm's
        // pattern bindings travel with the block so they are in scope
        // when it is checked.
        let mut block_arms: Vec<(&Block, Vec<(String, Type)>, Span)> = Vec::new();
        for arm in arms {
            let mut binds: Vec<(String, Type)> = Vec::new();
            self.check_pat(&arm.pattern, &st, &mut binds)?;

            self.scopes.push(HashMap::new());
            let mut outcome: Result<()> = Ok(());
            for (name, ty) in &binds {
                let id = Ident {
                    name: name.clone(),
                    span: arm.pattern.span,
                };
                if let Err(err) = self.declare(&id, ty.clone(), false) {
                    outcome = Err(err);
                    break;
                }
            }
            if outcome.is_ok() {
                outcome = match &arm.body {
                    ArmBody::Block(b) => {
                        if as_value {
                            block_arms.push((b, binds.clone(), arm.pattern.span));
                            Ok(())
                        } else {
                            self.check_stmts(&b.stmts)
                        }
                    }
                    ArmBody::Expr(body) => match self.check_expr(body, expected) {
                        Ok(t) => {
                            arm_results.push((t, body));
                            Ok(())
                        }
                        Err(err) => Err(err),
                    },
                };
            }
            self.scopes.pop();
            outcome?;
        }

        let mut pats: Vec<&Pat> = Vec::new();
        for arm in arms {
            flatten_alternatives(&arm.pattern, &mut pats);
        }
        let missing = self.missing_cases(&st, &pats);
        if !missing.is_empty() {
            return Err(terr(
                format!("non-exhaustive match: missing {}", missing.join(", ")),
                span,
            ));
        }

        if !as_value {
            return Ok(Type::Void);
        }
        // Unify the expression arms.
        let mut expr_result: Option<Type> = None;
        for (t, body) in &arm_results {
            if *t == Type::Void {
                return Err(terr(
                    "every arm of a `match` used as a value must produce a value",
                    body.span,
                ));
            }
            expr_result = Some(match expr_result {
                None => t.clone(),
                Some(result) if result.accepts(t) => result,
                Some(result) if t.accepts(&result) => t.clone(),
                Some(result) => {
                    return Err(terr(
                        format!("match arms have incompatible types `{result}` and `{t}`"),
                        body.span,
                    ));
                }
            });
        }
        if block_arms.is_empty() {
            if expr_result == Some(Type::Float) {
                for (t, body) in &arm_results {
                    if *t == Type::Int {
                        self.info.coerce_flag(expr_key(body), COERCE_FLOAT);
                    }
                }
            }
            return Ok(expr_result.unwrap_or(Type::Void));
        }
        // Block arms: the block's tail is the arm's value. The target is
        // the type the expression arms agree on (or the expected slot,
        // widened to it when it accepts that type).
        let target = match (expr_result.clone(), expected) {
            (Some(t), Some(e)) if !t.accepts(e) && e.accepts(&t) => e.clone(),
            (Some(t), _) => t,
            (None, Some(e)) => e.clone(),
            (None, None) => {
                return Err(terr(
                    "cannot infer the type of a block `match` arm; annotate the match",
                    span,
                ));
            }
        };
        for (b, arm_binds, pat_span) in &block_arms {
            self.scopes.push(HashMap::new());
            let mut outcome: Result<()> = Ok(());
            for (name, ty) in arm_binds {
                let id = Ident {
                    name: name.clone(),
                    span: *pat_span,
                };
                if let Err(err) = self.declare(&id, ty.clone(), false) {
                    outcome = Err(err);
                    break;
                }
            }
            if outcome.is_ok() {
                outcome = self.check_block_value(b, &target);
            }
            self.scopes.pop();
            outcome?;
        }
        if target == Type::Float {
            for (t, body) in &arm_results {
                if *t == Type::Int {
                    self.info.coerce_flag(expr_key(body), COERCE_FLOAT);
                }
            }
        }
        Ok(target)
    }

    /// Check a pattern against the type it is matched with; variables it
    /// binds are appended to `binds`.
    fn check_pat(&mut self, pat: &Pat, ty: &Type, binds: &mut Vec<(String, Type)>) -> Result<()> {
        let mismatch = |what: &str| {
            terr(
                format!("pattern {what} cannot match a value of type `{ty}`"),
                pat.span,
            )
        };
        match &pat.kind {
            PatKind::Wildcard => Ok(()),
            PatKind::Ident(name) => {
                if let Type::Enum(en) = ty {
                    let is_variant = self
                        .info
                        .enums
                        .get(en)
                        .map(|schema| schema.variants.iter().any(|v| v.name == *name))
                        .unwrap_or(false);
                    if is_variant {
                        self.info
                            .variant_patterns
                            .insert((pat.span.start, pat.span.end));
                        return Ok(());
                    }
                }
                binds.push((name.clone(), ty.clone()));
                Ok(())
            }
            PatKind::Variant {
                segments,
                args,
                named,
                rest,
            } => {
                let variant = segments.last().map(|s| s.as_str()).unwrap_or("");
                let shown = segments.join("::");
                // Segments before the variant name the enum: bare
                // (`Circle`, the matched type names it) or qualified
                // (`Color` / `mod::Color`).
                let enum_segs: Vec<Ident> = segments[..segments.len().saturating_sub(1)]
                    .iter()
                    .map(|s| Ident {
                        name: s.clone(),
                        span: pat.span,
                    })
                    .collect();
                let enum_key = if enum_segs.is_empty() {
                    match ty {
                        Type::Enum(en) => Some(en.clone()),
                        _ => None,
                    }
                } else {
                    self.enum_key_for_path(&enum_segs, pat.span)
                };
                match ty {
                    Type::Enum(en) if Some(en) == enum_key.as_ref() => {
                        let fields = self
                            .info
                            .enums
                            .get(en)
                            .and_then(|schema| schema.variants.iter().find(|v| v.name == variant))
                            .map(|v| v.fields.clone());
                        let Some(fields) = fields else {
                            return Err(terr(
                                format!("enum `{en}` has no variant `{variant}`"),
                                pat.span,
                            ));
                        };
                        // Canonical key for the runtime matcher: the
                        // value carries the module-qualified enum name,
                        // including for bare variant patterns.
                        if let Some(key) = &enum_key {
                            self.info
                                .paths
                                .insert((pat.span.start, pat.span.end), key.clone());
                        }
                        if args.is_empty() && named.is_empty() && !rest {
                            // Bare variant pattern: a data variant's
                            // payload is ignored.
                            return Ok(());
                        }
                        match &fields {
                            VariantFields::Unit => Err(terr(
                                format!(
                                    "variant `{variant}` carries no data; drop its payload pattern"
                                ),
                                pat.span,
                            )),
                            VariantFields::Tuple(ts) => {
                                if !named.is_empty() || *rest {
                                    return Err(terr(
                                        format!(
                                            "variant `{variant}` has tuple-style fields; use `{}(..)`",
                                            shown
                                        ),
                                        pat.span,
                                    ));
                                }
                                if args.len() != ts.len() {
                                    return Err(terr(
                                        format!(
                                            "variant `{variant}` has {} field(s); its pattern has {}",
                                            ts.len(),
                                            args.len()
                                        ),
                                        pat.span,
                                    ));
                                }
                                for (p, t) in args.iter().zip(ts.iter()) {
                                    self.check_pat(p, t, binds)?;
                                }
                                Ok(())
                            }
                            VariantFields::Named(fs) => {
                                if !args.is_empty() {
                                    return Err(terr(
                                        format!(
                                            "variant `{variant}` has named-style fields; use `{} {{ .. }}`",
                                            shown
                                        ),
                                        pat.span,
                                    ));
                                }
                                let mut seen: Vec<&str> = Vec::new();
                                for (fname, rename) in named {
                                    let Some(fty) =
                                        fs.iter().find(|(n, _)| n == fname).map(|(_, t)| t.clone())
                                    else {
                                        return Err(terr(
                                            format!("variant `{variant}` has no field `{fname}`"),
                                            pat.span,
                                        ));
                                    };
                                    if seen.contains(&fname.as_str()) {
                                        return Err(terr(
                                            format!(
                                                "duplicate field `{fname}` in the pattern for `{variant}`"
                                            ),
                                            pat.span,
                                        ));
                                    }
                                    seen.push(fname);
                                    let bname = rename.clone().unwrap_or_else(|| fname.clone());
                                    binds.push((bname, fty));
                                }
                                if !*rest && seen.len() != fs.len() {
                                    let missing: Vec<String> = fs
                                        .iter()
                                        .map(|(n, _)| n.as_str())
                                        .filter(|n| !seen.contains(n))
                                        .map(|n| format!("`{n}`"))
                                        .collect();
                                    return Err(terr(
                                        format!(
                                            "pattern for `{variant}` is missing field(s) {} (add `..` to ignore the rest)",
                                            missing.join(", ")
                                        ),
                                        pat.span,
                                    ));
                                }
                                Ok(())
                            }
                        }
                    }
                    _ => Err(mismatch(&format!("`{shown}`"))),
                }
            }
            PatKind::Int(_) => {
                if matches!(ty, Type::Int | Type::Json) {
                    Ok(())
                } else {
                    Err(mismatch("with an int"))
                }
            }
            PatKind::Str(_) => {
                if matches!(ty, Type::Str | Type::Json) {
                    Ok(())
                } else {
                    Err(mismatch("with a string"))
                }
            }
            PatKind::Bool(_) => {
                if matches!(ty, Type::Bool | Type::Json) {
                    Ok(())
                } else {
                    Err(mismatch("with a bool"))
                }
            }
            PatKind::None => match ty {
                Type::Option(_) => Ok(()),
                _ => Err(mismatch("`none`")),
            },
            PatKind::Some(inner) => match ty {
                Type::Option(t) => {
                    let t = (**t).clone();
                    self.check_pat(inner, &t, binds)
                }
                _ => Err(mismatch("`some(..)`")),
            },
            PatKind::Ok(inner) => match ty {
                Type::Result(t, _) => {
                    let t = (**t).clone();
                    self.check_pat(inner, &t, binds)
                }
                _ => Err(mismatch("`ok(..)`")),
            },
            PatKind::Err(inner) => match ty {
                Type::Result(_, e) => {
                    let e = (**e).clone();
                    self.check_pat(inner, &e, binds)
                }
                _ => Err(mismatch("`err(..)`")),
            },
            PatKind::Tuple(elems) => match ty {
                Type::Tuple(ts) => {
                    if ts.len() != elems.len() {
                        return Err(terr(
                            format!(
                                "tuple has {} element(s), but the pattern binds {}",
                                ts.len(),
                                elems.len()
                            ),
                            pat.span,
                        ));
                    }
                    for (p, t) in elems.iter().zip(ts.iter()) {
                        self.check_pat(p, t, binds)?;
                    }
                    Ok(())
                }
                Type::Json => {
                    for p in elems {
                        self.check_pat(p, &Type::Json, binds)?;
                    }
                    Ok(())
                }
                _ => Err(mismatch("`(..)`")),
            },
            PatKind::Or(alts) => {
                for alt in alts {
                    let mut inner_binds = Vec::new();
                    self.check_pat(alt, ty, &mut inner_binds)?;
                    if !inner_binds.is_empty() {
                        return Err(terr(
                            "alternatives in an or-pattern cannot bind variables",
                            alt.span,
                        ));
                    }
                }
                Ok(())
            }
        }
    }

    /// Is this pattern a wildcard or a variable (it matches everything)?
    fn is_catch_all(&self, pat: &Pat) -> bool {
        match &pat.kind {
            PatKind::Wildcard => true,
            PatKind::Ident(_) => !self
                .info
                .variant_patterns
                .contains(&(pat.span.start, pat.span.end)),
            PatKind::Tuple(elems) => elems.iter().all(|p| self.is_catch_all(p)),
            _ => false,
        }
    }

    /// The values that `pats` (flattened alternatives) do not cover; empty
    /// when the match is exhaustive.
    fn missing_cases(&self, ty: &Type, pats: &[&'a Pat]) -> Vec<String> {
        if pats.iter().any(|p| self.is_catch_all(p)) {
            return Vec::new();
        }
        match ty {
            Type::Enum(en) => {
                let Some(schema) = self.info.enums.get(en) else {
                    return Vec::new();
                };
                let covered: HashSet<&str> = pats
                    .iter()
                    .filter_map(|p| match &p.kind {
                        PatKind::Variant { segments, .. } => segments.last().map(|s| s.as_str()),
                        PatKind::Ident(name)
                            if self
                                .info
                                .variant_patterns
                                .contains(&(p.span.start, p.span.end)) =>
                        {
                            Some(name.as_str())
                        }
                        _ => None,
                    })
                    .collect();
                schema
                    .variants
                    .iter()
                    .filter(|v| !covered.contains(v.name.as_str()))
                    .map(|v| format!("`{en}::{}`", v.name))
                    .collect()
            }
            Type::Bool => {
                let mut missing = Vec::new();
                for want in [true, false] {
                    if !pats
                        .iter()
                        .any(|p| matches!(p.kind, PatKind::Bool(b) if b == want))
                    {
                        missing.push(want.to_string());
                    }
                }
                missing
            }
            Type::Option(inner) => {
                let mut missing = Vec::new();
                if !pats.iter().any(|p| matches!(p.kind, PatKind::None)) {
                    missing.push("`none`".to_string());
                }
                let mut inner_pats: Vec<&'a Pat> = Vec::new();
                for p in pats {
                    if let PatKind::Some(i) = &p.kind {
                        flatten_alternatives(i, &mut inner_pats);
                    }
                }
                if !self.missing_cases(inner, &inner_pats).is_empty() {
                    missing.push("`some(_)`".to_string());
                }
                missing
            }
            Type::Result(ok, err) => {
                let mut missing = Vec::new();
                let mut ok_pats: Vec<&'a Pat> = Vec::new();
                let mut err_pats: Vec<&'a Pat> = Vec::new();
                for p in pats {
                    match &p.kind {
                        PatKind::Ok(i) => flatten_alternatives(i, &mut ok_pats),
                        PatKind::Err(i) => flatten_alternatives(i, &mut err_pats),
                        _ => {}
                    }
                }
                if !self.missing_cases(ok, &ok_pats).is_empty() {
                    missing.push("`ok(_)`".to_string());
                }
                if !self.missing_cases(err, &err_pats).is_empty() {
                    missing.push("`err(_)`".to_string());
                }
                missing
            }
            _ => vec!["a catch-all `_` arm".to_string()],
        }
    }

    fn check_method_call(
        &mut self,
        e: &Expr,
        target: &Expr,
        name: &str,
        args: &[Expr],
    ) -> Result<Type> {
        if let Some(label) = first_label(args) {
            return Err(terr(
                format!(
                    "methods do not accept named arguments (parameter `{}`)",
                    label.name
                ),
                label.span,
            ));
        }
        let tt = self.check_expr(target, None)?;
        // A user method (`fn Point::len`, `fn int::double`, ...) wins over
        // the built-in methods: the type name is its namespace. Only the
        // types that have a plain name are considered (not `vec<T>` etc.).
        if matches!(
            tt,
            Type::Int | Type::Float | Type::Bool | Type::Str | Type::Json | Type::Object(_)
        ) {
            let method_key = format!("{tt}::{name}");
            if let Some(sig) = self.info.functions.get(&method_key).cloned() {
                return self.check_method_sig(e, &tt, name, &method_key, &sig, args);
            }
        }
        // Generic types have no plain name to prefix with, so they use
        // their base: `fn vec::sum(d: json)` serves every `vec<T>` (the
        // receiver parameter decides which elements it accepts).
        if let Some(base) = generic_base(&tt) {
            let method_key = format!("{base}::{name}");
            if let Some(sig) = self.info.functions.get(&method_key).cloned() {
                return self.check_method_sig(e, &tt, name, &method_key, &sig, args);
            }
        }
        match &tt {
            Type::Vec(elem) => {
                let elem = (**elem).clone();
                self.check_vec_method(e, target, name, &elem, args)
            }
            Type::Str => self.check_str_method(e, name, args),
            Type::Task(inner) if name == "join" => {
                expect_arity(e, name, args.len(), 0)?;
                Ok(Type::Result(inner.clone(), Box::new(Type::Str)))
            }
            Type::Task(inner) if name == "join_timeout" => {
                expect_arity(e, name, args.len(), 1)?;
                self.check_expr_to(&args[0], &Type::Int, "timeout")?;
                let result = Type::Result(inner.clone(), Box::new(Type::Str));
                Ok(Type::Option(Box::new(result)))
            }
            Type::Task(_) if name == "cancel" => {
                expect_arity(e, name, args.len(), 0)?;
                Ok(Type::Void)
            }
            Type::Option(inner) if name == "unwrap_or" => {
                expect_arity(e, name, args.len(), 1)?;
                self.check_expr_to(&args[0], inner, "fallback")?;
                Ok((**inner).clone())
            }
            Type::Result(ok, _) if name == "unwrap_or" => {
                expect_arity(e, name, args.len(), 1)?;
                self.check_expr_to(&args[0], ok, "fallback")?;
                Ok((**ok).clone())
            }
            // A schema value is still json: it keeps the json methods
            // (unless a schema method of the same name was taken above).
            Type::Object(_) => self.check_json_method(e, target, name, args),
            Type::Json => self.check_json_method(e, target, name, args),
            _ => Err(terr(format!("type `{tt}` has no method `{name}`"), e.span)),
        }
    }

    /// Check the arguments of a schema method call: the receiver is the
    /// method's first parameter (already type-checked), the call's
    /// arguments map onto the rest positionally.
    fn check_method_sig(
        &mut self,
        e: &Expr,
        recv_ty: &Type,
        name: &str,
        key: &str,
        sig: &FnSig,
        args: &[Expr],
    ) -> Result<Type> {
        let Some(recv_param) = sig.params.first() else {
            return Err(terr(
                format!("method `{key}` declares no receiver parameter"),
                e.span,
            ));
        };
        if !recv_param.ty.accepts(recv_ty) {
            return Err(terr(
                format!(
                    "method `{key}` expects a `{}` receiver, not `{recv_ty}`",
                    recv_param.ty
                ),
                e.span,
            ));
        }
        let params = &sig.params[1..];
        let required = params.iter().filter(|p| !p.has_default).count();
        if args.len() < required || args.len() > params.len() {
            let want = if required == params.len() {
                format!("{required}")
            } else {
                format!("{required} to {}", params.len())
            };
            return Err(terr(
                format!(
                    "`{name}` expects {want} argument(s) after the receiver, got {}",
                    args.len()
                ),
                e.span,
            ));
        }
        for (arg, p) in args.iter().zip(params) {
            self.check_expr_to(arg, &p.ty, "argument")?;
        }
        self.info.method_calls.insert(expr_key(e), key.to_string());
        Ok(sig.ret.clone())
    }

    /// Methods on `vec<T>`.
    fn check_vec_method(
        &mut self,
        e: &Expr,
        target: &Expr,
        name: &str,
        elem: &Type,
        args: &[Expr],
    ) -> Result<Type> {
        let vec_ty = Type::Vec(Box::new(elem.clone()));
        let opt = |t: &Type| Type::Option(Box::new(t.clone()));
        match name {
            "len" => {
                expect_arity(e, name, args.len(), 0)?;
                Ok(Type::Int)
            }
            "is_empty" => {
                expect_arity(e, name, args.len(), 0)?;
                Ok(Type::Bool)
            }
            "first" | "last" => {
                expect_arity(e, name, args.len(), 0)?;
                Ok(opt(elem))
            }
            "contains" | "index_of" => {
                expect_arity(e, name, args.len(), 1)?;
                self.check_expr_to(&args[0], elem, "argument")?;
                Ok(if name == "contains" {
                    Type::Bool
                } else {
                    opt(&Type::Int)
                })
            }
            "get" => {
                expect_arity(e, name, args.len(), 1)?;
                self.check_expr_to(&args[0], &Type::Int, "index")?;
                Ok(opt(elem))
            }
            "slice" => {
                expect_arity(e, name, args.len(), 2)?;
                self.check_expr_to(&args[0], &Type::Int, "start")?;
                self.check_expr_to(&args[1], &Type::Int, "end")?;
                Ok(vec_ty)
            }
            "join" => {
                expect_arity(e, name, args.len(), 1)?;
                self.check_expr_to(&args[0], &Type::Str, "separator")?;
                Ok(Type::Str)
            }
            "choice" => {
                expect_arity(e, name, args.len(), 0)?;
                Ok(opt(elem))
            }
            // ---- higher-order methods (the free map/filter/fold/sort_by
            // as chainable methods; they never change the receiver)
            "map" => {
                expect_arity(e, name, args.len(), 1)?;
                let sig = self.check_lambda_arg(&args[0], &[elem.clone()], None, name)?;
                let Type::Function(_, ret) = sig else {
                    unreachable!()
                };
                Ok(Type::Vec(ret))
            }
            "filter" => {
                expect_arity(e, name, args.len(), 1)?;
                self.check_lambda_arg(&args[0], &[elem.clone()], Some(&Type::Bool), name)?;
                Ok(vec_ty)
            }
            "fold" => {
                expect_arity(e, name, args.len(), 2)?;
                let init = self.check_expr(&args[0], None)?;
                self.check_lambda_arg(&args[1], &[init.clone(), elem.clone()], Some(&init), name)?;
                Ok(init)
            }
            "sort_by" => {
                expect_arity(e, name, args.len(), 1)?;
                let sig = self.check_lambda_arg(&args[0], &[elem.clone()], None, name)?;
                let Type::Function(_, key) = &sig else {
                    unreachable!()
                };
                if !matches!(
                    &**key,
                    Type::Int | Type::Float | Type::Str | Type::Bool | Type::Json
                ) {
                    return Err(terr(
                        format!(
                            "`sort_by` keys must be `int`, `float`, `str` or `bool`, found `{key}`"
                        ),
                        args[0].span,
                    ));
                }
                Ok(vec_ty)
            }
            // ---- methods that change the vec
            "push" => {
                expect_arity(e, name, args.len(), 1)?;
                self.require_mutable_place(target, "modify")?;
                self.check_expr_to(&args[0], elem, "push argument")?;
                Ok(Type::Void)
            }
            "pop" => {
                expect_arity(e, name, args.len(), 0)?;
                self.require_mutable_place(target, "modify")?;
                Ok(opt(elem))
            }
            "insert" => {
                expect_arity(e, name, args.len(), 2)?;
                self.require_mutable_place(target, "modify")?;
                self.check_expr_to(&args[0], &Type::Int, "index")?;
                self.check_expr_to(&args[1], elem, "inserted value")?;
                Ok(Type::Void)
            }
            "remove" => {
                expect_arity(e, name, args.len(), 1)?;
                self.require_mutable_place(target, "modify")?;
                self.check_expr_to(&args[0], &Type::Int, "index")?;
                Ok(elem.clone())
            }
            "reverse" | "clear" | "shuffle" => {
                expect_arity(e, name, args.len(), 0)?;
                self.require_mutable_place(target, "modify")?;
                Ok(Type::Void)
            }
            "sort" => {
                expect_arity(e, name, args.len(), 0)?;
                self.require_mutable_place(target, "modify")?;
                if !matches!(elem, Type::Int | Type::Float | Type::Str) {
                    return Err(terr(
                        format!("`sort` needs a vec of int, float or str, not `{vec_ty}`"),
                        e.span,
                    ));
                }
                Ok(Type::Void)
            }
            "extend" => {
                expect_arity(e, name, args.len(), 1)?;
                self.require_mutable_place(target, "modify")?;
                self.check_expr_to(&args[0], &vec_ty, "argument")?;
                Ok(Type::Void)
            }
            _ => Err(terr(
                format!("type `{vec_ty}` has no method `{name}`"),
                e.span,
            )),
        }
    }

    /// Methods on `str` (they never change the string).
    fn check_str_method(&mut self, e: &Expr, name: &str, args: &[Expr]) -> Result<Type> {
        let (arg_types, result): (Vec<Type>, Type) = match name {
            "len" => (vec![], Type::Int),
            "is_empty" => (vec![], Type::Bool),
            "is_digit" | "is_alphabet" | "is_alnum" | "is_whitespace" | "is_upper" | "is_lower" => {
                (vec![], Type::Bool)
            }
            "to_upper" | "to_lower" | "trim" | "trim_start" | "trim_end" => (vec![], Type::Str),
            "chars" => (vec![], Type::Vec(Box::new(Type::Str))),
            "to_int" => (vec![], Type::Option(Box::new(Type::Int))),
            "to_float" => (vec![], Type::Option(Box::new(Type::Float))),
            "contains" | "starts_with" | "ends_with" => (vec![Type::Str], Type::Bool),
            "find" => (vec![Type::Str], Type::Option(Box::new(Type::Int))),
            "split" => (vec![Type::Str], Type::Vec(Box::new(Type::Str))),
            "replace" => (vec![Type::Str, Type::Str], Type::Str),
            "slice" => (vec![Type::Int, Type::Int], Type::Str),
            "repeat" => (vec![Type::Int], Type::Str),
            "find_pat" => (vec![Type::Str], Type::Option(Box::new(Type::Int))),
            "match_pat" => (vec![Type::Str], Type::Option(Box::new(Type::Str))),
            "captures" => (vec![Type::Str], Type::Vec(Box::new(Type::Str))),
            "matches" => (vec![Type::Str], Type::Bool),
            _ => return Err(terr(format!("type `str` has no method `{name}`"), e.span)),
        };
        expect_arity(e, name, args.len(), arg_types.len())?;
        for (arg, ty) in args.iter().zip(&arg_types) {
            self.check_expr_to(arg, ty, "argument")?;
        }
        Ok(result)
    }

    /// Methods available on dynamic `json` values.
    fn check_json_method(
        &mut self,
        e: &Expr,
        target: &Expr,
        name: &str,
        args: &[Expr],
    ) -> Result<Type> {
        match name {
            "len" | "is_null" | "keys" | "values" | "as_int" | "as_float" | "as_str"
            | "as_bool" | "as_vec" => {
                expect_arity(e, name, args.len(), 0)?;
                Ok(match name {
                    "len" => Type::Int,
                    "is_null" => Type::Bool,
                    "keys" => Type::Vec(Box::new(Type::Str)),
                    "values" => Type::Vec(Box::new(Type::Json)),
                    "as_int" => Type::Option(Box::new(Type::Int)),
                    "as_float" => Type::Option(Box::new(Type::Float)),
                    "as_str" => Type::Option(Box::new(Type::Str)),
                    "as_bool" => Type::Option(Box::new(Type::Bool)),
                    _ => Type::Option(Box::new(Type::Vec(Box::new(Type::Json)))),
                })
            }
            "has" | "remove" => {
                expect_arity(e, name, args.len(), 1)?;
                self.check_expr_to(&args[0], &Type::Str, "key")?;
                if name == "remove" {
                    self.require_mutable_place(target, "modify")?;
                    Ok(Type::Option(Box::new(Type::Json)))
                } else {
                    Ok(Type::Bool)
                }
            }
            "get" => {
                expect_arity(e, name, args.len(), 1)?;
                let t = self.check_expr(&args[0], None)?;
                if t != Type::Str && t != Type::Int {
                    return Err(terr(
                        format!("`get` expects a `str` key or `int` index, found `{t}`"),
                        args[0].span,
                    ));
                }
                Ok(Type::Option(Box::new(Type::Json)))
            }
            "push" => {
                expect_arity(e, name, args.len(), 1)?;
                self.require_mutable_place(target, "modify")?;
                self.check_expr_to(&args[0], &Type::Json, "push argument")?;
                Ok(Type::Void)
            }
            _ => Err(terr(format!("type `json` has no method `{name}`"), e.span)),
        }
    }
}

// ---- free helpers -----------------------------------------------------------

/// The base name generic types are prefixed with in method declarations
/// (`vec::sum`, `option::or`), or `None` for plain-named types.
fn generic_base(t: &Type) -> Option<&'static str> {
    match t {
        Type::Vec(_) => Some("vec"),
        Type::Option(_) => Some("option"),
        Type::Result(..) => Some("result"),
        Type::Task(_) => Some("task"),
        Type::Tuple(_) => Some("tuple"),
        _ => None,
    }
}

fn expect_arity(e: &Expr, what: &str, got: usize, want: usize) -> Result<()> {
    if got != want {
        return Err(terr(
            format!("`{what}` expects {want} argument(s), got {got}"),
            e.span,
        ));
    }
    Ok(())
}

/// First `label:` of a call's arguments, if any.
fn first_label(args: &[Expr]) -> Option<&Ident> {
    args.iter().find_map(|a| match &a.kind {
        ExprKind::NamedArg { label, .. } => Some(label),
        _ => None,
    })
}

/// Split a call argument into its optional label and value expression.
fn peel_named(arg: &Expr) -> (Option<&Ident>, &Expr) {
    match &arg.kind {
        ExprKind::NamedArg { label, expr } => (Some(label), expr),
        _ => (None, arg),
    }
}

fn contains_void(t: &Type) -> bool {
    match t {
        Type::Void => true,
        Type::Vec(i) | Type::Option(i) => contains_void(i),
        // `void` is allowed as a result's success type — that is the shape
        // host signatures like `write_file(...): result<void, str>` have,
        // so scripts must be able to spell it in annotations.
        Type::Result(a, b) => (a.as_ref() != &Type::Void && contains_void(a)) || contains_void(b),
        _ => false,
    }
}

/// `A | B(x) | C` -> its alternatives, as separate patterns.
fn flatten_alternatives<'a>(pat: &'a Pat, out: &mut Vec<&'a Pat>) {
    match &pat.kind {
        PatKind::Or(alts) => {
            for alt in alts {
                flatten_alternatives(alt, out);
            }
        }
        _ => out.push(pat),
    }
}

fn contains_result(t: &Type) -> bool {
    match t {
        Type::Result(..) => true,
        Type::Vec(i) | Type::Option(i) => contains_result(i),
        _ => false,
    }
}

fn place_root(e: &Expr) -> Option<&str> {
    match &e.kind {
        ExprKind::Ident(n) => Some(n.as_str()),
        ExprKind::Field { target, .. } | ExprKind::Index { target, .. } => place_root(target),
        _ => None,
    }
}

fn compound_op(op: AssignOp) -> Option<BinaryOp> {
    match op {
        AssignOp::Assign => None,
        AssignOp::Add => Some(BinaryOp::Add),
        AssignOp::Sub => Some(BinaryOp::Sub),
        AssignOp::Mul => Some(BinaryOp::Mul),
        AssignOp::Div => Some(BinaryOp::Div),
    }
}

fn op_symbol(op: BinaryOp) -> &'static str {
    match op {
        BinaryOp::Add => "+",
        BinaryOp::Sub => "-",
        BinaryOp::Mul => "*",
        BinaryOp::Div => "/",
        BinaryOp::Rem => "%",
        BinaryOp::Eq => "==",
        BinaryOp::Ne => "!=",
        BinaryOp::Lt => "<",
        BinaryOp::Gt => ">",
        BinaryOp::Le => "<=",
        BinaryOp::Ge => ">=",
        BinaryOp::And => "&&",
        BinaryOp::Or => "||",
    }
}

/// Result type of a binary operator, or `None` if the operands are invalid.
fn binary_type(op: BinaryOp, l: &Type, r: &Type) -> Option<Type> {
    let both_numeric = l.is_numeric() && r.is_numeric();
    match op {
        BinaryOp::And | BinaryOp::Or => {
            (*l == Type::Bool && *r == Type::Bool).then_some(Type::Bool)
        }
        BinaryOp::Add if *l == Type::Str && *r == Type::Str => Some(Type::Str),
        BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div | BinaryOp::Rem => {
            if both_numeric {
                Some(if *l == Type::Int && *r == Type::Int {
                    Type::Int
                } else {
                    Type::Float
                })
            } else {
                None
            }
        }
        BinaryOp::Lt | BinaryOp::Gt | BinaryOp::Le | BinaryOp::Ge => {
            (both_numeric || (*l == Type::Str && *r == Type::Str)).then_some(Type::Bool)
        }
        BinaryOp::Eq | BinaryOp::Ne => {
            let comparable = *l != Type::Void
                && *r != Type::Void
                && (both_numeric || l == r || *l == Type::Json || *r == Type::Json);
            comparable.then_some(Type::Bool)
        }
    }
}

// ---- return-path analysis (conservative) ---------------------------------------

fn block_returns(b: &Block) -> bool {
    b.stmts.iter().any(stmt_returns)
}

fn stmt_returns(s: &Stmt) -> bool {
    match &s.kind {
        StmtKind::Return(_) => true,
        StmtKind::TailExpr(_) => true,
        StmtKind::Block(b) => block_returns(b),
        StmtKind::If(i) => if_returns(i),
        StmtKind::Match { arms, .. } => arms.iter().any(|a| match &a.body {
            ArmBody::Block(b) => block_returns(b),
            ArmBody::Expr(_) => false,
        }),
        _ => false,
    }
}

fn if_returns(i: &IfStmt) -> bool {
    block_returns(&i.then_block)
        && match i.else_branch.as_deref() {
            Some(ElseBranch::Block(b)) => block_returns(b),
            Some(ElseBranch::If(inner)) => if_returns(inner),
            None => false,
        }
}
