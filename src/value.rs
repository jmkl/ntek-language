//! Runtime values.
//!
//! SKELETON NOTE: values are plain owned data (deep-cloned on copy). Decide
//! before writing the interpreter whether `vec`/object should have reference
//! semantics (`Rc<RefCell<..>>`); spec §5/§6 mutation examples such as
//! `numbers[1] = 25;` work either way, but passing to functions differs.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use crate::ast::LambdaBody;
use crate::types::Type;

#[derive(Debug, Clone)]
pub enum Value {
    Void,
    /// JSON `null` (the `null` literal; only meaningful in `json` values).
    Null,
    Int(i64),
    Float(f64),
    Bool(bool),
    Str(String),
    Vec(Vec<Value>),
    /// A tuple: fixed-length heterogeneous product (`(1, "a")`).
    /// Never empty; serializes to JSON as an array.
    Tuple(Vec<Value>),
    /// Both named object instances and dynamic `json` objects.
    Object(Object),
    Option(Option<Box<Value>>),
    Result(std::result::Result<Box<Value>, Box<Value>>),
    /// A type descriptor, produced by `typeof(x)` (spec §11.2).
    Type(Type),
    /// A value of a user `enum`: (enum name, variant name, payload).
    /// The payload is boxed to keep `Value` within its size budget
    /// (tests/adversarial.rs `value_stays_small`); unit variants pay
    /// one small allocation.
    Enum(String, String, Box<EnumPayload>),
    /// A lambda closure: code plus the bindings it captured by value.
    Function(Arc<Closure>),
    /// Handle to a spawned thread (`spawn` / `thread::spawn`): the
    /// shared completion slot a worker fills in exactly once.
    /// Cloning the value shares the slot; `join()` may be called on
    /// any clone and always yields the same result.
    Task(Arc<TaskInner>),
    /// An opaque host-defined value (see `Engine::register_host_type`).
    Host(HostValue),
    /// JavaScript code from an `@js` declaration: the definition
    /// (`args: None`) or a call with bound arguments. Rendered back
    /// to source text by `serialize(..)` / display.
    /// Boxed: `JsValue` is large and would set the size of every `Value`.
    Js(Box<JsValue>),
    /// A captured-but-uncalled invocation produced by `defer name(args)`:
    /// the function name and its already-evaluated arguments. Inert data —
    /// the embedding host decides when (or whether) to run the call; the
    /// name resolves host-side against script-defined and host functions.
    Deferred {
        name: String,
        args: Vec<Value>,
    },
}

/// The payload of a [`Value::Enum`]: tuple-style fields in
/// declaration order (empty for a unit variant), or named-style
/// fields. Keeps JSON encoding self-describing without the
/// declaration.
#[derive(Debug, Clone)]
pub enum EnumPayload {
    Tuple(Vec<Value>),
    Named(Vec<(String, Value)>),
}

/// Shared completion slot behind a `Value::Task`: written once by
/// the worker thread, read (and waited on) by `join()` or by the
/// interpreter's implicit join at the end of a run.
pub struct TaskInner {
    /// Element type `T` of the `task<T>` this handle was created
    /// with (the spawned closure's return type).
    pub elem: Type,
    /// Source span of the `spawn` call, for reporting an unjoined
    /// task's failure at the end of a run.
    pub spawn_span: crate::span::Span,
    slot: std::sync::Mutex<Option<std::result::Result<Value, String>>>,
    ready: std::sync::Condvar,
    /// Set when any handle clone has been `join()`ed: the implicit
    /// join at the end of a run must not re-report this task.
    joined: std::sync::atomic::AtomicBool,
    cancelled: std::sync::atomic::AtomicBool,
    /// The task that spawned this one: cancelling it cancels this one too.
    parent: Option<Arc<TaskInner>>,
}

impl TaskInner {
    pub fn new(elem: Type, spawn_span: crate::span::Span) -> Self {
        Self {
            elem,
            spawn_span,
            slot: std::sync::Mutex::new(None),
            ready: std::sync::Condvar::new(),
            joined: std::sync::atomic::AtomicBool::new(false),
            cancelled: std::sync::atomic::AtomicBool::new(false),
            parent: None,
        }
    }

    pub(crate) fn child_of(
        elem: Type,
        spawn_span: crate::span::Span,
        parent: Option<Arc<TaskInner>>,
    ) -> Self {
        Self {
            parent,
            ..Self::new(elem, spawn_span)
        }
    }

    /// Ask the task to stop. Cooperative: it stops at its next check, so a
    /// blocking host function still runs to completion.
    pub fn cancel(&self) {
        self.cancelled
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }

    /// Whether this task or one that spawned it was cancelled.
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(std::sync::atomic::Ordering::Relaxed)
            || self.parent.as_ref().is_some_and(|p| p.is_cancelled())
    }

    /// Record that this task has been joined through some handle.
    pub fn mark_joined(&self) {
        self.joined
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }

    /// Whether this task has been joined through some handle.
    pub fn is_joined(&self) -> bool {
        self.joined.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// The slot only ever goes from `None` to `Some` in one assignment, so
    /// it is consistent even if a thread panicked while holding the lock.
    fn slot(&self) -> std::sync::MutexGuard<'_, Option<std::result::Result<Value, String>>> {
        self.slot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Publish the worker's outcome. The first call wins.
    pub fn complete(&self, result: std::result::Result<Value, String>) {
        let mut slot = self.slot();
        if slot.is_none() {
            *slot = Some(result);
            self.ready.notify_all();
        }
    }

    /// Wait at most `timeout`; `None` if the task is still running.
    pub fn wait_for(
        &self,
        timeout: std::time::Duration,
    ) -> Option<std::result::Result<Value, String>> {
        let (slot, _) = self
            .ready
            .wait_timeout_while(self.slot(), timeout, |s| s.is_none())
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        slot.clone()
    }

    /// Wait for completion and clone the outcome (`Err` carries the
    /// worker's error message, matching `join()`'s `result<T, str>`).
    pub fn result(&self) -> std::result::Result<Value, String> {
        let mut slot = self.slot();
        loop {
            if let Some(r) = &*slot {
                return r.clone();
            }
            slot = self
                .ready
                .wait(slot)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
    }
}

impl fmt::Debug for TaskInner {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "<task<{}>>", self.elem)
    }
}

/// A JavaScript snippet produced by an `@js` declaration. Calling the
/// declaration from ntek binds typed arguments (rendered as JSON
/// literals); the body itself is never executed by ntek.
#[derive(Debug, Clone, PartialEq)]
pub struct JsValue {
    pub name: String,
    /// `(parameter name, declared type)` in signature order.
    pub params: Vec<(String, Type)>,
    /// Raw JS body, verbatim.
    pub body: String,
    /// Bound call arguments, or `None` for the bare definition.
    pub args: Option<Vec<Value>>,
}

impl JsValue {
    /// Render call arguments as a JS argument list (JSON literals).
    pub fn render_args(args: &[Value]) -> std::result::Result<String, String> {
        let mut rendered = Vec::with_capacity(args.len());
        for arg in args {
            if matches!(arg, Value::Js(_)) {
                return Err("`js` values cannot be passed as `@js` arguments".to_string());
            }
            rendered.push(crate::json::stringify(arg).map_err(|e| {
                format!("argument cannot be rendered as JavaScript: {}", e.message)
            })?);
        }
        Ok(rendered.join(", "))
    }

    /// Runtime type guard line for one parameter, or `None` when the
    /// declared type needs no cheap guard.
    fn guard_line(&self, param: &str, ty: &Type) -> Option<String> {
        let check = match ty {
            Type::Bool => format!("typeof {param} !== \"boolean\""),
            Type::Str => format!("typeof {param} !== \"string\""),
            Type::Int => format!("!Number.isInteger({param})"),
            Type::Float => format!("typeof {param} !== \"number\""),
            Type::Vec(_) => format!("!Array.isArray({param})"),
            _ => return None,
        };
        Some(format!(
            "if ({check}) throw new Error(\"{}: {param} must be {ty}\");",
            self.name
        ))
    }

    /// Render as JavaScript source: an `async function` definition
    /// (with signature-derived runtime guards), plus an awaited
    /// invocation when arguments are bound. The `await` keeps the
    /// enclosing `script.run` execution sequenced until the body
    /// finishes, instead of racing ahead on a dropped promise.
    pub fn render(&self) -> std::result::Result<String, String> {
        let params: Vec<&str> = self.params.iter().map(|(n, _)| n.as_str()).collect();
        let mut out = format!("async function {}({}) {{\n", self.name, params.join(", "));
        for (pname, ty) in &self.params {
            if let Some(line) = self.guard_line(pname, ty) {
                out.push_str(&line);
                out.push('\n');
            }
        }
        let body = self.body.trim_matches('\n');
        if !body.is_empty() {
            out.push_str(body);
            out.push('\n');
        }
        out.push_str("}\n");
        if let Some(args) = &self.args {
            out.push_str(&format!(
                "await {}({});\n",
                self.name,
                Self::render_args(args)?
            ));
        }
        Ok(out)
    }
}

impl PartialEq for Value {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Value::Void, Value::Void) => true,
            (Value::Null, Value::Null) => true,
            (Value::Int(a), Value::Int(b)) => a == b,
            (Value::Float(a), Value::Float(b)) => a == b,
            (Value::Bool(a), Value::Bool(b)) => a == b,
            (Value::Str(a), Value::Str(b)) => a == b,
            (Value::Vec(a), Value::Vec(b)) => a == b,
            (Value::Tuple(a), Value::Tuple(b)) => a == b,
            (Value::Object(a), Value::Object(b)) => a == b,
            (Value::Option(a), Value::Option(b)) => a == b,
            (Value::Result(a), Value::Result(b)) => a == b,
            (Value::Type(a), Value::Type(b)) => a == b,
            (Value::Enum(an, av, ap), Value::Enum(bn, bv, bp)) => {
                an == bn
                    && av == bv
                    && match (&**ap, &**bp) {
                        (EnumPayload::Tuple(x), EnumPayload::Tuple(y)) => x == y,
                        // Named fields compare as a set (order-free).
                        (EnumPayload::Named(x), EnumPayload::Named(y)) => {
                            x.len() == y.len()
                                && x.iter().all(|(n, v)| {
                                    y.iter().any(|(n2, v2)| n == n2 && v == v2)
                                })
                        }
                        _ => false,
                    }
            }
            // Identity: comparing captures structurally is exponential.
            (Value::Function(a), Value::Function(b)) => Arc::ptr_eq(a, b),
            (Value::Task(a), Value::Task(b)) => Arc::ptr_eq(a, b),
            (Value::Host(a), Value::Host(b)) => a == b,
            (Value::Js(a), Value::Js(b)) => a == b,
            (Value::Deferred { name: an, args: aa }, Value::Deferred { name: bn, args: ba }) => {
                an == bn && aa == ba
            }
            _ => false,
        }
    }
}

/// An opaque host-defined value: a Rust value behind `dyn Any`,
/// tagged with the type name it was registered under. Equality is
/// identity (same underlying allocation), like a handle.
#[derive(Clone)]
pub struct HostValue {
    type_name: String,
    inner: Arc<dyn std::any::Any + Send + Sync>,
}

impl HostValue {
    /// The registered type name this value belongs to.
    pub fn type_name(&self) -> &str {
        &self.type_name
    }

    /// Borrow the wrapped Rust value, if it is a `T`.
    pub fn downcast_ref<T: 'static>(&self) -> Option<&T> {
        self.inner.downcast_ref::<T>()
    }

    /// Share ownership of the wrapped Rust value, if it is a `T`.
    pub fn downcast_arc<T: Send + Sync + 'static>(&self) -> Option<Arc<T>> {
        self.inner.clone().downcast::<T>().ok()
    }
}

impl fmt::Debug for HostValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "<{}>", self.type_name)
    }
}

impl PartialEq for HostValue {
    fn eq(&self, other: &Self) -> bool {
        self.type_name == other.type_name && Arc::ptr_eq(&self.inner, &other.inner)
    }
}

/// A lambda's code and captured environment (by value, snapshot at
/// creation). Parameter types and return type are the checker's
/// resolved signature.
#[derive(Debug, Clone, PartialEq)]
pub struct Closure {
    pub params: Vec<(String, Type)>,
    pub ret: Type,
    pub body: LambdaBody,
    pub captured: Vec<(String, Value, bool)>,
    /// `1 + max(capture_depth)` of the captures, fixed at creation.
    pub depth: usize,
    /// Whether a task handle is reachable through the captures.
    pub has_task: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Object {
    /// `Some("Person")` for a named schema instance, `None` for dynamic json.
    pub type_name: Option<String>,
    pub fields: BTreeMap<String, Value>,
}

impl Value {
    /// True if arrays / objects / options / results are nested more than
    /// `max` levels deep. Never recurses deeper than `max + 1`, so it is safe
    /// to call on hostile values.
    pub fn nesting_exceeds(&self, max: usize) -> bool {
        fn go(v: &Value, depth: usize, max: usize) -> bool {
            match v {
                Value::Vec(items) | Value::Tuple(items) | Value::Deferred { args: items, .. } => {
                    depth + 1 > max || items.iter().any(|x| go(x, depth + 1, max))
                }
                Value::Object(o) => {
                    depth + 1 > max || o.fields.values().any(|x| go(x, depth + 1, max))
                }
                Value::Option(Some(b)) | Value::Result(Ok(b)) | Value::Result(Err(b)) => {
                    depth + 1 > max || go(b, depth + 1, max)
                }
                Value::Js(js) => js.args.as_ref().is_some_and(|items| {
                    depth + 1 > max || items.iter().any(|x| go(x, depth + 1, max))
                }),
                _ => false,
            }
        }
        go(self, 0, max)
    }

    /// Heap bytes a deep copy of this value takes (approximate). Closures,
    /// tasks and host values are shared by `Arc`, so copying them is free.
    pub fn heap_bytes(&self) -> usize {
        const SLOT: usize = std::mem::size_of::<Value>();
        fn sum(items: &[Value]) -> usize {
            items.iter().fold(items.len().saturating_mul(SLOT), |n, v| {
                n.saturating_add(v.heap_bytes())
            })
        }
        match self {
            Value::Str(s) => s.len(),
            Value::Vec(items) | Value::Tuple(items) => sum(items),
            Value::Object(o) => o.fields.iter().fold(0, |n: usize, (k, v)| {
                n.saturating_add(k.len() + std::mem::size_of::<String>() + SLOT)
                    .saturating_add(v.heap_bytes())
            }),
            Value::Option(Some(b)) | Value::Result(Ok(b)) | Value::Result(Err(b)) => {
                SLOT.saturating_add(b.heap_bytes())
            }
            Value::Enum(name, variant, payload) => {
                name.len() + variant.len() + match &**payload {
                    EnumPayload::Tuple(items) => {
                        items.iter().map(|v| v.heap_bytes()).sum::<usize>()
                    }
                    EnumPayload::Named(fs) => {
                        fs.iter().map(|(_, v)| v.heap_bytes()).sum::<usize>()
                    }
                }
            }
            Value::Deferred { name, args } => name.len().saturating_add(sum(args)),
            Value::Js(js) => {
                (js.name.len() + js.body.len()).saturating_add(js.args.as_deref().map_or(0, sum))
            }
            _ => 0,
        }
    }

    /// Levels of nesting through containers and closure captures. Closures
    /// report their cached depth, so shared captures are never re-walked.
    pub fn capture_depth(&self) -> usize {
        fn deepest<'a>(items: impl Iterator<Item = &'a Value>) -> usize {
            1 + items.map(Value::capture_depth).max().unwrap_or(0)
        }
        match self {
            Value::Function(c) => c.depth,
            Value::Vec(items) | Value::Tuple(items) | Value::Deferred { args: items, .. } => {
                deepest(items.iter())
            }
            Value::Js(js) => js.args.as_ref().map_or(0, |a| deepest(a.iter())),
            Value::Object(o) => deepest(o.fields.values()),
            Value::Option(Some(b)) | Value::Result(Ok(b)) | Value::Result(Err(b)) => {
                1 + b.capture_depth()
            }
            _ => 0,
        }
    }

    /// Whether a task handle is reachable from this value.
    pub fn holds_task(&self) -> bool {
        match self {
            Value::Task(_) => true,
            Value::Function(c) => c.has_task,
            Value::Vec(items) | Value::Tuple(items) | Value::Deferred { args: items, .. } => {
                items.iter().any(Value::holds_task)
            }
            Value::Js(js) => js.args.iter().flatten().any(Value::holds_task),
            Value::Object(o) => o.fields.values().any(Value::holds_task),
            Value::Option(Some(b)) | Value::Result(Ok(b)) | Value::Result(Err(b)) => b.holds_task(),
            _ => false,
        }
    }

    /// Best-effort runtime type (used by `typeof` and host conversions).
    /// Empty vectors / `none` / the unused side of a result fall back to `json`.
    pub fn type_of(&self) -> Type {
        match self {
            Value::Void => Type::Void,
            Value::Null => Type::Json,
            Value::Int(_) => Type::Int,
            Value::Float(_) => Type::Float,
            Value::Bool(_) => Type::Bool,
            Value::Str(_) => Type::Str,
            Value::Vec(items) => Type::Vec(Box::new(
                items.first().map(Value::type_of).unwrap_or(Type::Json),
            )),
            Value::Tuple(items) => Type::Tuple(items.iter().map(Value::type_of).collect()),
            Value::Object(obj) => match &obj.type_name {
                Some(name) => Type::Object(name.clone()),
                None => Type::Json,
            },
            Value::Option(Some(v)) => Type::Option(Box::new(v.type_of())),
            Value::Option(None) => Type::Option(Box::new(Type::Json)),
            Value::Result(Ok(v)) => Type::Result(Box::new(v.type_of()), Box::new(Type::Json)),
            Value::Result(Err(e)) => Type::Result(Box::new(Type::Json), Box::new(e.type_of())),
            Value::Type(_) => Type::Descriptor,
            Value::Enum(name, _, _) => Type::Enum(name.clone()),
            Value::Function(c) => Type::Function(
                c.params.iter().map(|(_, t)| t.clone()).collect(),
                Box::new(c.ret.clone()),
            ),
            Value::Task(t) => Type::Task(Box::new(t.elem.clone())),
            Value::Host(h) => Type::Host(h.type_name.clone()),
            Value::Js(_) => Type::Js,
            // A deferred call is inert document data, like a json object.
            Value::Deferred { .. } => Type::Json,
        }
    }

    /// Wrap a Rust value as an opaque host-defined value of the named
    /// type (register the name first with `Engine::register_host_type`).
    pub fn host<T: Send + Sync + 'static>(type_name: &str, value: T) -> Value {
        Value::Host(HostValue {
            type_name: type_name.to_string(),
            inner: Arc::new(value),
        })
    }

    /// The registered type name of a host value, if this is one.
    pub fn host_type(&self) -> Option<&str> {
        match self {
            Value::Host(h) => Some(h.type_name()),
            _ => None,
        }
    }

    /// Borrow the Rust value inside a host value, if it is a `T`.
    pub fn downcast_host<T: 'static>(&self) -> Option<&T> {
        match self {
            Value::Host(h) => h.downcast_ref::<T>(),
            _ => None,
        }
    }

    /// Take shared ownership of the Rust value inside a host value.
    pub fn into_host_arc<T: Send + Sync + 'static>(self) -> Option<Arc<T>> {
        match self {
            Value::Host(h) => h.downcast_arc::<T>(),
            _ => None,
        }
    }
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Arrays and objects print as JSON (with spaces after `,` and `:`).
        if matches!(self, Value::Vec(_) | Value::Object(_)) {
            if let Ok(text) = crate::json::stringify_spaced(self) {
                return f.write_str(&text);
            }
        }
        match self {
            Value::Void => f.write_str("void"),
            Value::Null => f.write_str("null"),
            Value::Int(n) => write!(f, "{n}"),
            Value::Float(x) => {
                if x.is_finite() && x.fract() == 0.0 {
                    write!(f, "{x:.1}")
                } else {
                    write!(f, "{x}")
                }
            }
            Value::Bool(b) => write!(f, "{b}"),
            Value::Str(s) => f.write_str(s),
            Value::Vec(items) => {
                f.write_str("[")?;
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        f.write_str(", ")?;
                    }
                    write!(f, "{item}")?;
                }
                f.write_str("]")
            }
            Value::Tuple(items) => {
                f.write_str("(")?;
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        f.write_str(", ")?;
                    }
                    write!(f, "{item}")?;
                }
                f.write_str(")")
            }
            Value::Object(obj) => {
                f.write_str("{")?;
                for (i, (k, v)) in obj.fields.iter().enumerate() {
                    if i > 0 {
                        f.write_str(", ")?;
                    }
                    write!(f, "{k}: {v}")?;
                }
                f.write_str("}")
            }
            Value::Option(Some(v)) => write!(f, "some({v})"),
            Value::Option(None) => f.write_str("none"),
            Value::Result(Ok(v)) => write!(f, "ok({v})"),
            Value::Result(Err(e)) => write!(f, "err({e})"),
            Value::Type(t) => write!(f, "{t}"),
            Value::Enum(_, variant, _) => f.write_str(variant),
            Value::Function(_) => f.write_str("<fn>"),
            Value::Task(t) => write!(f, "<task<{}>>", t.elem),
            Value::Host(h) => write!(f, "<{}>", h.type_name()),
            Value::Js(v) => match v.render() {
                Ok(text) => f.write_str(&text),
                Err(_) => write!(f, "<js {}>", v.name),
            },
            Value::Deferred { name, args } => {
                write!(f, "defer {name}(")?;
                for (i, arg) in args.iter().enumerate() {
                    if i > 0 {
                        f.write_str(", ")?;
                    }
                    write!(f, "{arg}")?;
                }
                f.write_str(")")
            }
        }
    }
}
