//! Tree-walking interpreter (spec §1, §4-§12).
//!
//! The checker has already validated the program, so type errors here would
//! be interpreter bugs; they are still reported as runtime errors rather than
//! panics. Real runtime failures: division by zero, integer overflow,
//! out-of-range index, missing dynamic-json field, call-stack overflow.
//!
//! Values are copied on assignment and when passed to functions (no aliasing).

use std::collections::{BTreeMap, HashMap};

use crate::ast::{
    ArmBody, AssignOp, BinaryOp, BindPat, Block, ElseBranch, Expr, ExprKind, FnDecl, Ident, IfCond,
    IfStmt, JsDecl, LambdaBody, MatchArm, ObjectField, Pat, PatKind, Stmt, StmtKind, TemplatePiece,
    UnaryOp,
};
use crate::check::{
    COERCE_FLOAT, COERCE_NULL_NONE, COERCE_OPTION_JSON, COERCE_WRAP_OK, COERCE_WRAP_SOME,
    SOFT_BUILTINS, expr_key, resolve_type,
};
use crate::env::Env;
use crate::error::{Error, Result};
use crate::host::{HostCtx, HostRegistry};
use crate::json;
use crate::limits::{Limits, RECOMMENDED_STACK_BYTES};
use crate::stdlib;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use crate::engine::ScriptInner;
use crate::span::Span;
use crate::types::Type;
use crate::value::{Closure, EnumPayload, JsValue, Object, TaskInner, Value};

/// Control-flow signal from executing a statement.
#[derive(Debug)]
pub enum Flow {
    Normal,
    /// A block produced a value (its last expression, written without
    /// `;`). It becomes the enclosing function's return value when the
    /// block is the function body, and is discarded otherwise.
    Value(Value),
    Return(Value),
    Break,
    Continue,
}

/// Evaluation failure channel: a raised runtime error, or an early
/// return requested by the `?` operator (converted to `Flow::Return`
/// by the nearest block, or to the function's result at the call
/// boundary — it never crosses a function boundary as an `Err`).
enum EvalError {
    Runtime(Error),
    EarlyReturn(Value),
}

impl From<Error> for EvalError {
    fn from(e: Error) -> Self {
        EvalError::Runtime(e)
    }
}

/// Convert a value result into the public channel at API boundaries:
/// an early return (`?`) from the called function is its result value.
fn runtime_value(r: std::result::Result<Value, EvalError>) -> Result<Value> {
    match r {
        Ok(v) => Ok(v),
        Err(EvalError::EarlyReturn(v)) => Ok(v),
        Err(EvalError::Runtime(e)) => Err(e),
    }
}

/// Convert a statement result into the public channel: an early return
/// (`?`) becomes `Flow::Return`, a runtime error stays an `Err`.
fn flow_result(r: std::result::Result<Flow, EvalError>) -> Result<Flow> {
    match r {
        Ok(f) => Ok(f),
        Err(EvalError::Runtime(e)) => Err(e),
        Err(EvalError::EarlyReturn(v)) => Ok(Flow::Return(v)),
    }
}

/// Binding introduced for the duration of a block: (name, value, mutable).
type Binding = (String, Value, bool);

/// Engine-owned persistent store for `@global` declarations:
/// name -> (value, declared type). Shared across every execution on
/// the owning `Engine` (the Lua `_G` analogue); seeded into the
/// interpreter's global scope at run start, written back at the end.
pub(crate) type GlobalStore = Arc<Mutex<HashMap<String, (Value, Type)>>>;

/// Lock the `@global` store. Critical sections are single map operations, so
/// the map stays consistent after a panic and poisoning can be ignored.
/// Never hold the guard while evaluating script or calling host code.
fn lock_globals(store: &GlobalStore) -> std::sync::MutexGuard<'_, HashMap<String, (Value, Type)>> {
    store
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The error a cancelled task ends with.
const TASK_CANCELLED: &str = "task cancelled";

/// Steps an interpreter reserves from the shared budget at a time.
const STEP_SLICE: u64 = 1024;

/// Completes a task and frees its thread slot, even if the worker panics.
struct TaskGuard {
    task: Arc<TaskInner>,
    ctx: Arc<RunCtx>,
}

impl Drop for TaskGuard {
    fn drop(&mut self) {
        // No-op after a normal completion: the first result wins.
        self.task.complete(Err("task panicked".to_string()));
        self.ctx
            .active_threads
            .fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
    }
}

/// State shared by a run and every thread it spawns: the step and
/// output budgets, the wall-clock start, cancellation, the
/// `@global` store, and the owned script/host/print handles a
/// worker thread needs to build its own interpreter.
pub struct RunCtx {
    steps: std::sync::atomic::AtomicU64,
    output_bytes: std::sync::atomic::AtomicUsize,
    allocated: std::sync::atomic::AtomicUsize,
    /// Message of the first exceeded limit. Once set, `try` can no longer
    /// swallow errors and every task stops at its next check.
    tripped: std::sync::OnceLock<String>,
    started: Instant,
    abort: std::sync::Arc<std::sync::atomic::AtomicBool>,
    globals: Option<GlobalStore>,
    script: std::sync::Arc<ScriptInner>,
    host: std::sync::Arc<HostRegistry>,
    print: std::sync::Arc<dyn Fn(&str) + Send + Sync>,
    write: std::sync::Arc<dyn Fn(&str) + Send + Sync>,
    flush: std::sync::Arc<dyn Fn() + Send + Sync>,
    active_threads: std::sync::atomic::AtomicUsize,
    /// Application state (`Engine::set_state`), handed to host functions.
    state: Option<std::sync::Arc<dyn std::any::Any + Send + Sync>>,
}

pub struct Interpreter<'a> {
    host: &'a HostRegistry,
    print: Arc<dyn Fn(&str) + Send + Sync>,
    write: Arc<dyn Fn(&str) + Send + Sync>,
    flush: Arc<dyn Fn() + Send + Sync>,
    script_arc: Arc<ScriptInner>,
    /// Script functions by canonical module-qualified key.
    fns: Arc<crate::check::FastMap<String, Arc<FnDecl>>>,
    env: Env,
    depth: usize,
    /// Return types of enclosing user-function calls (for `?`).
    fn_rets: Vec<Type>,
    limits: Limits,
    /// Steps left in the slice reserved from `ctx.steps`
    /// (see [`Interpreter::tick`]).
    slice: u64,
    /// The task this interpreter runs, if it is a worker.
    task: Option<Arc<TaskInner>>,
    ctx: Arc<RunCtx>,
    /// Tasks spawned by this interpreter, joined implicitly when
    /// the run (or the owning task) finishes.
    tasks: Vec<Arc<TaskInner>>,
}

/// Canonical key of a declaration named `name` in file `file`
/// (bare for the root script).
pub(crate) fn own_key(script: &ScriptInner, file: u16, name: &str) -> String {
    match script.program.modules.get(file as usize) {
        Some(m) if !m.prefix.is_empty() => format!("{}::{name}", m.prefix),
        _ => name.to_string(),
    }
}

impl<'a> Interpreter<'a> {
    pub fn new(
        host: &'a HostRegistry,
        print: Arc<dyn Fn(&str) + Send + Sync>,
        write: Arc<dyn Fn(&str) + Send + Sync>,
        flush: Arc<dyn Fn() + Send + Sync>,
        script: Arc<ScriptInner>,
        limits: Limits,
    ) -> Self {
        let fns = Arc::clone(&script.fns);
        // Owned handles for spawned worker threads (built here so
        // `with_abort`/`with_globals` can swap fields before any
        // thread clones the context).
        let ctx = Arc::new(RunCtx {
            steps: std::sync::atomic::AtomicU64::new(0),
            output_bytes: std::sync::atomic::AtomicUsize::new(0),
            allocated: std::sync::atomic::AtomicUsize::new(0),
            tripped: std::sync::OnceLock::new(),
            started: Instant::now(),
            abort: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            globals: None,
            script: script.clone(),
            host: Arc::new(host.clone()),
            print: print.clone(),
            write: write.clone(),
            flush: flush.clone(),
            active_threads: std::sync::atomic::AtomicUsize::new(0),
            state: None,
        });
        Self {
            host,
            print,
            write,
            flush,
            script_arc: script,
            fns,
            env: Env::new(),
            depth: 0,
            fn_rets: Vec::new(),
            limits,
            slice: 0,
            task: None,
            ctx,
            tasks: Vec::new(),
        }
    }

    /// Share a host abort flag with this interpreter (see
    /// `Engine::abort_handle`); checked at every tick.
    pub fn with_abort(mut self, abort: std::sync::Arc<std::sync::atomic::AtomicBool>) -> Self {
        if let Some(ctx) = Arc::get_mut(&mut self.ctx) {
            ctx.abort = abort;
        }
        self
    }

    /// Share the owning engine's `@global` store with this interpreter
    /// (see `Engine::globals_handle`). Without it, `@global`
    /// declarations are seeded nowhere and read as undefined.
    pub fn with_globals(mut self, globals: GlobalStore) -> Self {
        if let Some(ctx) = Arc::get_mut(&mut self.ctx) {
            ctx.globals = Some(globals);
        }
        self
    }

    /// Share the owning engine's application state with this interpreter
    /// (see `Engine::set_state`): host functions read it through
    /// `HostCtx::state`.
    pub fn with_state(
        mut self,
        state: Option<std::sync::Arc<dyn std::any::Any + Send + Sync>>,
    ) -> Self {
        if let Some(ctx) = Arc::get_mut(&mut self.ctx) {
            ctx.state = state;
        }
        self
    }

    fn script(&self) -> &ScriptInner {
        &self.script_arc
    }

    /// Possible canonical keys of a bare name beyond the name itself:
    /// its own module's qualified key and any selective import. Empty
    /// (and allocation-free) for the common root-script case.
    fn other_candidates(&self, name: &str, span: Span) -> Vec<String> {
        let Some(m) = self.script().program.modules.get(span.file as usize) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        if !m.prefix.is_empty() {
            out.push(format!("{}::{name}", m.prefix));
        }
        if let Some(sel) = m.selective.get(name) {
            if !out.contains(sel) {
                out.push(sel.clone());
            }
        }
        out
    }

    /// Canonical script-function key for a bare name referenced at
    /// `span`, if one is registered.
    fn fn_key(&self, name: &str, span: Span) -> Option<&str> {
        if let Some((k, _)) = self.fns.get_key_value(name) {
            return Some(k.as_str());
        }
        for cand in self.other_candidates(name, span) {
            if let Some((k, _)) = self.fns.get_key_value(&cand) {
                return Some(k.as_str());
            }
        }
        None
    }

    /// Read a bare variable at `span`: the plain name first, then its
    /// module-qualified candidates. One lookup in the common case.
    fn env_get(&self, name: &str, span: Span) -> Option<&Value> {
        if let Some(v) = self.env.get(name) {
            return Some(v);
        }
        for cand in self.other_candidates(name, span) {
            if let Some(v) = self.env.get(&cand) {
                return Some(v);
            }
        }
        None
    }

    /// Mutable variant of [`Interpreter::env_get`] (assignment).
    fn env_get_mut(&mut self, name: &str, span: Span) -> Option<&mut crate::env::Binding> {
        if self.env.get(name).is_some() {
            return self.env.get_binding_mut(name);
        }
        let cands = self.other_candidates(name, span);
        for cand in cands {
            if self.env.get(&cand).is_some() {
                return self.env.get_binding_mut(&cand);
            }
        }
        None
    }

    /// Owned `(name, name span, initializer, declared type)` for every
    /// top-level `@global` declaration in the program (imported items
    /// are spliced into the program, so they are included).
    fn global_decls(&self) -> Vec<(String, Span, Expr, Option<Type>)> {
        self.script()
            .program
            .items
            .iter()
            .filter_map(|stmt| match &stmt.kind {
                StmtKind::Var(v) if v.global => {
                    let name = &v.names()[0];
                    let key = own_key(self.script(), name.span.file, &name.name);
                    Some((
                        key.clone(),
                        name.span,
                        v.init.clone(),
                        self.script().info.global_types.get(&key).cloned(),
                    ))
                }
                _ => None,
            })
            .collect()
    }

    /// Seed scope 0 with `@global` bindings from the engine store.
    /// A global with no stored value yet evaluates its initializer
    /// (once) and is stored immediately; a stored value whose type no
    /// longer matches the declaration is a runtime error.
    fn seed_globals(&mut self) -> Result<()> {
        let Some(store) = self.ctx.globals.clone() else {
            return Ok(());
        };
        for (name, span, init, expected) in self.global_decls() {
            let stored = {
                let map = lock_globals(&store);
                map.get(&name).cloned()
            };
            let value = match stored {
                Some((value, ty)) => {
                    if let Some(exp) = &expected {
                        if ty != *exp {
                            return Err(Error::runtime(
                                format!(
                                    "global `{name}` holds a `{ty}` but this script declares `{exp}`; \
                                     clear the engine globals or fix the declaration"
                                ),
                                Some(span),
                            ));
                        }
                        if *exp == Type::Float {
                            if let Value::Int(n) = value {
                                Value::Float(n as f64)
                            } else {
                                value
                            }
                        } else {
                            value
                        }
                    } else {
                        value
                    }
                }
                None => {
                    let value = match self.eval_expr(&init) {
                        Ok(v) => v,
                        Err(EvalError::Runtime(e)) => return Err(e),
                        Err(EvalError::EarlyReturn(v)) => v,
                    };
                    let ty = expected.clone().unwrap_or_else(|| value.type_of());
                    lock_globals(&store).insert(name.clone(), (value.clone(), ty));
                    value
                }
            };
            // Duplicate `@global` names in one program are a checker
            // error; if one slips through, the first seeding wins.
            self.env.declare_global(&name, value, true);
        }
        Ok(())
    }

    /// Bind every `@js` declaration in the global scope as an
    /// unbound `js` value (definition only). Calls resolve this
    /// binding like a closure variable.
    fn seed_js_names(&mut self) {
        let decls: Vec<(Span, JsDecl)> = self
            .script()
            .program
            .items
            .iter()
            .filter_map(|stmt| match &stmt.kind {
                StmtKind::Js(j) => Some((stmt.span, j.clone())),
                _ => None,
            })
            .collect();
        for (decl_span, decl) in decls {
            let params: Vec<(String, Type)> = decl
                .params
                .iter()
                .map(|p| {
                    let ty = resolve_type(&p.ty, &self.script().info).unwrap_or(Type::Json);
                    (p.name.name.clone(), ty)
                })
                .collect();
            let value = Value::Js(Box::new(JsValue {
                name: decl.name.name.clone(),
                params,
                body: decl.body.clone(),
                args: None,
            }));
            let key = own_key(self.script(), decl_span.file, &decl.name.name);
            self.env.declare_global(&key, value, false);
        }
    }

    /// Bind arguments to an `@js` definition, producing a callable
    /// `js` value. Arity and declared types are checked (the checker
    /// already validated the call site; this guards values arriving
    /// through variables), as is renderability as JSON literals.
    fn bind_js_call(
        &self,
        def: &JsValue,
        args: Vec<Value>,
        span: Span,
    ) -> std::result::Result<Value, EvalError> {
        if args.len() != def.params.len() {
            return Err(Error::runtime(
                format!(
                    "`{}` expects {} argument(s), got {}",
                    def.name,
                    def.params.len(),
                    args.len()
                ),
                Some(span),
            )
            .into());
        }
        let mut bound = Vec::with_capacity(args.len());
        for (v, (_, ty)) in args.into_iter().zip(&def.params) {
            let v = if *ty == Type::Float {
                if let Value::Int(n) = v {
                    Value::Float(n as f64)
                } else {
                    v
                }
            } else {
                v
            };
            if !value_conforms(&v, ty) {
                return Err(Error::runtime(
                    format!("argument must be `{ty}`, got `{}`", v.type_of()),
                    Some(span),
                )
                .into());
            }
            bound.push(v);
        }
        JsValue::render_args(&bound).map_err(|msg| Error::runtime(msg, Some(span)))?;
        Ok(Value::Js(Box::new(JsValue {
            name: def.name.clone(),
            params: def.params.clone(),
            body: def.body.clone(),
            args: Some(bound),
        })))
    }

    /// Write current `@global` values back to the engine store. Runs on
    /// every exit path (success, error, abort) — mutations made before
    /// a failure persist, like assignments to Lua globals.
    fn flush_globals(&self) {
        let globals = self.ctx.globals.clone();
        let Some(store) = &globals else {
            return;
        };
        let updates: Vec<(String, (Value, Type))> = self
            .global_decls()
            .into_iter()
            .filter_map(|(name, _, _, expected)| {
                let value = self.env.get(&name)?.clone();
                let ty = expected.unwrap_or_else(|| value.type_of());
                Some((name, (value, ty)))
            })
            .collect();
        lock_globals(store).extend(updates);
    }

    // ---- limits -------------------------------------------------------------------

    /// Refresh this interpreter's `@global` bindings from the
    /// engine store (after a `join()`, so a finished task's flushed
    /// writes become visible here before our own flush overwrites
    /// them with stale copies).
    fn refresh_globals(&mut self) {
        let Some(store) = self.ctx.globals.clone() else {
            return;
        };
        for (name, _, _, _) in self.global_decls() {
            let stored = {
                let map = lock_globals(&store);
                map.get(&name).cloned()
            };
            if let Some((value, _)) = stored {
                if let Some(b) = self.env.get_binding_mut(&name) {
                    b.value = value;
                } else {
                    self.env.declare_global(&name, value, true);
                }
            }
        }
    }

    /// Count one unit of work; fails when the step or time budget is spent.
    ///
    /// Steps are reserved from the shared budget in slices, so the per-node
    /// cost is a decrement and `max_steps` is exact across all tasks.
    #[inline]
    fn tick(&mut self, span: Span) -> Result<()> {
        if self.slice > 0 {
            self.slice -= 1;
            return Ok(());
        }
        self.refill(span)
    }

    fn refill(&mut self, span: Span) -> Result<()> {
        use std::sync::atomic::Ordering::Relaxed;
        self.check_interrupts(span)?;
        let mut granted = STEP_SLICE;
        if let Some(max) = self.limits.max_steps {
            let reserved = self.ctx.steps.try_update(Relaxed, Relaxed, |used| {
                (used < max).then(|| used + STEP_SLICE.min(max - used))
            });
            match reserved {
                Ok(used) => granted = STEP_SLICE.min(max - used),
                Err(_) => {
                    return Err(self.trip(format!("step limit exceeded ({max} steps)"), span));
                }
            }
        }
        self.slice = granted - 1;
        Ok(())
    }

    /// Charge `units` steps at once (work done inside a builtin).
    fn consume(&mut self, mut units: u64, span: Span) -> Result<()> {
        while units > self.slice {
            units -= self.slice;
            self.slice = 0;
            self.tick(span)?;
            units -= 1;
        }
        self.slice -= units;
        Ok(())
    }

    /// Charge the work a builtin method did (pattern matching).
    fn drain_work(&mut self, span: Span) -> Result<()> {
        match stdlib::take_work() {
            0 => Ok(()),
            work => self.consume(work / 64 + 1, span),
        }
    }

    fn is_cancelled(&self) -> bool {
        self.task.as_ref().is_some_and(|t| t.is_cancelled())
    }

    /// Wait at most `limit` for a task; `None` if it is still running.
    fn await_task_for(
        &self,
        task: &TaskInner,
        limit: std::time::Duration,
        span: Span,
    ) -> Result<Option<std::result::Result<Value, String>>> {
        let started = std::time::Instant::now();
        loop {
            let left = limit.saturating_sub(started.elapsed());
            let slice = left.min(std::time::Duration::from_millis(10));
            if let Some(result) = task.wait_for(slice) {
                return Ok(Some(result));
            }
            if left.is_zero() {
                return Ok(None);
            }
            self.check_interrupts(span)?;
        }
    }

    /// `task.cancel()` and `task.join_timeout(ms)`.
    fn task_method(
        &mut self,
        e: &Expr,
        target: &Expr,
        name: &str,
        values: &[Value],
    ) -> std::result::Result<Value, EvalError> {
        let Value::Task(task) = self.receiver(target)? else {
            return Err(Error::runtime(format!("`{name}` expects a task"), Some(e.span)).into());
        };
        if name == "cancel" {
            task.cancel();
            return Ok(Value::Void);
        }
        let Some(Value::Int(ms)) = values.first() else {
            return Err(Error::runtime("`join_timeout` expects milliseconds", Some(e.span)).into());
        };
        let limit = std::time::Duration::from_millis((*ms).max(0) as u64);
        let Some(result) = self.await_task_for(&task, limit, e.span)? else {
            return Ok(Value::Option(None));
        };
        task.mark_joined();
        self.refresh_globals();
        let result = match result {
            Ok(v) => Ok(Box::new(v)),
            Err(msg) => Err(Box::new(Value::Str(msg.into()))),
        };
        Ok(Value::Option(Some(Box::new(Value::Result(result)))))
    }

    /// Note on an unwinding error which call it is leaving.
    fn add_frame(&self, error: &mut Error, function: &str, call_site: Option<Span>) {
        let module = call_site
            .filter(|s| s.file != 0)
            .and_then(|s| self.script_arc.files.get(s.file as usize).cloned());
        error.push_frame(crate::error::Frame {
            function: function.to_string(),
            call_site,
            module,
        });
    }

    /// Record a fatal limit, which `try` must not swallow.
    fn trip(&self, message: String, span: Span) -> Error {
        let _ = self.ctx.tripped.set(message.clone());
        Error::runtime(message, Some(span))
    }

    /// Exceeded limits, host abort and the wall-clock limit.
    fn check_interrupts(&self, span: Span) -> Result<()> {
        if let Some(first) = self.ctx.tripped.get() {
            return Err(Error::runtime(first.clone(), Some(span)));
        }
        // Not `trip`: cancelling one task must not stop the others.
        if self.is_cancelled() {
            return Err(Error::runtime(TASK_CANCELLED, Some(span)));
        }
        if self.ctx.abort.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(self.trip("cancelled by host".to_string(), span));
        }
        if let Some(limit) = self.limits.max_duration {
            if self.ctx.started.elapsed() > limit {
                let message = format!("time limit exceeded ({} ms)", limit.as_millis());
                return Err(self.trip(message, span));
            }
        }
        Ok(())
    }

    /// Charge bytes against the cumulative allocation budget.
    fn charge(&mut self, bytes: usize, span: Span) -> Result<()> {
        let max = self.limits.max_alloc_bytes;
        if bytes == 0 || max == usize::MAX {
            return Ok(());
        }
        let before = self
            .ctx
            .allocated
            .fetch_add(bytes, std::sync::atomic::Ordering::Relaxed);
        if before.saturating_add(bytes) > max {
            let message = format!("allocation limit exceeded ({max} bytes)");
            return Err(self.trip(message, span));
        }
        Ok(())
    }

    fn charge_captured(&mut self, captured: &[(String, Value, bool)], span: Span) -> Result<()> {
        let bytes = captured.iter().fold(0usize, |n, (name, v, _)| {
            n.saturating_add(name.len()).saturating_add(v.heap_bytes())
        });
        self.charge(bytes, span)
    }

    fn await_task(
        &self,
        task: &TaskInner,
        span: Span,
    ) -> Result<std::result::Result<Value, String>> {
        loop {
            if let Some(result) = task.wait_for(std::time::Duration::from_millis(10)) {
                return Ok(result);
            }
            self.check_interrupts(span)?;
        }
    }

    fn check_str_len(&self, len: usize, span: Span) -> Result<()> {
        if len > self.limits.max_string_len {
            return Err(Error::runtime(
                format!("string is longer than {} bytes", self.limits.max_string_len),
                Some(span),
            ));
        }
        Ok(())
    }

    fn check_depth(&self, v: &Value, span: Span) -> Result<()> {
        if v.nesting_exceeds(self.limits.max_value_depth) {
            return Err(Error::runtime(
                format!(
                    "value is nested more than {} levels deep",
                    self.limits.max_value_depth
                ),
                Some(span),
            ));
        }
        Ok(())
    }

    /// Run top-level items in order. Function and type declarations are
    /// hoisted. A top-level `return expr;` becomes the script's result.
    /// `@global` values are seeded from (and written back to) the
    /// engine store around the run.
    pub fn run(&mut self) -> Result<Value> {
        let result = self.run_inner();
        let tasks = self.finish_and_refresh();
        self.flush_globals();
        match (result, tasks) {
            (Err(e), _) => Err(e),
            (Ok(_), Err(e)) => Err(e),
            (Ok(v), Ok(())) => Ok(v),
        }
    }

    /// Implicit join: wait for every task this interpreter spawned
    /// (structured concurrency — no thread outlives its run). The
    /// first failed unjoined task, if any, becomes the run's error.
    fn finish_tasks(&mut self) -> Result<()> {
        let tasks = std::mem::take(&mut self.tasks);
        let mut first: Option<Error> = None;
        for t in &tasks {
            if t.is_joined() {
                continue;
            }
            if let Err(msg) = t.result() {
                let cancelled = msg == TASK_CANCELLED && t.is_cancelled();
                if !cancelled && first.is_none() {
                    first = Some(Error::runtime(
                        format!("spawned task failed: {msg}"),
                        Some(t.spawn_span),
                    ));
                }
            }
        }
        match first {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    /// [`Interpreter::finish_tasks`] plus a `@global` refresh, but
    /// only when tasks actually ran — refreshing unconditionally
    /// would overwrite this interpreter's own mutations with the
    /// (stale) store snapshot.
    fn finish_and_refresh(&mut self) -> Result<()> {
        let had_tasks = !self.tasks.is_empty();
        let result = self.finish_tasks();
        if had_tasks {
            self.refresh_globals();
        }
        result
    }

    fn run_inner(&mut self) -> Result<Value> {
        self.seed_globals()?;
        self.seed_js_names();
        let script = self.script_arc.clone();
        for stmt in &script.program.items {
            if matches!(
                stmt.kind,
                StmtKind::Fn(_)
                    | StmtKind::Object(_)
                    | StmtKind::Enum(_)
                    | StmtKind::Import(_)
                    | StmtKind::ImportSelective { .. }
            ) {
                continue;
            }
            if let StmtKind::Var(v) = &stmt.kind {
                if v.global {
                    continue; // seeded from the engine store, above
                }
            }
            if let Flow::Return(v) = flow_result(self.exec_stmt(stmt))? {
                return Ok(v);
            }
        }
        Ok(Value::Void)
    }

    /// Call a script function from the host. Only top-level `let`/`const`
    /// declarations are (re)initialised first; other top-level statements
    /// do not run. `@global` declarations are seeded from the engine
    /// store instead, and written back when the call finishes.
    pub fn call_fn(&mut self, name: &str, args: Vec<Value>) -> Result<Value> {
        let script = self.script_arc.clone();
        let Some((key, decl)) = self
            .fns
            .get_key_value(name)
            .map(|(k, d)| (k.clone(), d.clone()))
        else {
            return Err(Error::runtime(format!("no function named `{name}`"), None));
        };
        let Some(sig) = script.info.functions.get(&key) else {
            return Err(Error::runtime(format!("no signature for `{name}`"), None));
        };
        if args.len() < sig.required_params() || args.len() > sig.params.len() {
            return Err(Error::runtime(
                format!(
                    "`{name}` expects {} argument(s), got {}",
                    sig.params.len(),
                    args.len()
                ),
                None,
            ));
        }
        let mut checked = Vec::with_capacity(args.len());
        for (i, (v, p)) in args.into_iter().zip(&sig.params).enumerate() {
            let v = match (v, &p.ty) {
                (Value::Int(n), Type::Float) => Value::Float(n as f64),
                (v, _) => v,
            };
            if !value_conforms(&v, &p.ty) {
                return Err(Error::runtime(
                    format!(
                        "argument {} of `{name}` must be `{}`, got `{}`",
                        i + 1,
                        p.ty,
                        v.type_of()
                    ),
                    None,
                ));
            }
            checked.push(v);
        }

        self.init_for_call()?;
        let result = runtime_value(self.call_user(&decl, checked, None));
        self.finish_call(result)
    }

    /// Call a closure value from the host (a function the script handed out,
    /// e.g. an event handler stored by the app). Top-level initialisation,
    /// `@global` seeding and write-back behave like [`Interpreter::call_fn`].
    /// The value must be a function (a lambda or a variable holding one).
    pub fn call_value(&mut self, f: &Value, args: Vec<Value>) -> Result<Value> {
        self.init_for_call()?;
        let result = runtime_value(self.call_fn_value(f, args, Span::default()));
        self.finish_call(result)
    }

    /// Initialise top-level `let`/`const`s and `@global`s before a host call.
    fn init_for_call(&mut self) -> Result<()> {
        self.seed_globals()?;
        self.seed_js_names();
        let script = self.script_arc.clone();
        for stmt in &script.program.items {
            if let StmtKind::Var(v) = &stmt.kind {
                if v.global {
                    continue; // seeded from the engine store, above
                }
                let _ = flow_result(self.exec_stmt(stmt))?;
            }
        }
        Ok(())
    }

    /// Join spawned tasks and write `@global`s back after a host call.
    fn finish_call(&mut self, result: Result<Value>) -> Result<Value> {
        let tasks = self.finish_and_refresh();
        self.flush_globals();
        match (result, tasks) {
            (Err(e), _) => Err(e),
            (Ok(_), Err(e)) => Err(e),
            (Ok(v), Ok(())) => Ok(v),
        }
    }

    // ---- statements -----------------------------------------------------------

    /// Bind a `let`/`const` pattern to an evaluated value. The checker
    /// guarantees tuples for tuple patterns; at runtime a json array is
    /// accepted too (dynamic `json` annotations). `_` binds nothing.
    fn bind_pat(
        &mut self,
        pat: &BindPat,
        value: Value,
        mutable: bool,
        span: Span,
        // Canonical module prefix for top-level declarations
        // (`""` for locals and the root script).
        prefix: &str,
    ) -> std::result::Result<(), EvalError> {
        match pat {
            BindPat::Name(id) => {
                if id.name == "_" {
                    return Ok(());
                }
                let key = if prefix.is_empty() {
                    id.name.clone()
                } else {
                    format!("{prefix}::{}", id.name)
                };
                // A redeclaration shadows the earlier binding (the
                // checker allows Rust-style `let` shadowing).
                self.env.declare(&key, value, mutable);
                Ok(())
            }
            BindPat::Tuple(pats) => {
                let items = match value {
                    Value::Tuple(items) | Value::Vec(items) => items,
                    other => {
                        return Err(Error::runtime(
                            format!("cannot destructure a `{}` value", other.type_of()),
                            Some(span),
                        )
                        .into());
                    }
                };
                if items.len() != pats.len() {
                    return Err(Error::runtime(
                        format!(
                            "tuple has {} element(s), but the pattern binds {}",
                            items.len(),
                            pats.len()
                        ),
                        Some(span),
                    )
                    .into());
                }
                for (p, item) in pats.iter().zip(items) {
                    self.bind_pat(p, item, mutable, span, prefix)?;
                }
                Ok(())
            }
        }
    }

    fn exec_stmt(&mut self, stmt: &Stmt) -> std::result::Result<Flow, EvalError> {
        self.tick(stmt.span)?;
        match &stmt.kind {
            StmtKind::Var(v) => {
                let value = self.eval_expr(&v.init)?;
                let prefix = if self.env.at_global() {
                    self.script()
                        .program
                        .modules
                        .get(stmt.span.file as usize)
                        .map(|m| m.prefix.clone())
                        .unwrap_or_default()
                } else {
                    String::new()
                };
                self.bind_pat(&v.pattern, value, v.mutable, stmt.span, &prefix)?;
                Ok(Flow::Normal)
            }
            // Declarations are hoisted / compile-time only.
            StmtKind::Object(_)
            | StmtKind::Fn(_)
            | StmtKind::Enum(_)
            | StmtKind::Import(_)
            | StmtKind::ImportSelective { .. }
            | StmtKind::Js(_) => Ok(Flow::Normal),
            StmtKind::Match { scrutinee, arms } => self.exec_match(scrutinee, arms, stmt.span),
            StmtKind::Expr(e) => {
                if !self.append_in_place(e)? {
                    self.eval_expr(e)?;
                }
                Ok(Flow::Normal)
            }
            // The block's last expression, without `;`: yields a value
            // that the enclosing block decides to keep or discard.
            StmtKind::TailExpr(e) => Ok(Flow::Value(self.eval_expr(e)?)),
            StmtKind::Return(e) => {
                let v = match e {
                    Some(e) => self.eval_expr(e)?,
                    None => Value::Void,
                };
                Ok(Flow::Return(v))
            }
            StmtKind::Block(b) => self.exec_block(b),
            StmtKind::If(i) => self.exec_if(i),
            StmtKind::Break => Ok(Flow::Break),
            StmtKind::Continue => Ok(Flow::Continue),
            StmtKind::While { cond, body } => {
                while self.eval_bool(cond)? {
                    match self.exec_block(body)? {
                        Flow::Return(v) => return Ok(Flow::Return(v)),
                        Flow::Break => break,
                        _ => {}
                    }
                }
                Ok(Flow::Normal)
            }
            StmtKind::For { var, range, body } => {
                let start = self.eval_int(&range.start)?;
                let end = self.eval_int(&range.end)?;
                let names = [var.name.as_str()];
                if range.inclusive {
                    self.run_loop(body, names, (start..=end).map(|i| [Value::Int(i)]))
                } else {
                    self.run_loop(body, names, (start..end).map(|i| [Value::Int(i)]))
                }
            }
            StmtKind::ForEach { vars, iter, body } => {
                // The collection is evaluated once; the loop sees a snapshot.
                let value = self.eval_expr(iter)?;
                let indexed = self
                    .script()
                    .info
                    .foreach_indexed
                    .contains(&(stmt.span.start, stmt.span.end));
                match (vars.len(), value) {
                    (1, Value::Vec(items)) => self.run_loop(
                        body,
                        [vars[0].name.as_str()],
                        items.into_iter().map(|v| [v]),
                    ),
                    (2, Value::Vec(items)) if indexed => self.run_loop(
                        body,
                        [vars[0].name.as_str(), vars[1].name.as_str()],
                        items
                            .into_iter()
                            .enumerate()
                            .map(|(i, v)| [Value::Int(i as i64), v]),
                    ),
                    (2, Value::Object(obj)) if !indexed => self.run_loop(
                        body,
                        [vars[0].name.as_str(), vars[1].name.as_str()],
                        obj.fields
                            .into_iter()
                            .map(|(k, v)| [Value::Str(k.into()), v]),
                    ),
                    (_, other) => Err(Error::runtime(
                        format!(
                            "cannot loop over a `{}` this way (objects need `for key, value in`, arrays `for item in` or `for index, item in`)",
                            other.type_of()
                        ),
                        Some(iter.span),
                    )
                    .into()),
                }
            }
        }
    }

    /// `s += text;` as a statement: append to the string where it lives
    /// instead of copying it twice (which made building a string O(n^2)).
    /// Returns `false`, having evaluated nothing, for any other statement.
    fn append_in_place(&mut self, e: &Expr) -> std::result::Result<bool, EvalError> {
        let ExprKind::Assign {
            op: AssignOp::Add,
            target,
            value,
        } = &e.kind
        else {
            return Ok(false);
        };
        let ExprKind::Ident(name) = &target.kind else {
            return Ok(false);
        };
        if !matches!(self.env_get(name, target.span), Some(Value::Str(_))) {
            return Ok(false);
        }
        self.tick(e.span)?;
        let rhs = self.eval_expr(value)?;
        if let Value::Str(tail) = &rhs {
            self.charge(tail.len(), e.span)?;
        }
        let max = self.limits.max_string_len;
        match (self.place_mut(target, false)?, rhs) {
            (Value::Str(s), Value::Str(tail)) => {
                if s.len().saturating_add(tail.len()) > max {
                    return Err(Error::runtime(
                        format!("string is longer than {max} bytes"),
                        Some(e.span),
                    )
                    .into());
                }
                s.push_str(&tail);
            }
            (slot, rhs) => {
                let new = binary_op(BinaryOp::Add, slot.clone(), rhs, e.span)?;
                *slot = new;
            }
        }
        Ok(true)
    }

    fn exec_block(&mut self, block: &Block) -> std::result::Result<Flow, EvalError> {
        self.exec_block_with(block, Vec::new())
    }

    fn exec_block_with(
        &mut self,
        block: &Block,
        bindings: Vec<Binding>,
    ) -> std::result::Result<Flow, EvalError> {
        self.env.push_scope();
        for (name, value, mutable) in bindings {
            self.env.declare(&name, value, mutable);
        }
        let result = self.exec_stmts(block);
        self.env.pop_scope();
        result
    }

    /// Run a block's statements in the current scope.
    fn exec_stmts(&mut self, block: &Block) -> std::result::Result<Flow, EvalError> {
        let last = block.stmts.len().saturating_sub(1);
        for (i, stmt) in block.stmts.iter().enumerate() {
            match flow_result(self.exec_stmt(stmt))? {
                Flow::Normal => {}
                // A value from a non-final statement is discarded; the
                // final one is the block's value.
                Flow::Value(_) if i < last => {}
                other => return Ok(other),
            }
        }
        Ok(Flow::Normal)
    }

    /// Run `body` once per row in a single scope, so the loop variables are
    /// declared (and their names allocated) only on the first pass.
    fn run_loop<const N: usize>(
        &mut self,
        body: &Block,
        names: [&str; N],
        rows: impl Iterator<Item = [Value; N]>,
    ) -> std::result::Result<Flow, EvalError> {
        self.env.push_scope();
        let result = self.run_passes(body, names, rows);
        self.env.pop_scope();
        result
    }

    fn run_passes<const N: usize>(
        &mut self,
        body: &Block,
        names: [&str; N],
        rows: impl Iterator<Item = [Value; N]>,
    ) -> std::result::Result<Flow, EvalError> {
        for row in rows {
            self.tick(body.span)?;
            self.env.truncate_scope(N);
            for (name, value) in names.into_iter().zip(row) {
                self.env.declare(name, value, false);
            }
            match self.exec_stmts(body)? {
                Flow::Return(v) => return Ok(Flow::Return(v)),
                Flow::Break => break,
                _ => {}
            }
        }
        Ok(Flow::Normal)
    }

    fn exec_if(&mut self, i: &IfStmt) -> std::result::Result<Flow, EvalError> {
        // `None`: branch not taken. `Some(binds)`: taken, with the
        // pattern bindings (empty for a plain boolean condition).
        let outcome: Option<Vec<(String, Value)>> = match &i.cond {
            IfCond::Expr(c) => {
                if self.eval_bool(c)? {
                    Some(Vec::new())
                } else {
                    None
                }
            }
            IfCond::Let { pattern, value } => {
                let v = self.eval_expr(value)?;
                let mut binds = Vec::new();
                if self.match_pat(pattern, &v, &mut binds) {
                    Some(binds)
                } else {
                    None
                }
            }
        };
        match outcome {
            Some(binding) => {
                let bindings: Vec<Binding> =
                    binding.into_iter().map(|(n, v)| (n, v, false)).collect();
                self.exec_block_with(&i.then_block, bindings)
            }
            None => match i.else_branch.as_deref() {
                Some(ElseBranch::Block(b)) => self.exec_block(b),
                Some(ElseBranch::If(inner)) => self.exec_if(inner),
                None => Ok(Flow::Normal),
            },
        }
    }

    // ---- expressions -------------------------------------------------------------

    /// Evaluate, applying the checker's recorded runtime conversions
    /// (one lookup per expression; see `TypeInfo::coercions`).
    fn eval_expr(&mut self, expr: &Expr) -> std::result::Result<Value, EvalError> {
        let value = self.eval_inner(expr)?;
        let flags = self
            .script()
            .info
            .coercions
            .get(&expr_key(expr))
            .copied()
            .unwrap_or(0);
        if flags == 0 {
            return Ok(value);
        }
        let value = match value {
            Value::Int(n) if flags & COERCE_FLOAT != 0 => Value::Float(n as f64),
            Value::Null if flags & COERCE_NULL_NONE != 0 => return Ok(Value::Option(None)),
            other => other,
        };
        let value = if flags & COERCE_OPTION_JSON != 0 {
            match value {
                Value::Option(Some(inner)) => *inner,
                Value::Option(None) => Value::Null,
                other => other,
            }
        } else {
            value
        };
        if flags & COERCE_WRAP_SOME != 0 {
            if is_container(&value) {
                self.check_depth(&value, expr.span)?;
            }
            return Ok(Value::Option(Some(Box::new(value))));
        }
        if flags & COERCE_WRAP_OK != 0 {
            if is_container(&value) {
                self.check_depth(&value, expr.span)?;
            }
            return Ok(Value::Result(Ok(Box::new(value))));
        }
        Ok(value)
    }

    fn eval_bool(&mut self, expr: &Expr) -> std::result::Result<bool, EvalError> {
        match self.eval_expr(expr)? {
            Value::Bool(b) => Ok(b),
            other => Err(Error::runtime(
                format!("expected `bool`, got `{}`", other.type_of()),
                Some(expr.span),
            )
            .into()),
        }
    }

    fn eval_int(&mut self, expr: &Expr) -> std::result::Result<i64, EvalError> {
        match self.eval_expr(expr)? {
            Value::Int(n) => Ok(n),
            other => Err(Error::runtime(
                format!("expected `int`, got `{}`", other.type_of()),
                Some(expr.span),
            )
            .into()),
        }
    }

    /// Evaluate one node, charging what it allocated to the budget.
    fn eval_inner(&mut self, e: &Expr) -> std::result::Result<Value, EvalError> {
        let value = self.eval_node(e)?;
        // Fast path: scalars own no heap memory and nest nothing.
        if matches!(
            value,
            Value::Int(_) | Value::Float(_) | Value::Bool(_) | Value::Void
        ) {
            return Ok(value);
        }
        match &e.kind {
            ExprKind::Ternary { .. }
            | ExprKind::Match { .. }
            | ExprKind::If(_)
            | ExprKind::NamedArg { .. }
            | ExprKind::Question(_) => {}
            kind => {
                self.charge(value.heap_bytes(), e.span)?;
                let wraps = matches!(
                    kind,
                    ExprKind::Construct { .. }
                        | ExprKind::Try(_)
                        | ExprKind::Defer { .. }
                        | ExprKind::Decode { .. }
                );
                if wraps && is_container(&value) {
                    self.check_depth(&value, e.span)?;
                }
            }
        }
        Ok(value)
    }

    fn eval_node(&mut self, e: &Expr) -> std::result::Result<Value, EvalError> {
        self.tick(e.span)?;
        match &e.kind {
            ExprKind::Int(n) => Ok(Value::Int(*n)),
            ExprKind::Float(x) => Ok(Value::Float(*x)),
            ExprKind::Str(s) => Ok(Value::Str(s.as_str().into())),
            ExprKind::Bool(b) => Ok(Value::Bool(*b)),
            ExprKind::Ident(name) => {
                if let Some(v) = self.env_get(name, e.span) {
                    return Ok(v.clone());
                }
                match name.as_str() {
                    "null" => Ok(Value::Null),
                    "int" => Ok(Value::Type(Type::Int)),
                    "float" => Ok(Value::Type(Type::Float)),
                    "bool" => Ok(Value::Type(Type::Bool)),
                    "str" => Ok(Value::Type(Type::Str)),
                    _ => Err(
                        Error::runtime(format!("undefined variable `{name}`"), Some(e.span)).into(),
                    ),
                }
            }
            ExprKind::Array(items) => {
                let mut values = Vec::with_capacity(items.len());
                for item in items {
                    values.push(self.eval_expr(item)?);
                }
                let nested = values.iter().any(is_container);
                let result = Value::Vec(values);
                if nested {
                    self.check_depth(&result, e.span)?;
                }
                Ok(result)
            }
            ExprKind::Tuple(items) => {
                let mut values = Vec::with_capacity(items.len());
                for item in items {
                    values.push(self.eval_expr(item)?);
                }
                let nested = values.iter().any(is_container);
                let result = Value::Tuple(values);
                if nested {
                    self.check_depth(&result, e.span)?;
                }
                Ok(result)
            }
            ExprKind::Object(fields) => {
                // Evaluate in source order (side effects stay ordered),
                // then assemble: spread base fields first, named fields
                // override them (struct update).
                let mut named: Vec<(String, Value)> = Vec::new();
                let mut base_fields: Option<BTreeMap<String, Value>> = None;
                for f in fields {
                    match f {
                        ObjectField::Field { name, value } => {
                            named.push((name.name.clone(), self.eval_expr(value)?));
                        }
                        ObjectField::Spread(base) => match self.eval_expr(base)? {
                            Value::Object(o) => base_fields = Some(o.fields),
                            other => {
                                return Err(Error::runtime(
                                    format!("cannot spread `{}` into an object", other.type_of()),
                                    Some(base.span),
                                )
                                .into());
                            }
                        },
                    }
                }
                let mut map = base_fields.unwrap_or_default();
                for (k, v) in named {
                    map.insert(k, v);
                }
                let type_name = self.script().info.object_types.get(&expr_key(e)).cloned();
                // Dynamic data never hides an option wrapper (the rule the
                // checker applies to named fields via `coerce`); spread
                // fields have no expression to record it on, so apply it
                // here. Idempotent for the named ones.
                if type_name.is_none() {
                    for v in map.values_mut() {
                        let old = std::mem::replace(v, Value::Null);
                        *v = match old {
                            Value::Option(Some(inner)) => *inner,
                            Value::Option(None) => Value::Null,
                            other => other,
                        };
                    }
                }
                let nested = map.values().any(is_container);
                let result = Value::Object(Object {
                    type_name,
                    fields: map,
                });
                if nested {
                    self.check_depth(&result, e.span)?;
                }
                Ok(result)
            }
            ExprKind::Unary { op, expr } => {
                let v = self.eval_expr(expr)?;
                match (op, v) {
                    (UnaryOp::Not, Value::Bool(b)) => Ok(Value::Bool(!b)),
                    (UnaryOp::Neg, Value::Int(n)) => {
                        n.checked_neg().map(Value::Int).ok_or_else(|| {
                            EvalError::Runtime(Error::runtime("integer overflow", Some(e.span)))
                        })
                    }
                    (UnaryOp::Neg, Value::Float(x)) => Ok(Value::Float(-x)),
                    (_, other) => Err(Error::runtime(
                        format!("invalid operand of type `{}`", other.type_of()),
                        Some(e.span),
                    )
                    .into()),
                }
            }
            ExprKind::Binary { op, lhs, rhs } => match op {
                BinaryOp::And => {
                    if !self.eval_bool(lhs)? {
                        return Ok(Value::Bool(false));
                    }
                    Ok(Value::Bool(self.eval_bool(rhs)?))
                }
                BinaryOp::Or => {
                    if self.eval_bool(lhs)? {
                        return Ok(Value::Bool(true));
                    }
                    Ok(Value::Bool(self.eval_bool(rhs)?))
                }
                _ => {
                    let l = self.eval_expr(lhs)?;
                    let r = self.eval_expr(rhs)?;
                    let result = binary_op(*op, l, r, e.span)?;
                    if let Value::Str(s) = &result {
                        self.check_str_len(s.len(), e.span)?;
                    }
                    Ok(result)
                }
            },
            ExprKind::Assign { op, target, value } => {
                let rhs = self.eval_expr(value)?;
                let new = match compound(*op) {
                    None => rhs,
                    Some(bop) => {
                        let current = self.eval_expr(target)?;
                        binary_op(bop, current, rhs, e.span)?
                    }
                };
                if let Value::Str(s) = &new {
                    self.check_str_len(s.len(), e.span)?;
                }
                if is_container(&new) {
                    self.check_depth(&new, e.span)?;
                }
                let slot = self.place_mut(target, true)?;
                *slot = new.clone();
                Ok(new)
            }
            ExprKind::Ternary {
                cond,
                then,
                otherwise,
            } => {
                if self.eval_bool(cond)? {
                    self.eval_expr(then)
                } else {
                    self.eval_expr(otherwise)
                }
            }
            ExprKind::Path { segments } => {
                let variant = segments.last().map(|s| s.name.clone()).unwrap_or_default();
                if let Some(enum_key) = self.script().info.paths.get(&expr_key(e)) {
                    // Unit variant as a value. A data variant used bare
                    // is a type error (the checker rejects it), so the
                    // empty tuple payload is all this can ever see.
                    return Ok(Value::Enum(
                        enum_key.clone(),
                        variant,
                        Box::new(EnumPayload::Tuple(Vec::new())),
                    ));
                }
                if let Some(key) = self.script().info.item_paths.get(&expr_key(e)) {
                    let key = key.clone();
                    return match self.env.get(&key) {
                        Some(v) => Ok(v.clone()),
                        None => Err(Error::runtime(
                            format!("undefined variable `{key}`"),
                            Some(e.span),
                        )
                        .into()),
                    };
                }
                Err(Error::runtime("unresolved path", Some(e.span)).into())
            }
            ExprKind::Match { scrutinee, arms } => self.eval_match(scrutinee, arms, e.span),
            ExprKind::If(i) => match self.exec_if(i)? {
                Flow::Value(v) => Ok(v),
                Flow::Return(v) => Err(EvalError::EarlyReturn(v)),
                Flow::Normal => Ok(Value::Void),
                Flow::Break | Flow::Continue => Err(Error::runtime(
                    "`break`/`continue` cannot leave an `if` used as a value",
                    Some(e.span),
                )
                .into()),
            },
            ExprKind::Template(pieces) => {
                let mut out = String::new();
                for piece in pieces {
                    match piece {
                        TemplatePiece::Text(t) => out.push_str(t),
                        TemplatePiece::Expr(inner, spec) => {
                            let v = self.eval_expr(inner)?;
                            match spec {
                                None => match &v {
                                    Value::Str(s) => out.push_str(s),
                                    other => out.push_str(&other.to_string()),
                                },
                                Some(spec) => {
                                    let text = match &v {
                                        Value::Str(s) => s.clone(),
                                        other => other.to_string(),
                                    };
                                    // precision: floats get decimal places,
                                    // strings truncate to a character count
                                    let mut text = match spec.precision {
                                        Some(p) => match &v {
                                            Value::Float(x) => format!("{:.*}", p, x),
                                            Value::Str(_) => {
                                                text.chars().take(p).collect::<String>()
                                            }
                                            other => {
                                                return Err(Error::runtime(
                                                    format!(
                                                        "format precision applies to floats and strings, found `{}`",
                                                        other.type_of()
                                                    ),
                                                    Some(e.span),
                                                )
                                                .into());
                                            }
                                        },
                                        None => text,
                                    };
                                    // sign: numbers only; `+` forces the
                                    // sign on positives
                                    if let Some(sign) = spec.sign {
                                        if !matches!(v, Value::Int(_) | Value::Float(_)) {
                                            return Err(Error::runtime(
                                                format!(
                                                    "format sign applies to numbers, found `{}`",
                                                    v.type_of()
                                                ),
                                                Some(e.span),
                                            )
                                            .into());
                                        }
                                        if sign == '+'
                                            && !text.starts_with('-')
                                            && !text.starts_with('+')
                                        {
                                            text = format!("+{text}");
                                        }
                                    }
                                    // padding to `width`, per `align`/`fill`
                                    // (default: left for strings, right for
                                    // everything else, like Rust)
                                    if let Some(width) = spec.width {
                                        let len = text.chars().count();
                                        if len < width {
                                            let pad = width - len;
                                            let align = spec.align.unwrap_or(if matches!(
                                                v,
                                                Value::Str(_)
                                            ) {
                                                '<'
                                            } else {
                                                '>'
                                            });
                                            let left = match align {
                                                '<' => 0,
                                                '^' => pad / 2,
                                                _ => pad,
                                            };
                                            out.extend(
                                                std::iter::repeat(spec.fill).take(left),
                                            );
                                            out.push_str(&text);
                                            out.extend(
                                                std::iter::repeat(spec.fill).take(pad - left),
                                            );
                                        } else {
                                            out.push_str(&text);
                                        }
                                    } else {
                                        out.push_str(&text);
                                    }
                                }
                            }
                        }
                    }
                    self.check_str_len(out.len(), e.span)?;
                }
                Ok(Value::Str(out.into()))
            }
            ExprKind::Decode { from_text, arg, .. } => {
                let script = self.script_arc.clone();
                let Some(ty) = script.info.decode_types.get(&expr_key(e)) else {
                    return Err(Error::runtime(
                        "internal error: missing decode type",
                        Some(e.span),
                    )
                    .into());
                };
                let input = self.eval_expr(arg)?;
                let tree = if *from_text {
                    let Value::Str(text) = &input else {
                        return Err(
                            Error::runtime("deserialize expects a string", Some(e.span)).into()
                        );
                    };
                    match json::parse(text) {
                        Ok(v) => v,
                        Err(err) => {
                            return Ok(Value::Result(Err(Box::new(Value::Str(
                                err.message.into(),
                            )))));
                        }
                    }
                } else {
                    input
                };
                Ok(match json::decode(&tree, ty, &script.info) {
                    Ok(v) => Value::Result(Ok(Box::new(v))),
                    Err(msg) => Value::Result(Err(Box::new(Value::Str(msg.into())))),
                })
            }
            ExprKind::Call { callee, args } => match &callee.kind {
                ExprKind::Ident(name) => self.eval_named_call(e, name, args),
                ExprKind::Path { segments } => self.eval_path_call(e, segments, args),
                ExprKind::Field { target, name } => {
                    self.eval_method_call(e, target, &name.name, args)
                }
                _ => {
                    let callee_v = self.eval_expr(callee)?;
                    let mut argv = Vec::with_capacity(args.len());
                    for a in args {
                        argv.push(self.eval_expr(a)?);
                    }
                    self.call_fn_value(&callee_v, argv, e.span)
                }
            },
            // `defer name(args)`: evaluate the arguments now, capture the
            // call as inert data — never invoked here (the host runs it,
            // if at all).
            ExprKind::Defer { name, args } => {
                let mut argv = Vec::with_capacity(args.len());
                for a in args {
                    argv.push(self.eval_expr(a)?);
                }
                Ok(Value::Deferred {
                    name: self
                        .script()
                        .info
                        .defer_names
                        .get(&expr_key(e))
                        .cloned()
                        .unwrap_or_else(|| name.name.clone()),
                    args: argv,
                })
            }
            // Labels are consumed by call handling before evaluation;
            // reaching one here just evaluates the value.
            ExprKind::NamedArg { expr, .. } => self.eval_expr(expr),
            ExprKind::Construct { kind, arg } => {
                if *kind == crate::ast::CtorKind::None {
                    return Ok(Value::Option(None));
                }
                let arg = arg
                    .as_deref()
                    .expect("ok/err/some constructors carry an argument");
                let v = self.eval_expr(arg)?;
                Ok(match kind {
                    crate::ast::CtorKind::Ok => Value::Result(Ok(Box::new(v))),
                    crate::ast::CtorKind::Err => Value::Result(Err(Box::new(v))),
                    crate::ast::CtorKind::Some => Value::Option(Some(Box::new(v))),
                    crate::ast::CtorKind::None => unreachable!("handled above"),
                })
            }
            ExprKind::Try(inner) => match self.eval_expr(inner) {
                Ok(v) => Ok(Value::Result(Ok(Box::new(v)))),
                // Exceeded limits stay fatal: see `RunCtx::tripped`.
                Err(EvalError::Runtime(e))
                    if self.ctx.tripped.get().is_none() && !self.is_cancelled() =>
                {
                    Ok(Value::Result(Err(Box::new(Value::Str(e.message.into())))))
                }
                Err(other) => Err(other),
            },
            ExprKind::Lambda { params, body } => {
                let sig = self
                    .script()
                    .info
                    .fn_types
                    .get(&expr_key(e))
                    .cloned()
                    .ok_or_else(|| {
                        EvalError::Runtime(Error::runtime(
                            "internal error: missing lambda signature",
                            Some(e.span),
                        ))
                    })?;
                let Type::Function(tys, ret) = sig else {
                    return Err(EvalError::Runtime(Error::runtime(
                        "internal error: lambda signature is not a function type",
                        Some(e.span),
                    )));
                };
                let captured = self.env.snapshot();
                self.charge_captured(&captured, e.span)?;
                let depth = 1 + captured
                    .iter()
                    .map(|(_, v, _)| v.capture_depth())
                    .max()
                    .unwrap_or(0);
                if depth > self.limits.max_closure_depth {
                    return Err(Error::runtime(
                        format!(
                            "closure captures are nested more than {} levels deep",
                            self.limits.max_closure_depth
                        ),
                        Some(e.span),
                    )
                    .into());
                }
                let has_task = captured.iter().any(|(_, v, _)| v.holds_task());
                Ok(Value::Function(Arc::new(Closure {
                    params: params
                        .iter()
                        .zip(tys.iter())
                        .map(|(p, t)| (p.name.name.clone(), t.clone()))
                        .collect(),
                    ret: *ret,
                    body: body.clone(),
                    captured,
                    depth,
                    has_task,
                })))
            }
            ExprKind::Question(inner) => {
                let v = self.eval_inner(inner)?;
                let ret = self.fn_rets.last();
                let ret_text = ret.map(|t| t.to_string()).unwrap_or_default();
                match v {
                    Value::Result(r) => match r {
                        Ok(ok) => Ok(*ok),
                        Err(err) => {
                            if matches!(ret, Some(Type::Result(_, _))) {
                                Err(EvalError::EarlyReturn(Value::Result(Err(err))))
                            } else {
                                Err(Error::runtime(
                                    format!(
                                        "cannot propagate an error from a function returning `{ret_text}`"
                                    ),
                                    Some(e.span),
                                )
                                .into())
                            }
                        }
                    },
                    Value::Option(Some(inner_v)) => Ok(*inner_v),
                    Value::Option(None) | Value::Null => {
                        if matches!(ret, Some(Type::Option(_))) {
                            Err(EvalError::EarlyReturn(Value::Option(None)))
                        } else {
                            Err(Error::runtime(
                                format!(
                                    "cannot propagate none from a function returning `{ret_text}`"
                                ),
                                Some(e.span),
                            )
                            .into())
                        }
                    }
                    other => Err(Error::runtime(
                        format!(
                            "cannot use `?` on `{}`: expected `result<…>` or `option<…>`",
                            other.type_of()
                        ),
                        Some(e.span),
                    )
                    .into()),
                }
            }
            ExprKind::Index { target, index } => {
                // A place chain resolves its base by reference (no
                // container clone). String bases index by value: `s[i]`
                // is a fresh one-character string and is never a place.
                // Place chains are pure reads, so when the base chain
                // ends in a string index (`s[i][j]`) falling through to
                // the value path re-evaluating is safe.
                if is_place(target) {
                    let i = self.eval_expr(index)?;
                    if let Ok(base) = self.place_ref(target) {
                        return Ok(if matches!(base, Value::Str(_)) {
                            str_char_at(base, &i, e.span)?
                        } else {
                            index_ref(base, &i, e.span)?.clone()
                        });
                    }
                    // The base chain may end in a string index
                    // (`s[i][j]`); the value path below handles that.
                    // Place chains are pure reads, so re-evaluating the
                    // target is safe — and the index is reused, never
                    // evaluated twice.
                    let t = self.eval_expr(target)?;
                    if matches!(t, Value::Str(_)) {
                        return Ok(str_char_at(&t, &i, e.span)?);
                    }
                    return Ok(index_ref(&t, &i, e.span)?.clone());
                }
                let t = self.eval_expr(target)?;
                let i = self.eval_expr(index)?;
                if matches!(t, Value::Str(_)) {
                    return Ok(str_char_at(&t, &i, e.span)?);
                }
                Ok(index_ref(&t, &i, e.span)?.clone())
            }
            ExprKind::Slice { target, start, end } => {
                let t = self.eval_expr(target)?;
                let Value::Vec(items) = &t else {
                    return Err(Error::runtime(
                        format!("type `{}` cannot be sliced", t.type_of()),
                        Some(e.span),
                    )
                    .into());
                };
                let len = items.len() as i64;
                let bound = |v: &Option<Box<Expr>>,
                             default: i64,
                             s: &mut Self|
                 -> std::result::Result<i64, EvalError> {
                    match v {
                        None => Ok(default),
                        Some(x) => match s.eval_expr(x)? {
                            Value::Int(n) => Ok(n),
                            other => Err(Error::runtime(
                                format!("a slice bound must be `int`, found `{}`", other.type_of()),
                                Some(x.span),
                            )
                            .into()),
                        },
                    }
                };
                let a = bound(start, 0, self)?;
                let b = bound(end, len, self)?;
                if a < 0 || b < 0 || a > len || b > len {
                    return Err(Error::runtime(
                        format!("slice bounds out of range (length {len})"),
                        Some(e.span),
                    )
                    .into());
                }
                if a > b {
                    return Err(Error::runtime(
                        format!("slice start {a} is greater than end {b}"),
                        Some(e.span),
                    )
                    .into());
                }
                Ok(Value::Vec(items[a as usize..b as usize].to_vec()))
            }
            ExprKind::StructCtor { path, fields } => {
                // `Shape::Rect { w: 2, h: 3 }` — named-style variant
                // construction. The checker recorded the canonical enum
                // key for this span.
                let enum_key = self
                    .script()
                    .info
                    .paths
                    .get(&expr_key(e))
                    .cloned()
                    .unwrap_or_else(|| {
                        path[..path.len().saturating_sub(1)]
                            .iter()
                            .map(|s| s.name.as_str())
                            .collect::<Vec<_>>()
                            .join("::")
                    });
                let variant = path.last().map(|s| s.name.clone()).unwrap_or_default();
                let mut named = Vec::with_capacity(fields.len());
                for f in fields {
                    match f {
                        ObjectField::Field { name, value } => {
                            let v = self.eval_expr(&value)?;
                            named.push((name.name.clone(), v));
                        }
                        ObjectField::Spread(_) => {
                            return Err(Error::runtime(
                                "variant construction does not take `..base`",
                                Some(e.span),
                            )
                            .into());
                        }
                    }
                }
                Ok(Value::Enum(
                    enum_key,
                    variant,
                    Box::new(EnumPayload::Named(named)),
                ))
            }
            ExprKind::Field { target, name } => {
                if is_place(e) {
                    return Ok(self.place_ref(e)?.clone());
                }
                let t = self.eval_expr(target)?;
                Ok(field_ref(&t, &name.name, e.span)?.clone())
            }
        }
    }

    // ---- places (assignable locations) -------------------------------------------

    /// Read-only access to a variable / field / index chain without cloning
    /// the containers along the way.
    fn place_ref(&mut self, expr: &Expr) -> std::result::Result<&Value, EvalError> {
        match &expr.kind {
            ExprKind::Ident(name) => self.env_get(name, expr.span).ok_or_else(|| {
                EvalError::Runtime(Error::runtime(
                    format!("undefined variable `{name}`"),
                    Some(expr.span),
                ))
            }),
            ExprKind::Field { target, name } => {
                let base = self.place_ref(target)?;
                field_ref(base, &name.name, expr.span).map_err(EvalError::from)
            }
            ExprKind::Index { target, index } => {
                let idx = self.eval_expr(index)?;
                let base = self.place_ref(target)?;
                index_ref(base, &idx, expr.span).map_err(EvalError::from)
            }
            _ => Err(Error::runtime("expression is not a place", Some(expr.span)).into()),
        }
    }

    /// Mutable access to a variable / field / index chain. With `create`,
    /// the *last* segment may be a new key of a dynamic json object (plain
    /// assignment); intermediate segments must already exist.
    fn place_mut(
        &mut self,
        expr: &Expr,
        create: bool,
    ) -> std::result::Result<&mut Value, EvalError> {
        let max_len = self.limits.max_collection_len;
        match &expr.kind {
            ExprKind::Ident(name) => match self.env_get_mut(name, expr.span) {
                Some(b) if b.mutable => Ok(&mut b.value),
                Some(_) => Err(Error::runtime(
                    format!("cannot modify constant `{name}`"),
                    Some(expr.span),
                )
                .into()),
                None => Err(Error::runtime(
                    format!("undefined variable `{name}`"),
                    Some(expr.span),
                )
                .into()),
            },
            ExprKind::Field { target, name } => {
                let span = expr.span;
                let base = self.place_mut(target, false)?;
                match base {
                    Value::Object(obj) => object_slot_mut(obj, &name.name, create, max_len, span)
                        .map_err(EvalError::from),
                    // Positional assignment on a tuple: `pair.0 = x`.
                    Value::Tuple(items) => match name.name.parse::<usize>() {
                        Ok(i) if i < items.len() => Ok(&mut items[i]),
                        Ok(i) => Err(Error::runtime(
                            format!(
                                "index {i} out of range (tuple has {} element(s))",
                                items.len()
                            ),
                            Some(span),
                        )
                        .into()),
                        Err(_) => Err(Error::runtime(
                            format!("cannot assign field `{}` on a tuple", name.name),
                            Some(span),
                        )
                        .into()),
                    },
                    other => Err(Error::runtime(
                        format!(
                            "cannot access field `{}` on `{}`",
                            name.name,
                            other.type_of()
                        ),
                        Some(span),
                    )
                    .into()),
                }
            }
            ExprKind::Index { target, index } => {
                let span = expr.span;
                let idx = self.eval_expr(index)?;
                let base = self.place_mut(target, false)?;
                match (base, idx) {
                    (Value::Object(obj), Value::Str(key)) => {
                        object_slot_mut(obj, &key, create, max_len, span).map_err(EvalError::from)
                    }
                    (Value::Vec(items) | Value::Tuple(items), Value::Int(i)) => {
                        let len = items.len();
                        if i < 0 || (i as usize) >= len {
                            Err(Error::runtime(
                                format!("index {i} out of range (length {len})"),
                                Some(span),
                            )
                            .into())
                        } else {
                            Ok(&mut items[i as usize])
                        }
                    }
                    (Value::Str(_), _) => Err(Error::runtime(
                        "cannot assign through a string index (strings are immutable)",
                        Some(span),
                    )
                    .into()),
                    _ => Err(Error::runtime("invalid index operation", Some(span)).into()),
                }
            }
            _ => Err(Error::runtime("expression is not assignable", Some(expr.span)).into()),
        }
    }

    // ---- calls ---------------------------------------------------------------------

    /// `thread::spawn(closure)` / `thread::sleep_ms(ms)` and
    /// qualified module calls `mod::f(args)`.
    fn eval_path_call(
        &mut self,
        e: &Expr,
        segments: &[Ident],
        args: &[Expr],
    ) -> std::result::Result<Value, EvalError> {
        let mut values = Vec::with_capacity(args.len());
        for a in args {
            values.push(self.eval_expr(a)?);
        }
        // Enum variant constructor (`Shape::Circle(1.5)`): the checker
        // recorded the canonical enum key for this call's span.
        if let Some(enum_key) = self.script().info.paths.get(&expr_key(e)).cloned() {
            let variant = segments.last().map(|s| s.name.clone()).unwrap_or_default();
            return Ok(Value::Enum(
                enum_key,
                variant,
                Box::new(EnumPayload::Tuple(values)),
            ));
        }
        if segments.len() == 2 && segments[0].name == "thread" {
            return match segments[1].name.as_str() {
                "spawn" => self.spawn_task(values, e.span),
                "sleep_ms" => self.sleep_ms(&values, e.span),
                other => Err(Error::runtime(
                    format!("unknown thread function `{other}`"),
                    Some(e.span),
                )
                .into()),
            };
        }
        let display = segments
            .iter()
            .map(|s| s.name.as_str())
            .collect::<Vec<_>>()
            .join("::");
        if segments.len() >= 2 {
            let module = self.script().program.modules.get(e.span.file as usize);
            if let Some(prefix) = module.and_then(|m| m.bindings.get(&segments[0].name)) {
                let rest = segments[1..]
                    .iter()
                    .map(|s| s.name.as_str())
                    .collect::<Vec<_>>()
                    .join("::");
                let key = format!("{prefix}::{rest}");
                if segments.len() == 2 {
                    if let Some(f) = self.env.get(&key).cloned() {
                        match f {
                            Value::Function(_) | Value::Js(_) => {
                                return self.call_fn_value(&f, values, e.span);
                            }
                            _ => {}
                        }
                    }
                }
                if let Some(decl) = self.fns.get(&key).cloned() {
                    return self.call_aligned(e, decl, values);
                }
            } else if let Some(decl) = self
                .fn_key(&display, e.span)
                .and_then(|k| self.fns.get(k).cloned())
            {
                // `Point::len(p)`: a method called like a plain function.
                return self.call_aligned(e, decl, values);
            }
        }
        Err(Error::runtime(format!("unknown function `{display}`"), Some(e.span)).into())
    }

    /// Call a script function with the source-order argument values,
    /// honouring the checker's named-argument binding for this call.
    fn call_aligned(
        &mut self,
        e: &Expr,
        decl: Arc<FnDecl>,
        values: Vec<Value>,
    ) -> std::result::Result<Value, EvalError> {
        let aligned = match self.script().info.call_orders.get(&expr_key(e)) {
            Some(order) => order
                .iter()
                .map(|slot| slot.and_then(|ai| values.get(ai).cloned()))
                .collect::<Vec<_>>(),
            None => values.into_iter().map(Some).collect(),
        };
        self.call_user_aligned(&decl, aligned, Some(e.span))
    }

    /// `spawn(closure)`: run the closure on a new thread and return
    /// its `task` handle. The closure's captured snapshot is the
    /// task's whole world — no script data is shared by reference.
    fn spawn_task(
        &mut self,
        values: Vec<Value>,
        span: Span,
    ) -> std::result::Result<Value, EvalError> {
        match values.into_iter().next() {
            Some(Value::Function(closure)) => self.spawn_closure(closure, span),
            _ => Err(Error::runtime("`spawn` expects a closure", Some(span)).into()),
        }
    }

    fn spawn_closure(
        &mut self,
        closure: Arc<Closure>,
        span: Span,
    ) -> std::result::Result<Value, EvalError> {
        let max = self.limits.max_threads;
        let prev = self
            .ctx
            .active_threads
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if prev >= max {
            self.ctx
                .active_threads
                .fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
            return Err(Error::runtime(
                format!("thread limit exceeded ({max} concurrent tasks)"),
                Some(span),
            )
            .into());
        }
        let inner = Arc::new(TaskInner::child_of(
            closure.ret.clone(),
            span,
            self.task.clone(),
        ));
        self.tasks.push(inner.clone());
        let ctx = self.ctx.clone();
        let limits = self.limits;
        let host = ctx.host.clone();
        let script = ctx.script.clone();
        let print = ctx.print.clone();
        let write = ctx.write.clone();
        let flush = ctx.flush.clone();
        let task_inner = inner.clone();
        let spawned = std::thread::Builder::new()
            .name("ntek-task".to_string())
            .stack_size(RECOMMENDED_STACK_BYTES)
            .spawn(move || {
                let _guard = TaskGuard {
                    task: task_inner.clone(),
                    ctx: ctx.clone(),
                };
                let mut child = Interpreter::new(
                    &host,
                    print.clone(),
                    write.clone(),
                    flush.clone(),
                    script,
                    limits,
                );
                child.ctx = ctx.clone();
                child.task = Some(task_inner.clone());
                let body_result = child.call_closure_task(&closure, Vec::new(), span);
                let sub = child.finish_and_refresh();
                child.flush_globals();
                let result = match (body_result, sub) {
                    (Ok(v), Ok(())) => Ok(v),
                    (Ok(_), Err(e)) => Err(e.message),
                    (Err(EvalError::EarlyReturn(v)), Ok(())) => Ok(v),
                    (Err(EvalError::EarlyReturn(_)), Err(e)) => Err(e.message),
                    (Err(EvalError::Runtime(e)), _) => Err(e.message),
                };
                // Hand unused steps back to the shared budget.
                if child.limits.max_steps.is_some() {
                    ctx.steps
                        .fetch_sub(child.slice, std::sync::atomic::Ordering::Relaxed);
                }
                // A handle stored in a task's own slot would be an `Arc` cycle.
                let result = match result {
                    Ok(v) if v.holds_task() => {
                        Err("a task cannot return a task handle".to_string())
                    }
                    other => other,
                };
                task_inner.complete(result);
            });
        if let Err(e) = spawned {
            self.ctx
                .active_threads
                .fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
            inner.complete(Err(format!("failed to spawn thread: {e}")));
            return Err(Error::runtime(format!("failed to spawn thread: {e}"), Some(span)).into());
        }
        Ok(Value::Task(inner))
    }

    /// Seed `@global` bindings from the store snapshot only (no
    /// initializer evaluation — a worker thread must not run
    /// top-level initializers). Missing names are filled by the
    /// closure's captured snapshot in `call_closure_task`.
    fn seed_globals_snapshot(&mut self) {
        let Some(store) = self.ctx.globals.clone() else {
            return;
        };
        for (name, _, _, expected) in self.global_decls() {
            let stored = {
                let map = lock_globals(&store);
                map.get(&name).cloned()
            };
            if let Some((value, _)) = stored {
                if self.env.get(&name).is_some() {
                    continue; // a captured (fresher) binding wins
                }
                let value = match (&expected, &value) {
                    (Some(Type::Float), Value::Int(n)) => Value::Float(*n as f64),
                    _ => value,
                };
                self.env.declare_global(&name, value, true);
            }
        }
    }

    /// Execute a spawned closure on this (dedicated worker)
    /// interpreter without the environment swap `call_closure`
    /// performs for ordinary calls, so `@global` mutations persist
    /// in `env` for `flush_globals` to write back.
    fn call_closure_task(
        &mut self,
        closure: &Closure,
        args: Vec<Value>,
        span: Span,
    ) -> std::result::Result<Value, EvalError> {
        if args.len() != closure.params.len() {
            return Err(Error::runtime(
                format!(
                    "function expects {} argument(s), got {}",
                    closure.params.len(),
                    args.len()
                ),
                Some(span),
            )
            .into());
        }
        if self.depth >= self.limits.max_call_depth {
            return Err(Error::runtime(
                format!(
                    "call stack overflow (more than {} nested calls)",
                    self.limits.max_call_depth
                ),
                Some(span),
            )
            .into());
        }
        self.charge_captured(&closure.captured, span)?;
        for (name, value, mutable) in &closure.captured {
            self.env.declare(name, value.clone(), *mutable);
        }
        // Fill any `@global` the capture missed (e.g. declared in
        // another module) from the engine store snapshot.
        self.seed_globals_snapshot();
        self.env.enter_frame();
        for ((name, _), v) in closure.params.iter().zip(args) {
            self.env.declare(name, v, true);
        }
        self.depth += 1;
        self.fn_rets.push(closure.ret.clone());
        let result = match &closure.body {
            LambdaBody::Expr(inner) => self.eval_expr(inner),
            LambdaBody::Block(block) => match self.exec_block(block) {
                Ok(Flow::Return(v)) => Ok(v),
                Ok(Flow::Value(v)) if closure.ret != Type::Void => Ok(v),
                Ok(_) => Ok(Value::Void),
                Err(e) => Err(e),
            },
        };
        self.fn_rets.pop();
        self.depth -= 1;
        self.env.exit_frame();
        match result {
            Err(EvalError::EarlyReturn(v)) => Ok(v),
            other => other,
        }
    }

    /// `sleep_ms(ms)`: sleep in short slices so host cancellation
    /// (`abort`) and the wall-clock limit interrupt promptly.
    /// Negative values clamp to zero, like the IO host function
    /// this replaces.
    fn sleep_ms(&self, values: &[Value], span: Span) -> std::result::Result<Value, EvalError> {
        let ms = match values.first() {
            Some(Value::Int(n)) => *n,
            _ => {
                return Err(Error::runtime(
                    "`sleep_ms` expects an int millisecond count",
                    Some(span),
                )
                .into());
            }
        };
        let mut remaining = std::time::Duration::from_millis(ms.max(0) as u64);
        let slice = std::time::Duration::from_millis(10);
        while remaining > std::time::Duration::ZERO {
            self.check_interrupts(span)?;
            let step = remaining.min(slice);
            std::thread::sleep(step);
            remaining -= step;
        }
        Ok(Value::Void)
    }

    fn eval_named_call(
        &mut self,
        e: &Expr,
        name: &str,
        args: &[Expr],
    ) -> std::result::Result<Value, EvalError> {
        let mut values = Vec::with_capacity(args.len());
        for a in args {
            values.push(self.eval_expr(a)?);
        }

        let overridden = SOFT_BUILTINS.contains(&name)
            && (self.fn_key(name, e.span).is_some() || self.host.get(name).is_some());

        // A closure stored in a variable shadows functions/host fns of
        // the same name in call position (lexical binding wins).
        if let Some(f) = self.env_get(name, e.span).cloned() {
            match f {
                Value::Function(_) => return self.call_fn_value(&f, values, e.span),
                Value::Js(def) => return self.bind_js_call(&def, values, e.span),
                _ => {}
            }
        }

        match name {
            "abs" | "min" | "max" | "floor" | "ceil" | "round" | "sqrt" | "pow" | "sin" | "cos"
            | "atan2"
                if !overridden =>
            {
                return stdlib::math(name, &values, e.span, &self.limits).map_err(EvalError::from);
            }
            "map" | "filter" | "fold" | "sort_by" if !overridden => {
                return self.eval_higher_order(name, values, e.span);
            }
            "spawn" if !overridden => {
                return self.spawn_task(values, e.span);
            }
            "sleep_ms" if !overridden => {
                return self.sleep_ms(&values, e.span);
            }
            "rand" if !overridden => {
                return Ok(Value::Float(stdlib::rand_float()));
            }
            "rand_int" if !overridden => {
                return match values.first() {
                    Some(Value::Int(n)) if *n > 0 => Ok(Value::Int(stdlib::rand_int_below(*n))),
                    Some(Value::Int(n)) => Err(Error::runtime(
                        format!("`rand_int` expects a positive max, found {n}"),
                        Some(e.span),
                    )
                    .into()),
                    _ => Err(Error::runtime("`rand_int` expects an int max", Some(e.span)).into()),
                };
            }
            "rand_range" if !overridden => {
                return match (values.first(), values.get(1)) {
                    (Some(Value::Int(a)), Some(Value::Int(b))) => {
                        match stdlib::rand_range(*a, *b) {
                            Some(n) => Ok(Value::Int(n)),
                            None => Err(Error::runtime(
                                format!("`rand_range` needs min < max, got {a}..{b}"),
                                Some(e.span),
                            )
                            .into()),
                        }
                    }
                    _ => Err(Error::runtime("`rand_range` expects two ints", Some(e.span)).into()),
                };
            }
            "rand_float" if !overridden => {
                let as_f = |v: Option<&Value>| match v {
                    Some(Value::Int(n)) => Some(*n as f64),
                    Some(Value::Float(x)) => Some(*x),
                    _ => None,
                };
                return match (as_f(values.first()), as_f(values.get(1))) {
                    (Some(a), Some(b)) => match stdlib::rand_float_range(a, b) {
                        Some(x) => Ok(Value::Float(x)),
                        None => Err(Error::runtime(
                            format!("`rand_float` needs min < max, got {a}..{b}"),
                            Some(e.span),
                        )
                        .into()),
                    },
                    _ => {
                        Err(Error::runtime("`rand_float` expects two numbers", Some(e.span)).into())
                    }
                };
            }
            "base64_encode" | "base64_decode" | "hex_encode" | "hex_decode" | "utf8_bytes"
            | "utf8_from_bytes"
                if !overridden =>
            {
                if name == "utf8_bytes" {
                    if let Some(Value::Str(s)) = values.first() {
                        let max = self.limits.max_collection_len;
                        if s.len() > max {
                            return Err(Error::runtime(
                                format!("`utf8_bytes` would make more than {max} items"),
                                Some(e.span),
                            )
                            .into());
                        }
                    }
                }
                let out = stdlib::encoding(name, &values, e.span)?;
                if let Value::Str(s) = &out {
                    self.check_str_len(s.len(), e.span)?;
                }
                return Ok(out);
            }
            "str" => {
                return stdlib::math("str", &values, e.span, &self.limits).map_err(EvalError::from);
            }
            "write" => {
                // String literals with `{}` placeholders were already turned
                // into one template string by the parser.
                let Some(value) = values.into_iter().next() else {
                    return Err(Error::runtime("write expects a value", Some(e.span)).into());
                };
                let line = match value {
                    Value::Str(text) => text,
                    other => other.to_string().into(),
                };
                let writed = self
                    .ctx
                    .output_bytes
                    .fetch_add(line.len() + 1, std::sync::atomic::Ordering::Relaxed)
                    + line.len()
                    + 1;
                if writed > self.limits.max_output_bytes {
                    return Err(Error::runtime(
                        format!(
                            "script writed more than {} bytes",
                            self.limits.max_output_bytes
                        ),
                        Some(e.span),
                    )
                    .into());
                }
                (self.write)(&line);
                return Ok(Value::Void);
            }
            "flush" => {
                // Call the engine's flush closure (default: flush
                // stdout) so buffered `write` text appears now. The
                // clone keeps the borrow short; `_ = ..clone()` alone
                // would drop it uncalled.
                let f = self.flush.clone();
                f();
                return Ok(Value::Void);
            }
            "print" => {
                // String literals with `{}` placeholders were already turned
                // into one template string by the parser.
                let Some(value) = values.into_iter().next() else {
                    return Err(Error::runtime("print expects a value", Some(e.span)).into());
                };
                let line = match value {
                    Value::Str(text) => text,
                    other => other.to_string().into(),
                };
                let printed = self
                    .ctx
                    .output_bytes
                    .fetch_add(line.len() + 1, std::sync::atomic::Ordering::Relaxed)
                    + line.len()
                    + 1;
                if printed > self.limits.max_output_bytes {
                    return Err(Error::runtime(
                        format!(
                            "script printed more than {} bytes",
                            self.limits.max_output_bytes
                        ),
                        Some(e.span),
                    )
                    .into());
                }
                (self.print)(&line);
                return Ok(Value::Void);
            }
            "typeof" => {
                return match values.first() {
                    Some(v) => Ok(Value::Type(v.type_of())),
                    None => Err(Error::runtime("typeof expects an argument", Some(e.span)).into()),
                };
            }
            "ord" => {
                return match values.first() {
                    Some(Value::Str(s)) => {
                        let mut it = s.chars();
                        match (it.next(), it.next()) {
                            (Some(c), None) => Ok(Value::Int(c as i64)),
                            _ => Err(Error::runtime(
                                "`ord` expects exactly one character",
                                Some(e.span),
                            )
                            .into()),
                        }
                    }
                    _ => Err(Error::runtime("`ord` expects a string", Some(e.span)).into()),
                };
            }
            "chr" => {
                return match values.first() {
                    Some(Value::Int(n)) => {
                        Ok(match u32::try_from(*n).ok().and_then(char::from_u32) {
                            Some(c) => {
                                Value::Option(Some(Box::new(Value::Str(c.to_string().into()))))
                            }
                            None => Value::Option(None),
                        })
                    }
                    _ => Err(Error::runtime("`chr` expects an int", Some(e.span)).into()),
                };
            }
            "json_parse" => {
                return match values.first() {
                    Some(Value::Str(text)) => Ok(match json::parse(text) {
                        Ok(v) => Value::Result(Ok(Box::new(v))),
                        Err(err) => Value::Result(Err(Box::new(Value::Str(err.message.into())))),
                    }),
                    _ => Err(Error::runtime("json_parse expects a string", Some(e.span)).into()),
                };
            }
            "serialize" | "serialize_pretty" => {
                return match values.first() {
                    Some(Value::Js(v)) => {
                        let text = v
                            .render()
                            .map_err(|msg| Error::runtime(msg, Some(e.span)))?;
                        self.check_str_len(text.len(), e.span)?;
                        Ok(Value::Str(text.into()))
                    }
                    Some(v) => {
                        let text = if name == "serialize" {
                            json::stringify(v)
                        } else {
                            json::stringify_pretty(v)
                        };
                        let text = text.map_err(|err| at(err, e.span))?;
                        self.check_str_len(text.len(), e.span)?;
                        Ok(Value::Str(text.into()))
                    }
                    None => Err(Error::runtime("serialize expects a value", Some(e.span)).into()),
                };
            }
            "int" => {
                return to_int(values.into_iter().next(), e.span).map_err(EvalError::from);
            }
            "float" => {
                return match values.into_iter().next() {
                    Some(Value::Int(n)) => Ok(Value::Float(n as f64)),
                    Some(Value::Float(x)) => Ok(Value::Float(x)),
                    _ => Err(Error::runtime("float expects a number", Some(e.span)).into()),
                };
            }
            _ => {}
        }

        if let Some(decl) = self
            .fn_key(name, e.span)
            .and_then(|k| self.fns.get(k).cloned())
        {
            // Named-argument calls carry a checker-recorded binding
            // (parameter index -> source argument index); reorder the
            // source-order values into parameter order, leaving
            // unbound slots for default filling in run_fn_inner.
            let aligned = match self.script().info.call_orders.get(&expr_key(e)) {
                Some(order) => order
                    .iter()
                    .map(|slot| slot.and_then(|ai| values.get(ai).cloned()))
                    .collect::<Vec<_>>(),
                None => values.into_iter().map(Some).collect(),
            };
            return self.call_user_aligned(&decl, aligned, Some(e.span));
        }
        let host: &'a HostRegistry = self.host;
        if let Some(f) = host.get(name) {
            let f = f.clone();
            let span = e.span;
            // Callback host functions may call script closures: the
            // context's `call` re-enters this interpreter (so limits,
            // abort and `@global` still apply). Plain functions just
            // ignore it.
            let state = self.ctx.state.clone();
            let mut call =
                |callee: &Value, args: Vec<Value>| self.call_fn_value_from_host(callee, args, span);
            let mut ctx = HostCtx::new(&mut call, span, state);
            return f
                .call_with_ctx(&mut ctx, &values)
                .map_err(|err| EvalError::Runtime(at(err, span)));
        }
        Err(Error::runtime(format!("unknown function `{name}`"), Some(e.span)).into())
    }

    /// Call a script function value on behalf of a host callback,
    /// converting the internal early-return channel to its value.
    pub(crate) fn call_fn_value_from_host(
        &mut self,
        f: &Value,
        args: Vec<Value>,
        span: Span,
    ) -> Result<Value> {
        runtime_value(self.call_fn_value(f, args, span))
    }

    // ---- match ------------------------------------------------------------------

    /// Evaluate the scrutinee and find the first arm whose pattern matches.
    fn select_arm<'m>(
        &mut self,
        scrutinee: &Expr,
        arms: &'m [MatchArm],
        span: Span,
    ) -> std::result::Result<(&'m MatchArm, Vec<Binding>), EvalError> {
        let value = self.eval_expr(scrutinee)?;
        for arm in arms {
            let mut binds: Vec<(String, Value)> = Vec::new();
            if self.match_pat(&arm.pattern, &value, &mut binds) {
                let bytes = binds
                    .iter()
                    .fold(0usize, |n, (_, v)| n.saturating_add(v.heap_bytes()));
                self.charge(bytes, span)?;
                let bindings = binds.into_iter().map(|(n, v)| (n, v, false)).collect();
                return Ok((arm, bindings));
            }
        }
        Err(Error::runtime("no arm of the `match` matched the value", Some(span)).into())
    }

    fn exec_match(
        &mut self,
        scrutinee: &Expr,
        arms: &[MatchArm],
        span: Span,
    ) -> std::result::Result<Flow, EvalError> {
        let (arm, bindings) = self.select_arm(scrutinee, arms, span)?;
        match &arm.body {
            ArmBody::Block(b) => self.exec_block_with(b, bindings),
            ArmBody::Expr(body) => {
                self.env.push_scope();
                for (name, value, mutable) in bindings {
                    self.env.declare(&name, value, mutable);
                }
                let result = self.eval_expr(body);
                self.env.pop_scope();
                result.map(Flow::Value)
            }
        }
    }

    fn eval_match(
        &mut self,
        scrutinee: &Expr,
        arms: &[MatchArm],
        span: Span,
    ) -> std::result::Result<Value, EvalError> {
        let (arm, bindings) = self.select_arm(scrutinee, arms, span)?;
        match &arm.body {
            ArmBody::Expr(body) => {
                self.env.push_scope();
                for (name, value, mutable) in bindings {
                    self.env.declare(&name, value, mutable);
                }
                let result = self.eval_expr(body);
                self.env.pop_scope();
                result
            }
            // A block arm's tail is the arm's value; `return` inside it
            // leaves the enclosing function (carried as EarlyReturn),
            // like any other early return during expression evaluation.
            ArmBody::Block(b) => match self.exec_block_with(b, bindings)? {
                Flow::Value(v) => Ok(v),
                Flow::Return(v) => Err(EvalError::EarlyReturn(v)),
                Flow::Normal => Ok(Value::Void),
                Flow::Break | Flow::Continue => Err(Error::runtime(
                    "`break`/`continue` cannot leave a `match` used as a value",
                    Some(arm.span),
                )
                .into()),
            },
        }
    }

    fn match_pat(&self, pat: &Pat, v: &Value, binds: &mut Vec<(String, Value)>) -> bool {
        match (&pat.kind, v) {
            (PatKind::Wildcard, _) => true,
            (PatKind::Ident(name), v) => {
                if self
                    .script()
                    .info
                    .variant_patterns
                    .contains(&(pat.span.start, pat.span.end))
                {
                    matches!(v, Value::Enum(_, variant, _) if variant == name)
                } else {
                    binds.push((name.clone(), v.clone()));
                    true
                }
            }
            (
                PatKind::Variant {
                    segments,
                    args,
                    named,
                    rest,
                },
                Value::Enum(en, vn, payload),
            ) => {
                let variant = segments.last().map(|s| s.as_str()).unwrap_or("");
                let canonical = self
                    .script()
                    .info
                    .paths
                    .get(&(pat.span.start, pat.span.end))
                    .cloned()
                    .unwrap_or_else(|| segments.join("::"));
                if en != &canonical || vn != variant {
                    return false;
                }
                if args.is_empty() && named.is_empty() && !rest {
                    // Bare variant pattern: a data variant's payload is
                    // ignored (the checker allows it).
                    return true;
                }
                if !named.is_empty() || *rest {
                    let EnumPayload::Named(fields) = &**payload else {
                        return false;
                    };
                    for (fname, rename) in named {
                        let Some(v) = fields.iter().find(|(n, _)| n == fname).map(|(_, v)| v)
                        else {
                            return false;
                        };
                        let bname = rename.clone().unwrap_or_else(|| fname.clone());
                        binds.push((bname, v.clone()));
                    }
                    return true;
                }
                let EnumPayload::Tuple(items) = &**payload else {
                    return false;
                };
                items.len() == args.len()
                    && args
                        .iter()
                        .zip(items.iter())
                        .all(|(p, v)| self.match_pat(p, v, binds))
            }
            (PatKind::Int(a), Value::Int(b)) => a == b,
            (PatKind::Str(a), Value::Str(b)) => a == b,
            (PatKind::Bool(a), Value::Bool(b)) => a == b,
            (PatKind::None, Value::Option(None)) => true,
            (PatKind::Some(p), Value::Option(Some(b))) => self.match_pat(p, b, binds),
            (PatKind::Ok(p), Value::Result(Ok(b))) => self.match_pat(p, b, binds),
            (PatKind::Err(p), Value::Result(Err(b))) => self.match_pat(p, b, binds),
            (PatKind::Tuple(pats), Value::Tuple(items) | Value::Vec(items))
                if pats.len() == items.len() =>
            {
                pats.iter()
                    .zip(items.iter())
                    .all(|(p, v)| self.match_pat(p, v, binds))
            }
            (PatKind::Or(alts), v) => alts.iter().any(|alt| self.match_pat(alt, v, binds)),
            _ => false,
        }
    }

    /// An owned copy of a method receiver, charged like any other copy.
    fn receiver(&mut self, target: &Expr) -> std::result::Result<Value, EvalError> {
        if !is_place(target) {
            return self.eval_expr(target);
        }
        let value = self.place_ref(target)?.clone();
        self.charge(value.heap_bytes(), target.span)?;
        Ok(value)
    }

    fn eval_method_call(
        &mut self,
        e: &Expr,
        target: &Expr,
        name: &str,
        args: &[Expr],
    ) -> std::result::Result<Value, EvalError> {
        let mut values = Vec::with_capacity(args.len());
        for a in args {
            values.push(self.eval_expr(a)?);
        }
        let limits = self.limits;
        // A call the checker resolved to a schema method (`fn Point::len`):
        // the receiver becomes the first argument. Values are copies, so a
        // method cannot mutate the caller's receiver in place.
        if let Some(key) = self.script().info.method_calls.get(&expr_key(e)).cloned() {
            let recv = self.receiver(target)?;
            let Some(decl) = self.fns.get(&key).cloned() else {
                return Err(
                    Error::runtime(format!("no function named `{key}`"), Some(e.span)).into(),
                );
            };
            let mut argv = Vec::with_capacity(values.len() + 1);
            argv.push(Some(recv));
            argv.extend(values.into_iter().map(Some));
            return self.call_user_aligned(&decl, argv, Some(e.span));
        }
        // `task.join()` waits for the worker and yields its
        // `result<T, str>`; anything the task flushed to `@global`
        // becomes visible here (see `refresh_globals`).
        if name == "join_timeout" || name == "cancel" {
            return self.task_method(e, target, name, &values);
        }
        if name == "join" {
            // `vec.join(sep)` shares the name: evaluate the
            // receiver once, dispatch on what it actually is.
            let recv = self.receiver(target)?;
            if let Value::Task(t) = recv {
                let result = self.await_task(&t, e.span)?;
                t.mark_joined();
                self.refresh_globals();
                return Ok(Value::Result(match result {
                    Ok(v) => Ok(Box::new(v)),
                    Err(msg) => Err(Box::new(Value::Str(msg.into()))),
                }));
            }
            let result = stdlib::call_method(name, &recv, &values, e.span, &limits);
            self.drain_work(e.span)?;
            return result.map_err(EvalError::from);
        }
        // `unwrap_or(fallback)` on an option or result: the inner value,
        // or the fallback when it is `none` / `err`. The fallback was
        // evaluated with the arguments, like any argument.
        if name == "unwrap_or" {
            let recv = self.receiver(target)?;
            let fallback = values.into_iter().next().unwrap_or(Value::Void);
            return match recv {
                Value::Option(Some(v)) | Value::Result(Ok(v)) => Ok(*v),
                Value::Option(None) | Value::Result(Err(_)) => Ok(fallback),
                other => Err(Error::runtime(
                    format!(
                        "`unwrap_or` expects an option or result, got `{}`",
                        other.type_of()
                    ),
                    Some(e.span),
                )
                .into()),
            };
        }
        match name {
            // Chainable higher-order methods: the free map/filter/fold/
            // sort_by with the receiver as first argument.
            "map" | "filter" | "fold" | "sort_by" => {
                let recv = self.receiver(target)?;
                if !matches!(recv, Value::Vec(_)) {
                    return Err(Error::runtime(
                        format!("`{name}` expects a vector, got `{}`", recv.type_of()),
                        Some(e.span),
                    )
                    .into());
                }
                let mut all = vec![recv];
                all.extend(values);
                return self.eval_higher_order(name, all, e.span);
            }
            // Methods that change the receiver (see `stdlib::mutate`).
            "push" | "pop" | "insert" | "remove" | "reverse" | "sort" | "extend" | "clear"
            | "shuffle" => {
                for v in &values {
                    if is_container(v) {
                        self.check_depth(v, e.span)?;
                    }
                }
                let place = self.place_mut(target, false)?;
                stdlib::mutate(name, place, values, e.span, &limits).map_err(EvalError::from)
            }
            // Everything else only reads (see `stdlib::call_method`).
            _ => {
                let result = if is_place(target) {
                    let recv = self.place_ref(target)?;
                    stdlib::call_method(name, recv, &values, e.span, &limits)
                } else {
                    let recv = self.eval_expr(target)?;
                    stdlib::call_method(name, &recv, &values, e.span, &limits)
                };
                self.drain_work(e.span)?;
                result.map_err(EvalError::from)
            }
        }
    }

    /// Call a closure value (from a lambda literal or a variable holding
    /// one). Captures are by value: the body runs on a fresh environment
    /// seeded with the snapshot taken at creation, so later mutation of
    /// the captured variables does not leak in (or out).
    fn call_closure(
        &mut self,
        closure: &Closure,
        args: Vec<Value>,
        span: Span,
    ) -> std::result::Result<Value, EvalError> {
        if args.len() != closure.params.len() {
            return Err(Error::runtime(
                format!(
                    "function expects {} argument(s), got {}",
                    closure.params.len(),
                    args.len()
                ),
                Some(span),
            )
            .into());
        }
        for (v, (_, ty)) in args.iter().zip(&closure.params) {
            if !value_conforms(v, ty) {
                return Err(Error::runtime(
                    format!("argument must be `{ty}`, got `{}`", v.type_of()),
                    Some(span),
                )
                .into());
            }
        }
        if self.depth >= self.limits.max_call_depth {
            return Err(Error::runtime(
                format!(
                    "call stack overflow (more than {} nested calls)",
                    self.limits.max_call_depth
                ),
                Some(span),
            )
            .into());
        }
        self.charge_captured(&closure.captured, span)?;
        let saved = std::mem::replace(&mut self.env, Env::new());
        for (name, value, mutable) in &closure.captured {
            self.env.declare(name, value.clone(), *mutable);
        }
        self.env.enter_frame();
        for ((name, _), v) in closure.params.iter().zip(args) {
            self.env.declare(name, v, true);
        }
        self.depth += 1;
        self.fn_rets.push(closure.ret.clone());
        let result = match &closure.body {
            LambdaBody::Expr(inner) => self.eval_expr(inner),
            LambdaBody::Block(block) => match self.exec_block(block) {
                Ok(Flow::Return(v)) => Ok(v),
                Ok(Flow::Value(v)) if closure.ret != Type::Void => Ok(v),
                Ok(_) => Ok(Value::Void),
                Err(e) => Err(e),
            },
        };
        self.fn_rets.pop();
        self.depth -= 1;
        self.env = saved;
        match result {
            Err(EvalError::EarlyReturn(v)) => Ok(v),
            Err(EvalError::Runtime(mut error)) => {
                self.add_frame(&mut error, "<closure>", Some(span));
                Err(EvalError::Runtime(error))
            }
            other => other,
        }
    }

    fn call_fn_value(
        &mut self,
        f: &Value,
        args: Vec<Value>,
        span: Span,
    ) -> std::result::Result<Value, EvalError> {
        match f {
            Value::Function(closure) => self.call_closure(closure, args, span),
            Value::Js(def) => self.bind_js_call(def, args, span),
            other => Err(Error::runtime(
                format!("`{}` is not callable", other.type_of()),
                Some(span),
            )
            .into()),
        }
    }

    /// `map` / `filter` / `fold` / `sort_by` over a vector value.
    fn eval_higher_order(
        &mut self,
        name: &str,
        values: Vec<Value>,
        span: Span,
    ) -> std::result::Result<Value, EvalError> {
        let err = |msg: String| EvalError::Runtime(Error::runtime(msg, Some(span)));
        // The arguments are already owned (and charged) copies: move them.
        let mut args = values.into_iter();
        let items = match args.next() {
            Some(Value::Vec(items)) => items,
            Some(other) => {
                return Err(err(format!(
                    "`{name}` expects a vector, got `{}`",
                    other.type_of()
                )));
            }
            None => return Err(err(format!("`{name}` expects arguments"))),
        };
        if name == "fold" {
            let (Some(mut acc), Some(f), None) = (args.next(), args.next(), args.next()) else {
                return Err(err("`fold` expects 3 arguments".into()));
            };
            for item in items {
                acc = self.call_fn_value(&f, vec![acc, item], span)?;
            }
            return Ok(acc);
        }
        let f = args
            .next()
            .ok_or_else(|| err(format!("`{name}` expects 2 arguments")))?;
        match name {
            "map" => {
                let mut out = Vec::with_capacity(items.len());
                for item in items {
                    out.push(self.call_fn_value(&f, vec![item], span)?);
                }
                Ok(Value::Vec(out))
            }
            "filter" => {
                let mut out = Vec::new();
                for item in items {
                    match self.call_fn_value(&f, vec![item.clone()], span)? {
                        Value::Bool(true) => out.push(item),
                        Value::Bool(false) => {}
                        other => {
                            return Err(err(format!(
                                "`filter` predicate must return `bool`, got `{}`",
                                other.type_of()
                            )));
                        }
                    }
                }
                Ok(Value::Vec(out))
            }
            _ => {
                // sort_by
                let mut keyed: Vec<(Value, Value)> = Vec::with_capacity(items.len());
                for item in items {
                    let key = self.call_fn_value(&f, vec![item.clone()], span)?;
                    keyed.push((key, item));
                }
                if let Some((first, _)) = keyed.first() {
                    for (k, _) in &keyed {
                        if cmp_keys(first, k).is_none() {
                            return Err(err("`sort_by` keys are not comparable".into()));
                        }
                    }
                }
                keyed.sort_by(|a, b| cmp_keys(&a.0, &b.0).unwrap_or(std::cmp::Ordering::Equal));
                Ok(Value::Vec(
                    keyed.into_iter().map(|(_, item)| item).collect(),
                ))
            }
        }
    }

    fn call_user(
        &mut self,
        decl: &FnDecl,
        args: Vec<Value>,
        span: Option<Span>,
    ) -> std::result::Result<Value, EvalError> {
        self.call_user_aligned(&decl, args.into_iter().map(Some).collect(), span)
    }

    fn call_user_aligned(
        &mut self,
        decl: &FnDecl,
        args: Vec<Option<Value>>,
        span: Option<Span>,
    ) -> std::result::Result<Value, EvalError> {
        if self.depth >= self.limits.max_call_depth {
            return Err(Error::runtime(
                format!(
                    "call stack overflow (more than {} nested calls)",
                    self.limits.max_call_depth
                ),
                span,
            )
            .into());
        }
        self.depth += 1;
        self.env.enter_frame();
        let result = self.run_fn(decl, args, span);
        self.env.exit_frame();
        self.depth -= 1;
        // An early return (`?`) from the callee's own body/defaults is
        // that function's result, never an error for the caller.
        match result {
            Err(EvalError::EarlyReturn(v)) => Ok(v),
            Err(EvalError::Runtime(mut error)) => {
                self.add_frame(&mut error, &decl.name.name, span);
                Err(EvalError::Runtime(error))
            }
            other => other,
        }
    }

    fn run_fn(
        &mut self,
        decl: &FnDecl,
        args: Vec<Option<Value>>,
        span: Option<Span>,
    ) -> std::result::Result<Value, EvalError> {
        let script = self.script();
        let file = decl.name.span.file;
        let name = decl.name.name.as_str();
        // Only module functions need a qualified key built for the lookup.
        let sig = match script.program.modules.get(file as usize) {
            Some(m) if !m.prefix.is_empty() => {
                script.info.functions.get(&own_key(script, file, name))
            }
            _ => script.info.functions.get(name),
        };
        let ret = sig.map(|sig| sig.ret.clone());
        let pushed = ret.is_some();
        if let Some(ret) = ret {
            self.fn_rets.push(ret);
        }
        let result = self.run_fn_inner(decl, args, span);
        if pushed {
            self.fn_rets.pop();
        }
        result
    }

    fn run_fn_inner(
        &mut self,
        decl: &FnDecl,
        args: Vec<Option<Value>>,
        span: Option<Span>,
    ) -> std::result::Result<Value, EvalError> {
        if args.len() == decl.params.len() && args.iter().all(Option::is_some) {
            for (p, v) in decl.params.iter().zip(args.into_iter().flatten()) {
                self.env.declare(&p.name.name, v, true);
            }
        } else {
            // Defaults are evaluated now (call time), before any parameter is
            // visible, so they only see globals. `None` slots are unbound
            // parameters (named-argument calls may skip defaulted ones).
            let mut supplied = args.into_iter();
            let mut bound = Vec::with_capacity(decl.params.len());
            for p in &decl.params {
                let v = match supplied.next() {
                    Some(Some(v)) => v,
                    _ => match &p.default {
                        Some(d) => self.eval_expr(d)?,
                        None => {
                            return Err(Error::runtime(
                                format!("missing argument `{}`", p.name.name),
                                span,
                            )
                            .into());
                        }
                    },
                };
                bound.push((p.name.name.as_str(), v));
            }
            for (name, v) in bound {
                self.env.declare(name, v, true);
            }
        }
        let returns_a_value = self.fn_rets.last().is_some_and(|t| *t != Type::Void);
        match self.exec_block(&decl.body)? {
            Flow::Return(v) => Ok(v),
            // A tail expression is the return value of a non-void fn;
            // in a void fn its value is discarded.
            Flow::Value(v) if returns_a_value => Ok(v),
            // Break/Continue cannot reach here (the checker confines them
            // to loops, which consume them); treat as falling off the end.
            _ => Ok(Value::Void),
        }
    }
}

// ---- helpers --------------------------------------------------------------------

/// Ordering for `sort_by` keys: numbers compare numerically across
/// int/float, strings lexicographically, bools false < true.
fn cmp_keys(a: &Value, b: &Value) -> Option<std::cmp::Ordering> {
    match (a, b) {
        (Value::Int(x), Value::Int(y)) => Some(x.cmp(y)),
        (Value::Float(x), Value::Float(y)) => x.partial_cmp(y),
        (Value::Int(x), Value::Float(y)) => (*x as f64).partial_cmp(y),
        (Value::Float(x), Value::Int(y)) => x.partial_cmp(&(*y as f64)),
        (Value::Str(x), Value::Str(y)) => Some(x.cmp(y)),
        (Value::Bool(x), Value::Bool(y)) => Some(x.cmp(y)),
        _ => None,
    }
}

fn is_container(v: &Value) -> bool {
    matches!(
        v,
        Value::Vec(_)
            | Value::Tuple(_)
            | Value::Object(_)
            | Value::Option(_)
            | Value::Result(_)
            | Value::Deferred { .. }
            | Value::Js(_)
    )
}

fn at(mut err: Error, span: Span) -> Error {
    if err.span.is_none() {
        err.span = Some(span);
    }
    err
}

fn compound(op: AssignOp) -> Option<BinaryOp> {
    match op {
        AssignOp::Assign => None,
        AssignOp::Add => Some(BinaryOp::Add),
        AssignOp::Sub => Some(BinaryOp::Sub),
        AssignOp::Mul => Some(BinaryOp::Mul),
        AssignOp::Div => Some(BinaryOp::Div),
    }
}

fn is_place(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Ident(_) => true,
        ExprKind::Field { target, .. } | ExprKind::Index { target, .. } => is_place(target),
        _ => false,
    }
}

fn field_ref<'v>(base: &'v Value, name: &str, span: Span) -> Result<&'v Value> {
    match base {
        Value::Object(obj) => obj
            .fields
            .get(name)
            .ok_or_else(|| Error::runtime(format!("no field `{name}`"), Some(span))),
        // Positional access on a tuple: `pair.0`.
        Value::Tuple(items) => match name.parse::<usize>() {
            Ok(i) if i < items.len() => Ok(&items[i]),
            Ok(i) => Err(Error::runtime(
                format!(
                    "index {i} out of range (tuple has {} element(s))",
                    items.len()
                ),
                Some(span),
            )),
            Err(_) => Err(Error::runtime(
                format!("cannot access field `{name}` on a tuple"),
                Some(span),
            )),
        },
        other => Err(Error::runtime(
            format!("cannot access field `{name}` on `{}`", other.type_of()),
            Some(span),
        )),
    }
}

/// `s[i]` on a string: the i-th character as a fresh one-char string
/// (character indexes, like `len`/`slice`, count characters).
fn str_char_at(base: &Value, idx: &Value, span: Span) -> Result<Value> {
    let Value::Str(s) = base else {
        return Err(Error::runtime("invalid index operation", Some(span)).into());
    };
    let Value::Int(i) = idx else {
        return Err(Error::runtime("a string index must be `int`", Some(span)).into());
    };
    let n = s.chars().count() as i64;
    if *i < 0 || *i >= n {
        return Err(Error::runtime(
            format!("index {i} out of range (string has {n} character(s))"),
            Some(span),
        )
        .into());
    }
    Ok(Value::Str(
        s.chars().nth(*i as usize).unwrap().to_string().into(),
    ))
}

fn index_ref<'v>(base: &'v Value, idx: &Value, span: Span) -> Result<&'v Value> {
    match (base, idx) {
        (Value::Object(obj), Value::Str(key)) => obj
            .fields
            .get(key.as_str())
            .ok_or_else(|| Error::runtime(format!("no field `{key}`"), Some(span))),
        (Value::Vec(items) | Value::Tuple(items), Value::Int(i)) => {
            if *i < 0 || (*i as usize) >= items.len() {
                Err(Error::runtime(
                    format!("index {i} out of range (length {})", items.len()),
                    Some(span),
                ))
            } else {
                Ok(&items[*i as usize])
            }
        }
        _ => Err(Error::runtime("invalid index operation", Some(span))),
    }
}

fn to_int(v: Option<Value>, span: Span) -> Result<Value> {
    match v {
        Some(Value::Int(n)) => Ok(Value::Int(n)),
        Some(Value::Float(x)) => {
            let lo = i64::MIN as f64;
            if x.is_finite() && x >= lo && x < -lo {
                Ok(Value::Int(x as i64))
            } else {
                Err(Error::runtime(
                    "float is out of range for `int`",
                    Some(span),
                ))
            }
        }
        _ => Err(Error::runtime("int expects a number", Some(span))),
    }
}

fn to_f64(v: &Value) -> Option<f64> {
    match v {
        Value::Int(n) => Some(*n as f64),
        Value::Float(x) => Some(*x),
        _ => None,
    }
}

fn values_equal(l: &Value, r: &Value) -> bool {
    stdlib::values_equal(l, r)
}

fn binary_op(op: BinaryOp, l: Value, r: Value, span: Span) -> Result<Value> {
    match op {
        BinaryOp::Eq => return Ok(Value::Bool(values_equal(&l, &r))),
        BinaryOp::Ne => return Ok(Value::Bool(!values_equal(&l, &r))),
        _ => {}
    }
    let bad = |l: &Value, r: &Value| {
        Error::runtime(
            format!(
                "cannot apply operator to `{}` and `{}`",
                l.type_of(),
                r.type_of()
            ),
            Some(span),
        )
    };
    match (&l, &r) {
        (Value::Int(a), Value::Int(b)) => int_op(op, *a, *b, span),
        (Value::Str(a), Value::Str(b)) => match op {
            BinaryOp::Add => {
                // Direct concatenation; `format!` costs more than the copy.
                let mut out = String::with_capacity(a.len() + b.len());
                out.push_str(a);
                out.push_str(b);
                Ok(Value::Str(out))
            }
            BinaryOp::Lt => Ok(Value::Bool(a < b)),
            BinaryOp::Gt => Ok(Value::Bool(a > b)),
            BinaryOp::Le => Ok(Value::Bool(a <= b)),
            BinaryOp::Ge => Ok(Value::Bool(a >= b)),
            _ => Err(bad(&l, &r)),
        },
        _ => match (to_f64(&l), to_f64(&r)) {
            (Some(a), Some(b)) => float_op(op, a, b, span),
            _ => Err(bad(&l, &r)),
        },
    }
}

fn int_op(op: BinaryOp, a: i64, b: i64, span: Span) -> Result<Value> {
    let overflow = || Error::runtime("integer overflow", Some(span));
    let div_zero = || Error::runtime("division by zero", Some(span));
    Ok(match op {
        BinaryOp::Add => Value::Int(a.checked_add(b).ok_or_else(overflow)?),
        BinaryOp::Sub => Value::Int(a.checked_sub(b).ok_or_else(overflow)?),
        BinaryOp::Mul => Value::Int(a.checked_mul(b).ok_or_else(overflow)?),
        BinaryOp::Div => {
            if b == 0 {
                return Err(div_zero());
            }
            Value::Int(a.checked_div(b).ok_or_else(overflow)?)
        }
        BinaryOp::Rem => {
            if b == 0 {
                return Err(div_zero());
            }
            Value::Int(a.checked_rem(b).ok_or_else(overflow)?)
        }
        BinaryOp::Lt => Value::Bool(a < b),
        BinaryOp::Gt => Value::Bool(a > b),
        BinaryOp::Le => Value::Bool(a <= b),
        BinaryOp::Ge => Value::Bool(a >= b),
        _ => return Err(Error::runtime("invalid integer operator", Some(span))),
    })
}

fn float_op(op: BinaryOp, a: f64, b: f64, span: Span) -> Result<Value> {
    let div_zero = || Error::runtime("division by zero", Some(span));
    Ok(match op {
        BinaryOp::Add => Value::Float(a + b),
        BinaryOp::Sub => Value::Float(a - b),
        BinaryOp::Mul => Value::Float(a * b),
        BinaryOp::Div => {
            if b == 0.0 {
                return Err(div_zero());
            }
            Value::Float(a / b)
        }
        BinaryOp::Rem => {
            if b == 0.0 {
                return Err(div_zero());
            }
            Value::Float(a % b)
        }
        BinaryOp::Lt => Value::Bool(a < b),
        BinaryOp::Gt => Value::Bool(a > b),
        BinaryOp::Le => Value::Bool(a <= b),
        BinaryOp::Ge => Value::Bool(a >= b),
        _ => return Err(Error::runtime("invalid float operator", Some(span))),
    })
}

/// Does a runtime value fit a declared type? (`int` is *not* accepted for
/// `float` here; callers convert the top level first.)
pub fn value_conforms(v: &Value, t: &Type) -> bool {
    match (v, t) {
        (Value::Void, _) => false,
        (_, Type::Json) => true,
        (Value::Int(_), Type::Int) => true,
        (Value::Float(_), Type::Float) => true,
        (Value::Bool(_), Type::Bool) => true,
        (Value::Str(_), Type::Str) => true,
        (Value::Vec(items), Type::Vec(inner)) => items.iter().all(|x| value_conforms(x, inner)),
        (Value::Tuple(items), Type::Tuple(slots)) => {
            items.len() == slots.len() && items.iter().zip(slots).all(|(x, s)| value_conforms(x, s))
        }
        (Value::Object(o), Type::Object(name)) => o.type_name.as_deref() == Some(name.as_str()),
        (Value::Option(None), Type::Option(_)) => true,
        (Value::Option(Some(x)), Type::Option(inner)) => value_conforms(x, inner),
        (Value::Result(Ok(x)), Type::Result(ok, _)) => value_conforms(x, ok),
        (Value::Result(Err(x)), Type::Result(_, err)) => value_conforms(x, err),
        (Value::Type(_), Type::Descriptor) => true,
        (Value::Enum(e, _, _), Type::Enum(n)) => e == n,
        (Value::Js(_), Type::Js) => true,
        _ => false,
    }
}

/// Slot for `key` in an object. Only plain assignment (`create`) may add a
/// new key, and only to dynamic json objects.
fn object_slot_mut<'v>(
    obj: &'v mut Object,
    key: &str,
    create: bool,
    max_len: usize,
    span: Span,
) -> Result<&'v mut Value> {
    if create && obj.type_name.is_none() {
        if !obj.fields.contains_key(key) && obj.fields.len() >= max_len {
            return Err(Error::runtime(
                format!("object has more than {max_len} keys"),
                Some(span),
            ));
        }
        Ok(obj.fields.entry(key.to_string()).or_insert(Value::Void))
    } else {
        obj.fields
            .get_mut(key)
            .ok_or_else(|| Error::runtime(format!("no field `{key}`"), Some(span)))
    }
}
