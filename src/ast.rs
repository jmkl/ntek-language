//! Abstract syntax tree. Mirrors the EBNF in spec §16.

use crate::span::Span;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Program {
    pub items: Vec<Stmt>,
    /// Per-file module bindings, indexed by `Span::file`: entry 0 is
    /// the root script (`prefix == ""`), imported modules follow in
    /// load order. The checker and interpreter resolve qualified
    /// paths (`mod::item`) through the bindings of the referencing
    /// file.
    pub modules: Vec<ModuleInfo>,
}

/// How one source file sees module namespaces: `prefix` is this
/// file's own canonical module name (`""` for the root script,
/// `"util::strings"` for a nested module), `bindings` maps the
/// alias usable in this file (`strings`) to the target module's
/// prefix, and `selective` maps a bare imported name to its
/// canonical qualified key (`myutils::do_task`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ModuleInfo {
    pub prefix: String,
    pub bindings: std::collections::HashMap<String, String>,
    pub selective: std::collections::HashMap<String, String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Ident {
    pub name: String,
    pub span: Span,
}

// ---- statements & declarations -------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct Stmt {
    pub kind: StmtKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum StmtKind {
    /// `let x: T = e;` / `const X: T = e;`
    Var(VarDecl),
    /// `json Name = { field: T, ... };`
    Object(ObjectDecl),
    /// `fn name(params): T { ... }`
    Fn(FnDecl),
    Expr(Expr),
    /// The last expression of a block, written without `;`: in value
    /// position (a function body, or a branch of an `if`/`match` used
    /// as a value) it is the block's value.
    TailExpr(Expr),
    Return(Option<Expr>),
    /// `break;` — exit the innermost loop.
    Break,
    /// `continue;` — skip to the next loop iteration.
    Continue,
    If(IfStmt),
    While {
        cond: Expr,
        body: Block,
    },
    For {
        var: Ident,
        range: RangeExpr,
        body: Block,
    },
    /// `for x in items { }`, `for i, x in vec { }`, `for key, value in json { }`
    ForEach {
        vars: Vec<Ident>,
        iter: Expr,
        body: Block,
    },
    /// `enum Name { A, B }`
    Enum(EnumDecl),
    /// `match value { pattern => { .. } pattern => expr, }` used as a statement
    Match {
        scrutinee: Expr,
        arms: Vec<MatchArm>,
    },
    /// `import a::b;` (top level only)
    Import(Vec<Ident>),
    /// `import a::{x, y};` — selective import of named items from
    /// module `a` into this file's unqualified scope (top level only)
    ImportSelective {
        path: Vec<Ident>,
        names: Vec<Ident>,
    },
    /// `@js name(params) { raw JS }@` (top level only)
    Js(JsDecl),
    Block(Block),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Block {
    pub stmts: Vec<Stmt>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct VarDecl {
    /// `true` for `let`, `false` for `const`.
    pub mutable: bool,
    /// `@global NAME = ...;`: persistent engine-wide mutable (Lua-style
    /// global table entry), top-level only, always mutable.
    pub global: bool,
    /// Binding pattern: `Name` for `let x = ...;`, `Tuple` for
    /// destructuring `let (a, (b, c)) = pair;` (`_` binds nothing).
    pub pattern: BindPat,
    /// `None` when the type is inferred from the initializer.
    pub ty: Option<TypeExpr>,
    pub init: Expr,
}

impl VarDecl {
    /// Every bound name in source order, nested patterns flattened.
    pub fn names(&self) -> Vec<&Ident> {
        let mut out = Vec::new();
        self.pattern.collect_idents(&mut out);
        out
    }

    /// `true` for `let (a, b) = ...;` destructuring.
    pub fn is_destructuring(&self) -> bool {
        matches!(self.pattern, BindPat::Tuple(_))
    }
}

/// A `let`/`const` binding pattern.
#[derive(Debug, Clone, PartialEq)]
pub enum BindPat {
    /// A name (`_` binds nothing).
    Name(Ident),
    /// A nested tuple pattern: `let (a, (b, c)) = pair;`.
    Tuple(Vec<BindPat>),
}

impl BindPat {
    /// Collect every name in this pattern, in source order.
    pub fn collect_idents<'a>(&'a self, out: &mut Vec<&'a Ident>) {
        match self {
            BindPat::Name(id) => out.push(id),
            BindPat::Tuple(pats) => {
                for p in pats {
                    p.collect_idents(out);
                }
            }
        }
    }
}

/// `@js name(p: T, ...) { body }@`: a raw JavaScript function snippet.
/// `body` is verbatim source text (never tokenized by ntek); calling
/// the declaration from ntek binds typed arguments and yields a `js`
/// value that `serialize` renders as definition + call.
#[derive(Debug, Clone, PartialEq)]
pub struct JsDecl {
    pub name: Ident,
    pub params: Vec<Param>,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EnumDecl {
    pub name: Ident,
    pub variants: Vec<EnumVariant>,
}

/// One variant of an `enum` declaration: a name plus optional fields,
/// either tuple-style (`Circle(f64)`) or named-style
/// (`Rect { w: f64, h: f64 }`). No fields is a unit variant.
#[derive(Debug, Clone, PartialEq)]
pub struct EnumVariant {
    pub name: Ident,
    pub fields: Vec<VariantField>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct VariantField {
    /// `None` for a tuple-style field, `Some` for a named-style one.
    pub name: Option<Ident>,
    pub ty: TypeExpr,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MatchArm {
    pub pattern: Pat,
    pub body: ArmBody,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ArmBody {
    Block(Block),
    Expr(Expr),
}

/// A pattern in a `match` arm.
#[derive(Debug, Clone, PartialEq)]
pub struct Pat {
    pub kind: PatKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PatKind {
    /// `_`
    Wildcard,
    /// A name: a bare enum variant if the matched value is an enum with that
    /// variant, otherwise a variable that binds the value.
    Ident(String),
    /// `Color::Red`, `mod::Color::Red` (segments in source order; the
    /// last segment is the variant), optionally with payload patterns:
    /// tuple-style `Circle(a, b)` or named-style `Rect { w }`,
    /// `Rect { w: x }` (rename), `Rect { .. }` (ignore the rest).
    /// A data variant matched without a payload pattern ignores its
    /// fields.
    Variant {
        segments: Vec<String>,
        /// Tuple-style payload patterns, in source order.
        args: Vec<Pat>,
        /// Named-style bindings: (field name, rename or `None` for
        /// shorthand binding of the field's own name).
        named: Vec<(String, Option<String>)>,
        /// `..` in a named-style payload (remaining fields ignored).
        rest: bool,
    },
    Int(i64),
    Str(String),
    Bool(bool),
    None,
    Some(Box<Pat>),
    Ok(Box<Pat>),
    Err(Box<Pat>),
    /// `(a, b)` — matches a tuple (or, for dynamic `json`, an array)
    /// element-wise.
    Tuple(Vec<Pat>),
    /// `A | B | C` (alternatives cannot bind variables)
    Or(Vec<Pat>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct ObjectDecl {
    pub name: Ident,
    pub fields: Vec<FieldDecl>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FieldDecl {
    pub name: Ident,
    pub ty: TypeExpr,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FnDecl {
    pub name: Ident,
    pub params: Vec<Param>,
    /// `None` means the function returns `void`.
    pub ret: Option<TypeExpr>,
    pub body: Block,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Param {
    pub name: Ident,
    pub ty: TypeExpr,
    /// Evaluated at call time, not declaration time (spec §10.3 rule 5).
    pub default: Option<Expr>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct IfStmt {
    pub cond: IfCond,
    pub then_block: Block,
    pub else_branch: Option<Box<ElseBranch>>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum IfCond {
    Expr(Expr),
    /// `if let pattern = value { ... }` (same pattern language as
    /// `match` arms)
    Let {
        pattern: Pat,
        value: Expr,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum ElseBranch {
    Block(Block),
    If(IfStmt),
}

#[derive(Debug, Clone, PartialEq)]
pub struct RangeExpr {
    pub start: Expr,
    pub end: Expr,
    /// `..=` is inclusive, `..` is exclusive.
    pub inclusive: bool,
}

// ---- types ---------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct TypeExpr {
    pub kind: TypeExprKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TypeExprKind {
    /// Primitives (`int`, `str`, `json`, ...) and user object names. The
    /// checker resolves which one it is.
    Named(String),
    Vec(Box<TypeExpr>),
    Option(Box<TypeExpr>),
    Result(Box<TypeExpr>, Box<TypeExpr>),
    /// `task<T>` — handle to a spawned thread's eventual `T`.
    Task(Box<TypeExpr>),
    /// `tuple<int, str>` — one or more element types.
    Tuple(Vec<TypeExpr>),
    /// `fn(param, ...) -> ret` function type.
    Function {
        params: Vec<TypeExpr>,
        ret: Box<TypeExpr>,
    },
}

/// One parameter of a lambda: `name` with an optional type annotation
/// (filled from the expected function type when omitted).
#[derive(Debug, Clone, PartialEq)]
pub struct LambdaParam {
    pub name: Ident,
    pub ty: Option<TypeExpr>,
}

/// Lambda body: a single expression, or a statement block.
#[derive(Debug, Clone, PartialEq)]
pub enum LambdaBody {
    Expr(Box<Expr>),
    Block(Block),
}

// ---- expressions ---------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ExprKind {
    Int(i64),
    Float(f64),
    Str(String),
    Bool(bool),
    Ident(String),
    Array(Vec<Expr>),
    /// `(a, b, c)` — a tuple literal, two or more comma-separated
    /// expressions. `(a)` alone stays a parenthesized expression.
    Tuple(Vec<Expr>),
    Object(Vec<ObjectField>),
    Unary {
        op: UnaryOp,
        expr: Box<Expr>,
    },
    Binary {
        op: BinaryOp,
        lhs: Box<Expr>,
        rhs: Box<Expr>,
    },
    Assign {
        op: AssignOp,
        target: Box<Expr>,
        value: Box<Expr>,
    },
    Ternary {
        cond: Box<Expr>,
        then: Box<Expr>,
        otherwise: Box<Expr>,
    },
    /// Also covers method calls such as `numbers.push(1)`, which parse as
    /// `Call { callee: Field { .. }, .. }`.
    Call {
        callee: Box<Expr>,
        args: Vec<Expr>,
    },
    Index {
        target: Box<Expr>,
        index: Box<Expr>,
    },
    /// `Shape::Rect { w: 2, h: 3 }` — named-style variant construction.
    /// Tuple-style variants are ordinary calls (`Shape::Circle(1.5)`),
    /// which parse as `Call { callee: Path { .. }, .. }`.
    StructCtor {
        path: Vec<Ident>,
        fields: Vec<ObjectField>,
    },
    /// `v[a..b]`, `v[a..]`, `v[..b]`, `v[..]`: a contiguous slice of a
    /// vec (or a dynamic `json` array). Bounds are half-open and
    /// optional; checked at check time (vec/json) and at runtime.
    Slice {
        target: Box<Expr>,
        start: Option<Box<Expr>>,
        end: Option<Box<Expr>>,
    },
    Field {
        target: Box<Expr>,
        name: Ident,
    },
    /// Text with embedded expressions: backtick template strings written
    /// directly, plus `format("..{x}..")`/`print("..{x}..")` literals
    /// desugared into it by the parser.
    Template(Vec<TemplatePiece>),
    /// `Color::Red`, `mod::item`, `mod::Color::Red`, or a prelude
    /// path such as `thread::spawn` (segments in source order)
    Path {
        segments: Vec<Ident>,
    },
    /// `match` used as an expression (all arms are expressions)
    Match {
        scrutinee: Box<Expr>,
        arms: Vec<MatchArm>,
    },
    /// `if cond { .. } else { .. }` used as an expression: each branch
    /// block's tail is its value, so an `else` is required.
    If(Box<IfStmt>),
    /// `decode<T>(json)` (`from_text == false`) or `deserialize<T>(text)`.
    Decode {
        from_text: bool,
        ty: TypeExpr,
        arg: Box<Expr>,
    },
    /// Postfix `expr?`: unwraps a `result`/`option`, or returns early
    /// from the enclosing function with the error/none (Rust-style `?`).
    Question(Box<Expr>),
    /// `|params| body` — an anonymous function capturing its environment.
    Lambda {
        params: Vec<LambdaParam>,
        body: LambdaBody,
    },
    /// A labeled call argument: `name: expr` in an argument list.
    /// Only meaningful directly inside `Call`; the checker binds it
    /// to the named parameter (script-defined functions only).
    NamedArg {
        label: Ident,
        expr: Box<Expr>,
    },
    /// `ok(expr)` / `err(expr)` / `some(expr)` constructors, and bare
    /// `none` (no argument).
    Construct {
        kind: CtorKind,
        arg: Option<Box<Expr>>,
    },
    /// `try expr` — evaluate, converting a raised error into `err(message)`.
    Try(Box<Expr>),
    /// `defer name(args)` — capture a call as data (`Value::Deferred`)
    /// without executing it: the callee is a plain or qualified
    /// (`mod::name(args)`) function name (script-defined, builtin, or
    /// host), arguments are positional and evaluated when the `defer`
    /// expression itself is evaluated. The expression's type is
    /// `json`; the host decides when (or whether) to run the captured
    /// call. The captured name is the checker's resolved canonical
    /// (module-qualified) key for script functions.
    Defer {
        name: Ident,
        args: Vec<Expr>,
    },
}

/// Which result/option constructor an expression builds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CtorKind {
    Ok,
    Err,
    Some,
    None,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TemplatePiece {
    Text(String),
    /// An interpolated expression, with the optional `:spec` padding
    /// (`{}`, `{name}`, `{:>5}`, `{name:.2}`, ...). Backtick
    /// `${expr}` interpolations carry no spec.
    Expr(Expr, Option<FormatSpec>),
}

/// The `:spec` of a `{}`/`{name}` format placeholder (Rust-style,
/// minus type specifiers): `[fill][align][sign][width][.precision]`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FormatSpec {
    /// Padding character (space by default; `0` for zero-padding).
    pub fill: char,
    /// `<` left, `>` right, `^` center; `None` = the value's default
    /// (left for strings, right for everything else).
    pub align: Option<char>,
    /// `+` or `-` for numbers (`+` forces the sign on positives).
    pub sign: Option<char>,
    pub width: Option<usize>,
    /// Float: decimal places. String: maximum characters (truncated).
    pub precision: Option<usize>,
}

/// One entry of an object literal: `name: value`, or a spread
/// `..base` (struct update: start from `base`'s fields). A spread is
/// only allowed as the last entry.
#[derive(Debug, Clone, PartialEq)]
pub enum ObjectField {
    Field { name: Ident, value: Expr },
    Spread(Expr),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnaryOp {
    Not,
    Neg,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinaryOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Eq,
    Ne,
    Lt,
    Gt,
    Le,
    Ge,
    And,
    Or,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssignOp {
    Assign,
    Add,
    Sub,
    Mul,
    Div,
}
