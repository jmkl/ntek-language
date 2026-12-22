//! The embedding API (spec §15): the one type host applications touch.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::ast::{ModuleInfo, Program, Stmt, StmtKind};
use crate::check::{self, TypeInfo};
use crate::error::{Error, ErrorKind, Result};
use std::sync::Arc;

use crate::host::{HostFunction, HostRegistry, IntoHostFn};
use crate::interp::{GlobalStore, Interpreter};
use crate::lexer::Lexer;
use crate::limits::Limits;
use crate::parser::Parser;
use crate::types::Type;
use crate::value::Value;

/// A parsed and type-checked program, ready to execute. The
/// program lives behind an `Arc` so spawned worker threads can own
/// a share of it (`Interpreter` borrows the inner data).
#[derive(Debug)]
pub struct Script {
    pub(crate) inner: Arc<ScriptInner>,
}

/// The compiled program and its type information.
#[derive(Debug)]
pub struct ScriptInner {
    pub(crate) program: Program,
    pub(crate) info: TypeInfo,
}

impl std::ops::Deref for Script {
    type Target = ScriptInner;

    fn deref(&self) -> &ScriptInner {
        &self.inner
    }
}

impl Script {
    pub(crate) fn new(program: Program, info: TypeInfo) -> Self {
        Self {
            inner: Arc::new(ScriptInner { program, info }),
        }
    }

    /// Whether this script defines a user function with this name — the
    /// same table [`Interpreter`] resolves calls against. The name is
    /// matched against canonical keys: bare for root-script functions,
    /// module-qualified (`myutils::do_task`) for imported ones. Host
    /// functions are *not* script-defined; they live in the
    /// [`Engine`]'s registry (see [`Engine::call_host_fn`]).
    pub fn defines_fn(&self, name: &str) -> bool {
        self.program.items.iter().any(|stmt| {
            matches!(&stmt.kind, StmtKind::Fn(f)
                if canonical_name(&self.program, stmt.span.file, &f.name.name) == name)
        })
    }
}

/// Canonical module-qualified key of a declaration in file `file`.
fn canonical_name(program: &Program, file: u16, name: &str) -> String {
    match program.modules.get(file as usize) {
        Some(m) if !m.prefix.is_empty() => format!("{}::{name}", m.prefix),
        _ => name.to_string(),
    }
}

/// Finds the source of `import a::b;` given the module path `"a::b"` and
/// the module path of the file the `import` sits in (`""` for the root
/// script), so nested imports resolve relative to the importing file.
type ModuleLoader =
    Arc<dyn Fn(&str, &str) -> std::result::Result<String, String> + Send + Sync>;

/// At most this many imported modules per script.
const MAX_MODULES: usize = 256;

/// The per-user global module directory: personal libraries placed here
/// (`import fancylib;`) resolve from any script, after the script's own
/// directory. `$NTEK_MODULE_DIR` overrides; otherwise `%APPDATA%\ntek` on
/// Windows and `$XDG_CONFIG_HOME/ntek` (or `~/.config/ntek`) elsewhere.
/// Engines snapshot this at construction (see
/// [`Engine::set_module_fallback_dirs`]); the LSP reads it fresh.
pub fn global_module_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("NTEK_MODULE_DIR") {
        if !dir.is_empty() {
            return Some(PathBuf::from(dir));
        }
    }
    #[cfg(windows)]
    {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            return Some(PathBuf::from(appdata).join("ntek"));
        }
    }
    #[cfg(not(windows))]
    {
        if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
            return Some(PathBuf::from(xdg).join("ntek"));
        }
        if let Some(home) = std::env::var_os("HOME") {
            return Some(PathBuf::from(home).join(".config").join("ntek"));
        }
    }
    None
}

/// The embedding engine. `Send + Sync`: one instance can be shared as
/// `Arc<Engine>` across threads (`compile`/`call_fn` take `&self`);
/// registration (`register_fn` & friends) needs `&mut`.
pub struct Engine {
    host: HostRegistry,
    print: Arc<dyn Fn(&str) + Send + Sync>,
    limits: Limits,
    loader: Option<ModuleLoader>,
    abort: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// Persistent `@global` store: name -> (value, declared type),
    /// shared by every execution on this engine.
    globals: GlobalStore,
    /// Extra `import` resolution directories for disk loading
    /// ([`Engine::compile_file`]), after the script's own directory.
    module_fallback_dirs: Vec<PathBuf>,
}

impl Default for Engine {
    fn default() -> Self {
        Self::new()
    }
}

impl Engine {
    pub fn new() -> Self {
        Self {
            host: HostRegistry::default(),
            print: Arc::new(|line: &str| println!("{line}")),
            limits: Limits::default(),
            loader: None,
            abort: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            globals: std::sync::Arc::new(std::sync::Mutex::new(HashMap::new())),
            module_fallback_dirs: global_module_dir().into_iter().collect(),
        }
    }

    /// Decide where `import a::b;` finds its source (for scripts compiled with
    /// [`Engine::compile`]). The closure receives the module path `"a::b"`
    /// and the module path of the file containing the `import` (`""` for
    /// the root script), and returns the module's source text or an error
    /// message. [`Engine::compile_file`] reads modules from disk instead.
    pub fn set_module_loader(
        &mut self,
        loader: impl Fn(&str, &str) -> std::result::Result<String, String> + Send + Sync + 'static,
    ) -> &mut Self {
        self.loader = Some(Arc::new(loader));
        self
    }

    /// Replace the fallback `import` directories used by disk loading
    /// ([`Engine::compile_file`]/[`Engine::compile_at`]), after the script's
    /// own directory. Defaults to the per-user global module directory
    /// ([`global_module_dir`]); pass an empty vec to disable the fallback,
    /// or custom dirs (e.g. in tests). Host loaders set via
    /// [`Engine::set_module_loader`] are unaffected.
    pub fn set_module_fallback_dirs(&mut self, dirs: Vec<PathBuf>) -> &mut Self {
        self.module_fallback_dirs = dirs;
        self
    }

    /// Resource limits applied to every `compile`, `run` and `call_fn`.
    /// See [`Limits`]; use `Limits::untrusted()` for scripts you do not control.
    pub fn set_limits(&mut self, limits: Limits) -> &mut Self {
        self.limits = limits;
        self
    }

    pub fn limits(&self) -> Limits {
        self.limits
    }

    /// Redirect `print(...)` output (defaults to stdout).
    pub fn on_print(&mut self, f: impl Fn(&str) + Send + Sync + 'static) -> &mut Self {
        self.print = Arc::new(f);
        self
    }

    /// Declare an opaque host-defined type usable in script type
    /// annotations (e.g. `let w: Window = open_window();`). The type
    /// is nominal: only values of the same registered type are
    /// accepted where it is expected. Values cross the boundary via
    /// [`Value::host`] (return) and `Value::downcast_host` (receive);
    /// pair with a `Typed` impl returning `Type::Host(name)` so
    /// [`Engine::register_fn`] signatures derive correctly. Panics
    /// on an invalid or duplicate name.
    ///
    /// ```ignore
    /// engine.register_host_type("Window");
    /// engine.register_fn("open_window", |w: i64, h: i64| -> Window { ... });
    /// ```
    pub fn register_host_type(&mut self, name: &str) -> &mut Self {
        self.host.register_type(name);
        self
    }

    /// Expose a Rust function or closure to scripts. Its script signature is
    /// derived from its Rust parameter and return types.
    ///
    /// ```ignore
    /// engine.register_fn("add", |a: i64, b: i64| a + b);
    /// ```
    pub fn register_fn<Args, F>(&mut self, name: &str, f: F) -> &mut Self
    where
        F: IntoHostFn<Args>,
    {
        self.host.insert(HostFunction {
            name: name.to_string(),
            params: <F as IntoHostFn<Args>>::param_types(),
            ret: <F as IntoHostFn<Args>>::ret_type(),
            doc: None,
            callback: f.into_callback(),
        });
        self
    }

    /// Declare a host function's *signature* without an implementation, so
    /// scripts that call it type-check (used by editor tooling). Calling it
    /// at runtime is an error.
    pub fn declare_host_fn(&mut self, name: &str, params: Vec<Type>, ret: Type) -> &mut Self {
        let label = name.to_string();
        self.host.insert(HostFunction {
            name: name.to_string(),
            params,
            ret,
            doc: None,
            callback: Arc::new(move |_args: &[Value]| -> Result<Value> {
                Err(Error::host(format!(
                    "host function `{label}` is declared but not implemented"
                )))
            }),
        });
        self
    }

    /// Register a host function from a raw callback over argument values.
    /// Unlike [`register_fn`](Engine::register_fn), the callback may fail:
    /// its error is raised at the call site. For signatures `register_fn`
    /// cannot express (flexible argument shapes, fallible validation).
    pub fn register_raw_fn(
        &mut self,
        name: &str,
        params: Vec<Type>,
        ret: Type,
        f: impl Fn(&[Value]) -> Result<Value> + Send + Sync + 'static,
    ) -> &mut Self {
        self.host.insert(HostFunction {
            name: name.to_string(),
            params,
            ret,
            doc: None,
            callback: Arc::new(f),
        });
        self
    }

    /// Attach documentation text to a registered host function;
    /// editor tooling shows it on hover. Panics when no function
    /// with that name is registered (a host programming error).
    pub fn set_host_doc(&mut self, name: &str, doc: &str) -> &mut Self {
        assert!(
            self.host.set_doc(name, doc),
            "no host function `{name}` to document"
        );
        self
    }

    pub fn has_fn(&self, name: &str) -> bool {
        self.host.get(name).is_some()
    }

    /// Every registered or declared host function, sorted by name.
    /// Hosts use this to emit editor declarations (e.g. an LSP
    /// `ntek-lsp.json` manifest) generated from the actual registrations,
    /// so editor signatures cannot drift from runtime ones.
    pub fn host_signatures(&self) -> Vec<HostFunction> {
        let mut out: Vec<HostFunction> = self.host.iter().cloned().collect();
        out.sort_by(|a, b| a.name.cmp(&b.name));
        out
    }

    /// Call a registered host function directly (handy for host-side tests).
    pub fn call_host_fn(&self, name: &str, args: &[Value]) -> Result<Value> {
        match self.host.get(name) {
            Some(f) => f.call(args),
            None => Err(Error::host(format!("no host function named `{name}`"))),
        }
    }

    /// Lex, parse and type-check. Nothing executes here (spec §1).
    pub fn compile(&self, source: &str) -> Result<Script> {
        self.compile_with(source, "<script>", self.loader.as_deref())
    }

    /// Compile a script file. `import a::b;` loads `a/b.ntek` relative to
    /// the directory of the file containing the `import` (the root script's
    /// directory, or — inside a module — that module's own directory),
    /// falling back to [`global_module_dir`] (the per-user library
    /// directory) when no such file sits next to it, so `import fancylib;`
    /// works from any script.
    pub fn compile_file(&self, path: &Path) -> Result<Script> {
        let source = std::fs::read_to_string(path)
            .map_err(|e| Error::host(format!("cannot read `{}`: {e}", path.display())))?;
        self.compile_at(&source, path)
    }

    /// Like [`Engine::compile_file`] for source text you already read from `path`.
    pub fn compile_at(&self, source: &str, path: &Path) -> Result<Script> {
        self.compile_with(
            source,
            &path.display().to_string(),
            Some(&self.file_loader(path)),
        )
    }

    /// Compile and run a script file (see [`Engine::compile_file`]).
    pub fn run_file(&self, path: &Path) -> Result<Value> {
        let script = self.compile_file(path)?;
        self.execute(&script)
    }

    fn compile_with(
        &self,
        source: &str,
        name: &str,
        loader: Option<&(dyn Fn(&str, &str) -> std::result::Result<String, String> + Send + Sync)>,
    ) -> Result<Script> {
        // files[0] is the script itself; imported modules are appended.
        let mut files: Vec<(String, String)> = vec![(name.to_string(), source.to_string())];
        match self.build(&mut files, loader) {
            Ok(script) => Ok(script),
            Err(e) => Err(Self::attribute(e, &files)),
        }
    }

    /// Type-check without executing, collecting one error per broken
    /// top-level declaration (empty vec = clean). Lex/parse/import
    /// failures still produce a single error. [`Engine::compile`]
    /// keeps first-error semantics.
    pub fn check_all(&self, source: &str) -> Vec<Error> {
        self.check_with(source, "<script>", self.loader.as_deref())
    }

    /// Like [`Engine::check_all`] for source text read from `path`
    /// (`import` resolves like [`Engine::compile_at`]).
    pub fn check_at(&self, source: &str, path: &Path) -> Vec<Error> {
        self.check_with(
            source,
            &path.display().to_string(),
            Some(&self.file_loader(path)),
        )
    }

    fn check_with(
        &self,
        source: &str,
        name: &str,
        loader: Option<&(dyn Fn(&str, &str) -> std::result::Result<String, String> + Send + Sync)>,
    ) -> Vec<Error> {
        let mut files: Vec<(String, String)> = vec![(name.to_string(), source.to_string())];
        match self.prepare(&mut files, loader) {
            Ok((_, _, errors)) => errors.into_iter().map(|e| Self::attribute(e, &files)).collect(),
            Err(e) => vec![Self::attribute(e, &files)],
        }
    }

    /// Errors inside an imported module remember which one.
    fn attribute(mut e: Error, files: &[(String, String)]) -> Error {
        if let Some(span) = e.span {
            if span.file != 0 {
                if let Some((module, text)) = files.get(span.file as usize) {
                    e.module = Some((module.clone(), text.clone()));
                }
            }
        }
        e
    }

    fn file_loader(
        &self,
        path: &Path,
    ) -> impl Fn(&str, &str) -> std::result::Result<String, String> + Send + Sync {
        let root_base = path.parent().map(Path::to_path_buf).unwrap_or_default();
        let mut dirs = vec![root_base];
        for fallback in &self.module_fallback_dirs {
            if !dirs.contains(fallback) {
                dirs.push(fallback.clone());
            }
        }
        move |module: &str, importer: &str| -> std::result::Result<String, String> {
            // Search the importing file's directory first, so `import
            // script;` inside `apps/photoshop.ntek` finds `apps/script.ntek`
            // next to it, not next to the root script. The importer's own
            // location is re-derived with the same first-match rule that
            // loaded it.
            let mut search: Vec<std::path::PathBuf> = Vec::new();
            if !importer.is_empty() {
                for dir in &dirs {
                    let mut p = dir.clone();
                    for part in importer.split("::") {
                        p.push(part);
                    }
                    p.set_extension("ntek");
                    if p.is_file() {
                        if let Some(parent) = p.parent() {
                            search.push(parent.to_path_buf());
                        }
                        break;
                    }
                }
            }
            for dir in &dirs {
                if !search.contains(dir) {
                    search.push(dir.clone());
                }
            }
            let mut last = String::new();
            for dir in &search {
                let mut file = dir.clone();
                for part in module.split("::") {
                    file.push(part);
                }
                file.set_extension("ntek");
                match std::fs::read_to_string(&file) {
                    Ok(source) => return Ok(source),
                    Err(e) => last = format!("{}: {e}", file.display()),
                }
            }
            Err(last)
        }
    }

    fn build(
        &self,
        files: &mut Vec<(String, String)>,
        loader: Option<&(dyn Fn(&str, &str) -> std::result::Result<String, String> + Send + Sync)>,
    ) -> Result<Script> {
        let (program, info, errors) = self.prepare(files, loader)?;
        match errors.into_iter().next() {
            Some(e) => Err(e),
            None => Ok(Script::new(program, info)),
        }
    }

    /// Lex/parse, expand imports, and type-check collecting errors.
    /// Only lex/parse/import failures are `Err` (single); type errors
    /// come back in the vec from `check::check_all`.
    fn prepare(
        &self,
        files: &mut Vec<(String, String)>,
        loader: Option<&(dyn Fn(&str, &str) -> std::result::Result<String, String> + Send + Sync)>,
    ) -> Result<(Program, TypeInfo, Vec<Error>)> {
        let source = files[0].1.clone();
        self.check_source_len(&source)?;
        let tokens = Lexer::new(&source).tokenize()?;
        let program = Parser::with_max_nesting(tokens, self.limits.max_nesting).parse_program()?;

        // module name -> (file id, its top-level declaration names)
        let mut loaded: HashMap<String, (u16, Vec<String>)> = HashMap::new();
        let mut stack: Vec<String> = Vec::new();
        let mut modules: Vec<ModuleInfo> = vec![ModuleInfo::default()];
        let items = self.expand_imports(
            program,
            0,
            files,
            &mut loaded,
            &mut stack,
            "",
            loader,
            &mut modules,
        )?;
        let program = Program { items, modules };

        let (info, errors) = check::check_all(&program, &self.host);
        Ok((program, info, errors))
    }

    fn check_source_len(&self, source: &str) -> Result<()> {
        if source.len() > self.limits.max_source_len {
            return Err(Error::new(
                ErrorKind::Parse,
                format!(
                    "script is {} bytes, more than the limit of {} bytes",
                    source.len(),
                    self.limits.max_source_len
                ),
                None,
            ));
        }
        Ok(())
    }

    /// Replace every `import` by the items of the module it names,
    /// recording per-file module bindings as it goes: entry
    /// `modules[file_id]` gains an alias per plain import and a
    /// selective entry per `import a::{x};`. Imported items come
    /// first (each module once, its own imports before it), then the
    /// importing file's items. Modules may only contain declarations.
    #[allow(clippy::too_many_arguments)]
    fn expand_imports(
        &self,
        program: Program,
        file_id: u16,
        files: &mut Vec<(String, String)>,
        loaded: &mut HashMap<String, (u16, Vec<String>)>,
        stack: &mut Vec<String>,
        importer: &str,
        loader: Option<&(dyn Fn(&str, &str) -> std::result::Result<String, String> + Send + Sync)>,
        modules: &mut Vec<ModuleInfo>,
    ) -> Result<Vec<Stmt>> {
        let mut imported: Vec<Stmt> = Vec::new();
        let mut own: Vec<Stmt> = Vec::new();
        // Names this file declares itself, for selective-import
        // collision errors at the import site.
        let own_names: std::collections::HashSet<String> =
            decl_names(&program.items).into_iter().collect();

        for stmt in program.items {
            let span = stmt.span;
            match stmt.kind {
                StmtKind::Import(path) => {
                    let name = path
                        .iter()
                        .map(|p| p.name.as_str())
                        .collect::<Vec<_>>()
                        .join("::");
                    let alias = path.last().map(|p| p.name.clone()).unwrap_or_default();
                    if alias == "thread" {
                        return Err(Error::parse(
                            "`thread` is a built-in module name and cannot be imported",
                            span,
                        ));
                    }
                    {
                        let info = &mut modules[file_id as usize];
                        if info.bindings.contains_key(&alias) {
                            return Err(Error::parse(
                                format!("module binding `{alias}` is already imported in this file"),
                                span,
                            ));
                        }
                        info.bindings.insert(alias, name.clone());
                    }
                    let items = self.load_module(
                        &name, importer, span, files, loaded, stack, loader, modules,
                    )?;
                    imported.extend(items);
                }
                StmtKind::ImportSelective { path, names } => {
                    let name = path
                        .iter()
                        .map(|p| p.name.as_str())
                        .collect::<Vec<_>>()
                        .join("::");
                    let (items, target_names) = self.load_module_names(
                        &name, importer, span, files, loaded, stack, loader, modules,
                    )?;
                    for item in &names {
                        if !target_names.contains(&item.name) {
                            return Err(Error::parse(
                                format!("module `{name}` has no item `{}`", item.name),
                                item.span,
                            ));
                        }
                        if own_names.contains(&item.name) {
                            return Err(Error::parse(
                                format!(
                                    "`{}` is already declared in this file and cannot be selectively imported",
                                    item.name
                                ),
                                item.span,
                            ));
                        }
                        let info = &mut modules[file_id as usize];
                        if info.selective.contains_key(&item.name)
                            || info.bindings.contains_key(&item.name)
                        {
                            return Err(Error::parse(
                                format!("`{}` is already imported in this file", item.name),
                                item.span,
                            ));
                        }
                        info.selective
                            .insert(item.name.clone(), format!("{}::{}", name, item.name));
                    }
                    imported.extend(items);
                }
                other => {
                    if file_id != 0
                        && !matches!(
                            other,
                            StmtKind::Fn(_)
                                | StmtKind::Object(_)
                                | StmtKind::Enum(_)
                                | StmtKind::Var(_)
                                | StmtKind::Js(_)
                        )
                    {
                        return Err(Error::parse(
                            "a module can only contain `import`, `fn`, `json`, `enum`, `let` and `const` items",
                            span,
                        ));
                    }
                    own.push(Stmt { kind: other, span });
                }
            }
        }
        imported.extend(own);
        Ok(imported)
    }

    /// Load one module (once), expand its own imports, and return
    /// its items. Already-loaded modules contribute nothing.
    #[allow(clippy::too_many_arguments)]
    fn load_module(
        &self,
        name: &str,
        importer: &str,
        span: crate::span::Span,
        files: &mut Vec<(String, String)>,
        loaded: &mut HashMap<String, (u16, Vec<String>)>,
        stack: &mut Vec<String>,
        loader: Option<&(dyn Fn(&str, &str) -> std::result::Result<String, String> + Send + Sync)>,
        modules: &mut Vec<ModuleInfo>,
    ) -> Result<Vec<Stmt>> {
        Ok(self
            .load_module_names(name, importer, span, files, loaded, stack, loader, modules)?
            .0)
    }

    /// Like [`Engine::load_module`], also returning the module's
    /// top-level declaration names (for selective-import checks).
    #[allow(clippy::too_many_arguments)]
    fn load_module_names(
        &self,
        name: &str,
        importer: &str,
        span: crate::span::Span,
        files: &mut Vec<(String, String)>,
        loaded: &mut HashMap<String, (u16, Vec<String>)>,
        stack: &mut Vec<String>,
        loader: Option<&(dyn Fn(&str, &str) -> std::result::Result<String, String> + Send + Sync)>,
        modules: &mut Vec<ModuleInfo>,
    ) -> Result<(Vec<Stmt>, Vec<String>)> {
        if stack.contains(&name.to_string()) {
            return Err(Error::parse(
                format!("import cycle: {} -> {name}", stack.join(" -> ")),
                span,
            ));
        }
        if let Some((_, names)) = loaded.get(name) {
            // Already expanded: contribute no items, but still answer
            // which names it declares (selective imports may come later).
            return Ok((Vec::new(), names.clone()));
        }
        let Some(load) = loader else {
            return Err(Error::parse(
                format!(
                    "cannot import `{name}`: no module loader is set (use Engine::compile_file or Engine::set_module_loader)"
                ),
                span,
            ));
        };
        let source = load(name, importer).map_err(|msg| {
            Error::parse(format!("cannot import `{name}`: {msg}"), span)
        })?;
        self.check_source_len(&source).map_err(|mut e| {
            e.message = format!("module `{name}`: {}", e.message);
            e.span = Some(span);
            e
        })?;
        if files.len() >= MAX_MODULES {
            return Err(Error::parse(
                format!("more than {MAX_MODULES} modules imported"),
                span,
            ));
        }

        let id = files.len() as u16;
        files.push((name.to_string(), source.clone()));
        modules.push(ModuleInfo {
            prefix: name.to_string(),
            ..ModuleInfo::default()
        });
        let mut tokens = Lexer::new(&source).tokenize().map_err(|e| in_file(e, id))?;
        for token in &mut tokens {
            token.span = token.span.in_file(id);
        }
        let module = Parser::with_max_nesting(tokens, self.limits.max_nesting)
            .parse_program()
            .map_err(|e| in_file(e, id))?;
        let names: Vec<String> = decl_names(&module.items);
        loaded.insert(name.to_string(), (id, names.clone()));

        stack.push(name.to_string());
        let items = self.expand_imports(module, id, files, loaded, stack, name, loader, modules)?;
        stack.pop();
        Ok((items, names))
    }

    /// A cooperative cancellation token for this engine: dropping
    /// [`AbortHandle::abort`] makes running evaluations fail at their
    /// next interpreter tick with a "cancelled by host" runtime error.
    /// The flag is per-engine (shared by concurrent runs on a shared
    /// `Arc<Engine>`) and sticky until [`AbortHandle::reset`]. Checks
    /// happen at the same tick points as the step/time limits, so a
    /// host function blocked in its own work (e.g. `exec`) is not
    /// interrupted mid-call. The core `sleep_ms` builtin sleeps in
    /// short slices and *is* interrupted promptly.
    pub fn abort_handle(&self) -> AbortHandle {
        AbortHandle(self.abort.clone())
    }

    /// A handle to this engine's persistent `@global` store (the
    /// Lua-style global table): `run` and `call_fn` seed `@global`
    /// declarations from it and write mutations back, so values
    /// survive across executions for the engine's lifetime. One store
    /// per engine — a shared `Arc<Engine>` shares one table.
    pub fn globals_handle(&self) -> GlobalsHandle {
        GlobalsHandle(self.globals.clone())
    }

    /// Execute an already-compiled script.
    pub fn execute(&self, script: &Script) -> Result<Value> {
        Interpreter::new(&self.host, self.print.clone(), script.inner.clone(), self.limits)
            .with_abort(self.abort.clone())
            .with_globals(self.globals.clone())
            .run()
    }

    /// Compile and execute in one step.
    pub fn run(&self, source: &str) -> Result<Value> {
        let script = self.compile(source)?;
        self.execute(&script)
    }

    /// Call a script-defined function from Rust. Top-level `let`/`const`
    /// declarations are initialised first; other top-level statements are not run.
    /// `@global` declarations are seeded from the engine's persistent
    /// store instead of their initializers (see
    /// [`Engine::globals_handle`]).
    pub fn call_fn(&self, script: &Script, name: &str, args: Vec<Value>) -> Result<Value> {
        Interpreter::new(&self.host, self.print.clone(), script.inner.clone(), self.limits)
            .with_abort(self.abort.clone())
            .with_globals(self.globals.clone())
            .call_fn(name, args)
    }
}

/// Cooperative cancellation token for an [`Engine`] (see
/// [`Engine::abort_handle`]). Cheap to clone and share across threads.
#[derive(Debug, Clone)]
pub struct AbortHandle(std::sync::Arc<std::sync::atomic::AtomicBool>);

impl AbortHandle {
    /// Ask running evaluations to stop at their next tick.
    pub fn abort(&self) {
        self.0.store(true, std::sync::atomic::Ordering::Relaxed);
    }

    /// Clear the abort flag so the engine can run evaluations again.
    pub fn reset(&self) {
        self.0.store(false, std::sync::atomic::Ordering::Relaxed);
    }

    /// Whether abort has been requested (and not yet reset).
    pub fn is_aborted(&self) -> bool {
        self.0.load(std::sync::atomic::Ordering::Relaxed)
    }
}

/// Handle to an engine's persistent `@global` store. Cheap to clone
/// and share across threads. Clearing a name makes the next execution
/// re-evaluate its initializer — the way to apply a changed
/// initializer or a changed declared type on reload.
#[derive(Debug, Clone)]
pub struct GlobalsHandle(GlobalStore);

impl GlobalsHandle {
    /// Drop every stored `@global` value.
    pub fn clear(&self) {
        self.0.lock().expect("globals lock poisoned").clear();
    }

    /// Drop one stored `@global` value; returns whether one was present.
    pub fn remove(&self, name: &str) -> bool {
        self.0
            .lock()
            .expect("globals lock poisoned")
            .remove(name)
            .is_some()
    }
}


/// Bare top-level declaration names of a parsed file (`fn`, `json`,
/// `enum`, `let`/`const`/`@global` patterns, `@js`).
fn decl_names(items: &[Stmt]) -> Vec<String> {
    let mut out = Vec::new();
    for stmt in items {
        match &stmt.kind {
            StmtKind::Fn(f) => out.push(f.name.name.clone()),
            StmtKind::Object(o) => out.push(o.name.name.clone()),
            StmtKind::Enum(e) => out.push(e.name.name.clone()),
            StmtKind::Js(j) => out.push(j.name.name.clone()),
            StmtKind::Var(v) => {
                for n in v.names() {
                    out.push(n.name.clone());
                }
            }
            _ => {}
        }
    }
    out
}

fn in_file(mut error: Error, file: u16) -> Error {
    if let Some(span) = error.span.as_mut() {
        span.file = file;
    }
    error
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::convert::FromValue as _;

    #[test]
    fn raw_fn_can_raise_host_errors() {
        let mut engine = Engine::new();
        engine.register_raw_fn("fail", vec![], Type::Str, |_args| Err(Error::host("nope")));
        engine.register_raw_fn("greet", vec![Type::Str], Type::Str, |args| {
            let name = String::from_value(args[0].clone())?;
            Ok(Value::Str(format!("hi {name}").into()))
        });
        let script = engine
            .compile("fn get(): str { return greet(\"ann\"); } fn bad(): str { return fail(); }")
            .unwrap();
        assert_eq!(
            engine.call_fn(&script, "get", vec![]).unwrap(),
            Value::Str("hi ann".into())
        );
        let e = engine.call_fn(&script, "bad", vec![]).unwrap_err();
        assert!(e.message.contains("nope"), "{e}");
    }

    #[test]
    fn host_signatures_list_registrations_sorted() {
        let mut engine = Engine::new();
        engine.register_fn("add", |a: i64, b: i64| a + b);
        engine.declare_host_fn("send", vec![Type::Str], Type::Bool);
        engine.register_raw_fn("aaa_raw", vec![], Type::Str, |_| Ok(Value::Str("x".into())));
        let sigs = engine.host_signatures();
        let names: Vec<&str> = sigs.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["aaa_raw", "add", "send"]);
        let add = &sigs[1];
        assert_eq!(add.params, vec![Type::Int, Type::Int]);
        assert_eq!(add.ret, Type::Int);
    }

    #[test]
    fn engine_and_script_are_send_and_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<Engine>();
        assert_send_sync::<Script>();
    }

    #[test]
    fn one_engine_shared_across_threads() {
        let mut engine = Engine::new();
        engine.register_fn("add", |a: i64, b: i64| a + b);
        let engine = std::sync::Arc::new(engine);
        let script = engine.compile("fn get(a: int): int { return add(a, 1); }").unwrap();
        std::thread::scope(|scope| {
            for n in 0..8 {
                let engine = std::sync::Arc::clone(&engine);
                let script = &script;
                scope.spawn(move || {
                    let v = engine.call_fn(script, "get", vec![Value::Int(n)]).unwrap();
                    assert_eq!(v, Value::Int(n + 1));
                });
            }
        });
    }
}
