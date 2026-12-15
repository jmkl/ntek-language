//! The embedding API (spec §15): the one type host applications touch.

use std::collections::HashMap;
use std::path::Path;

use crate::ast::{Program, Stmt, StmtKind};
use crate::check::{self, TypeInfo};
use crate::error::{Error, ErrorKind, Result};
use std::rc::Rc;

use crate::host::{HostFunction, HostRegistry, IntoHostFn};
use crate::interp::Interpreter;
use crate::lexer::Lexer;
use crate::limits::Limits;
use crate::parser::Parser;
use crate::types::Type;
use crate::value::Value;

/// A parsed and type-checked program, ready to execute.
#[derive(Debug)]
pub struct Script {
    pub(crate) program: Program,
    pub(crate) info: TypeInfo,
}

/// Finds the source of `import a::b;` given the module path `"a::b"`.
type ModuleLoader = Box<dyn Fn(&str) -> std::result::Result<String, String>>;

/// At most this many imported modules per script.
const MAX_MODULES: usize = 256;

pub struct Engine {
    host: HostRegistry,
    print: Box<dyn Fn(&str)>,
    limits: Limits,
    loader: Option<ModuleLoader>,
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
            print: Box::new(|line: &str| println!("{line}")),
            limits: Limits::default(),
            loader: None,
        }
    }

    /// Decide where `import a::b;` finds its source (for scripts compiled with
    /// [`Engine::compile`]). The closure receives the module path `"a::b"`
    /// and returns the module's source text or an error message.
    /// [`Engine::compile_file`] reads modules from disk instead.
    pub fn set_module_loader(
        &mut self,
        loader: impl Fn(&str) -> std::result::Result<String, String> + 'static,
    ) -> &mut Self {
        self.loader = Some(Box::new(loader));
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
    pub fn on_print(&mut self, f: impl Fn(&str) + 'static) -> &mut Self {
        self.print = Box::new(f);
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
            callback: Rc::new(move |_args: &[Value]| -> Result<Value> {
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
        f: impl Fn(&[Value]) -> Result<Value> + 'static,
    ) -> &mut Self {
        self.host.insert(HostFunction {
            name: name.to_string(),
            params,
            ret,
            callback: Rc::new(f),
        });
        self
    }

    pub fn has_fn(&self, name: &str) -> bool {
        self.host.get(name).is_some()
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

    /// Compile a script file. `import a::b;` loads `a/b.ntek` relative to the
    /// directory of this file.
    pub fn compile_file(&self, path: &Path) -> Result<Script> {
        let source = std::fs::read_to_string(path)
            .map_err(|e| Error::host(format!("cannot read `{}`: {e}", path.display())))?;
        self.compile_at(&source, path)
    }

    /// Like [`Engine::compile_file`] for source text you already read from `path`.
    pub fn compile_at(&self, source: &str, path: &Path) -> Result<Script> {
        let base = path.parent().map(Path::to_path_buf).unwrap_or_default();
        let loader = move |module: &str| -> std::result::Result<String, String> {
            let mut file = base.clone();
            for part in module.split("::") {
                file.push(part);
            }
            file.set_extension("ntek");
            std::fs::read_to_string(&file).map_err(|e| format!("{}: {e}", file.display()))
        };
        self.compile_with(source, &path.display().to_string(), Some(&loader))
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
        loader: Option<&dyn Fn(&str) -> std::result::Result<String, String>>,
    ) -> Result<Script> {
        // files[0] is the script itself; imported modules are appended.
        let mut files: Vec<(String, String)> = vec![(name.to_string(), source.to_string())];
        match self.build(&mut files, loader) {
            Ok(script) => Ok(script),
            Err(mut e) => {
                // Errors inside an imported module remember which one.
                if let Some(span) = e.span {
                    if span.file != 0 {
                        if let Some((module, text)) = files.get(span.file as usize) {
                            e.module = Some((module.clone(), text.clone()));
                        }
                    }
                }
                Err(e)
            }
        }
    }

    fn build(
        &self,
        files: &mut Vec<(String, String)>,
        loader: Option<&dyn Fn(&str) -> std::result::Result<String, String>>,
    ) -> Result<Script> {
        let source = files[0].1.clone();
        self.check_source_len(&source)?;
        let tokens = Lexer::new(&source).tokenize()?;
        let program = Parser::with_max_nesting(tokens, self.limits.max_nesting).parse_program()?;

        let mut loaded: HashMap<String, u16> = HashMap::new();
        let mut stack: Vec<String> = Vec::new();
        let items = self.expand_imports(program, 0, files, &mut loaded, &mut stack, loader)?;
        let program = Program { items };

        let info = check::check(&program, &self.host)?;
        Ok(Script { program, info })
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

    /// Replace every `import` by the items of the module it names. Imported
    /// items come first (each module once, its own imports before it), then
    /// the importing file's items. Modules may only contain declarations.
    fn expand_imports(
        &self,
        program: Program,
        file_id: u16,
        files: &mut Vec<(String, String)>,
        loaded: &mut HashMap<String, u16>,
        stack: &mut Vec<String>,
        loader: Option<&dyn Fn(&str) -> std::result::Result<String, String>>,
    ) -> Result<Vec<Stmt>> {
        let mut imported: Vec<Stmt> = Vec::new();
        let mut own: Vec<Stmt> = Vec::new();

        for stmt in program.items {
            let span = stmt.span;
            match stmt.kind {
                StmtKind::Import(path) => {
                    let name = path
                        .iter()
                        .map(|p| p.name.as_str())
                        .collect::<Vec<_>>()
                        .join("::");
                    if stack.contains(&name) {
                        return Err(Error::parse(
                            format!("import cycle: {} -> {name}", stack.join(" -> ")),
                            span,
                        ));
                    }
                    if loaded.contains_key(&name) {
                        continue;
                    }
                    let Some(load) = loader else {
                        return Err(Error::parse(
                            format!(
                                "cannot import `{name}`: no module loader is set (use Engine::compile_file or Engine::set_module_loader)"
                            ),
                            span,
                        ));
                    };
                    let source = load(&name).map_err(|msg| {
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
                    files.push((name.clone(), source.clone()));
                    loaded.insert(name.clone(), id);

                    let mut tokens = Lexer::new(&source).tokenize().map_err(|e| in_file(e, id))?;
                    for token in &mut tokens {
                        token.span = token.span.in_file(id);
                    }
                    let module = Parser::with_max_nesting(tokens, self.limits.max_nesting)
                        .parse_program()
                        .map_err(|e| in_file(e, id))?;

                    stack.push(name);
                    let items = self.expand_imports(module, id, files, loaded, stack, loader)?;
                    stack.pop();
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

    /// Execute an already-compiled script.
    pub fn execute(&self, script: &Script) -> Result<Value> {
        Interpreter::new(&self.host, &*self.print, script, self.limits).run()
    }

    /// Compile and execute in one step.
    pub fn run(&self, source: &str) -> Result<Value> {
        let script = self.compile(source)?;
        self.execute(&script)
    }

    /// Call a script-defined function from Rust. Top-level `let`/`const`
    /// declarations are initialised first; other top-level statements are not run.
    pub fn call_fn(&self, script: &Script, name: &str, args: Vec<Value>) -> Result<Value> {
        Interpreter::new(&self.host, &*self.print, script, self.limits).call_fn(name, args)
    }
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
            Ok(Value::Str(format!("hi {name}")))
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
}
