//! Host (Rust) functions callable from scripts (spec §15).
//!
//! `Engine::register_fn("add", |a: i64, b: i64| a + b)` works for closures and
//! fns of up to four arguments whose argument/return types implement
//! `FromValue + Typed` / `IntoValue + Typed`. The script type signature is
//! derived from the Rust types, so the type checker can validate calls.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::convert::{FromValue, IntoValue, Typed};
use crate::error::{Error, Result};
use crate::span::Span;
use crate::types::Type;
use crate::value::Value;

pub type HostCallback = Arc<dyn Fn(&[Value]) -> Result<Value> + Send + Sync>;

/// Context handed to host functions registered with
/// [`Engine::register_callback_fn`](crate::Engine::register_callback_fn):
/// they may call script closures (callbacks) while the interpreter runs,
/// and read the application state set with
/// [`Engine::set_state`](crate::Engine::set_state).
pub struct HostCtx<'a> {
    call: &'a mut dyn FnMut(&Value, Vec<Value>) -> Result<Value>,
    span: Span,
    state: Option<std::sync::Arc<dyn std::any::Any + Send + Sync>>,
}

impl<'a> HostCtx<'a> {
    pub(crate) fn new(
        call: &'a mut dyn FnMut(&Value, Vec<Value>) -> Result<Value>,
        span: Span,
        state: Option<std::sync::Arc<dyn std::any::Any + Send + Sync>>,
    ) -> Self {
        Self { call, span, state }
    }

    /// The application state set with `Engine::set_state`, as a shared
    /// [`State`] handle, if it is a `T`. The handle is an `Arc` clone, so it
    /// may be held while a [`Callback`] is used, or stored for later.
    pub fn state<T: Send + Sync + 'static>(&self) -> Option<State<T>> {
        let arc: std::sync::Arc<dyn std::any::Any + Send + Sync> = self.state.clone()?;
        match arc.downcast::<T>() {
            Ok(value) => Some(State(value)),
            Err(_) => None,
        }
    }

    /// Call a script closure (e.g. a callback argument) with arguments,
    /// returning its result. The call runs inside the current interpreter
    /// context, so limits, abort and `@global` all apply.
    pub fn call(&mut self, f: &Value, args: Vec<Value>) -> Result<Value> {
        (self.call)(f, args)
    }

    /// Where the host function was called from.
    pub fn span(&self) -> Span {
        self.span
    }

    /// Wrap a script closure argument so the function body can call it
    /// (see [`Callback`]). The handle borrows this context, so one
    /// callback at a time per host function.
    pub fn callback(&mut self, value: Value) -> Callback<'_> {
        Callback {
            value,
            call: &mut *self.call,
        }
    }
}

/// A script closure passed as an argument to a host function, callable from
/// the function body (built by [`HostCtx::callback`]). Calls share the run's
/// limits, abort flag and `@global` store.
pub struct Callback<'a> {
    value: Value,
    call: &'a mut dyn FnMut(&Value, Vec<Value>) -> Result<Value>,
}

impl Callback<'_> {
    /// Call the script function with arguments.
    pub fn call(&mut self, args: Vec<Value>) -> Result<Value> {
        (self.call)(&self.value, args)
    }
}

/// A shared handle to the application state, injected into `#[ntek_fn]`
/// functions that take a `State<T>` parameter (Tauri-style). Derefs to `T`,
/// clones cheaply, and may be stored.
pub struct State<T: 'static>(std::sync::Arc<T>);

impl<T: 'static> State<T> {
    /// Share the state behind an existing `Arc`.
    pub fn new(value: std::sync::Arc<T>) -> Self {
        Self(value)
    }
}

impl<T: 'static> Clone for State<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<T: 'static> std::ops::Deref for State<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.0
    }
}

/// A host function that receives a [`HostCtx`].
pub type CtxCallback = Arc<dyn Fn(&mut HostCtx<'_>, &[Value]) -> Result<Value> + Send + Sync>;

/// How a host function is implemented.
#[derive(Clone)]
pub enum HostCallbackKind {
    /// Plain Rust function over argument values.
    Plain(HostCallback),
    /// Function that gets a [`HostCtx`] and may call back into the script.
    WithCtx(CtxCallback),
}

#[derive(Clone)]
pub struct HostFunction {
    pub name: String,
    pub params: Vec<Type>,
    pub ret: Type,
    /// Optional one-line documentation shown by editor tooling on
    /// hover (set via `Engine::set_host_doc`); rides along in
    /// `host_signatures` / dump-hosts output as the `doc` field.
    pub doc: Option<String>,
    pub callback: HostCallbackKind,
}

impl HostFunction {
    fn check_arity(&self, args: &[Value]) -> Result<()> {
        if args.len() != self.params.len() {
            return Err(Error::host(format!(
                "`{}` expects {} argument(s), got {}",
                self.name,
                self.params.len(),
                args.len()
            )));
        }
        Ok(())
    }

    pub fn call(&self, args: &[Value]) -> Result<Value> {
        self.check_arity(args)?;
        match &self.callback {
            HostCallbackKind::Plain(cb) => cb(args),
            HostCallbackKind::WithCtx(_) => Err(Error::host(format!(
                "`{}` calls back into the script and needs a running interpreter",
                self.name
            ))),
        }
    }

    /// Run the function with a callback context (from the interpreter).
    pub(crate) fn call_with_ctx(&self, ctx: &mut HostCtx<'_>, args: &[Value]) -> Result<Value> {
        self.check_arity(args)?;
        match &self.callback {
            HostCallbackKind::Plain(cb) => cb(args),
            HostCallbackKind::WithCtx(cb) => cb(ctx, args),
        }
    }
}

#[derive(Clone, Default)]
pub struct HostRegistry {
    functions: HashMap<String, HostFunction>,
    /// Names of opaque host-defined types (see `Engine::register_host_type`).
    types: HashSet<String>,
}

impl HostRegistry {
    pub fn insert(&mut self, func: HostFunction) {
        self.functions.insert(func.name.clone(), func);
    }

    /// Declare an opaque host-defined type name. Panics on an invalid
    /// or duplicate name (a host programming error, like a duplicate
    /// function registration).
    pub fn register_type(&mut self, name: &str) {
        assert!(
            is_valid_host_type_name(name),
            "invalid host type name `{name}` (want an identifier that is not a built-in type)"
        );
        assert!(
            self.types.insert(name.to_string()),
            "host type `{name}` is already registered"
        );
    }

    pub fn is_host_type(&self, name: &str) -> bool {
        self.types.contains(name)
    }

    pub fn type_names(&self) -> impl Iterator<Item = &String> {
        self.types.iter()
    }

    pub fn get(&self, name: &str) -> Option<&HostFunction> {
        self.functions.get(name)
    }

    /// Attach documentation text to a registered function.
    /// Returns false when no function with that name exists.
    pub fn set_doc(&mut self, name: &str, doc: &str) -> bool {
        match self.functions.get_mut(name) {
            Some(f) => {
                f.doc = Some(doc.to_string());
                true
            }
            None => false,
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = &HostFunction> {
        self.functions.values()
    }
}

pub fn is_valid_host_type_name(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {}
        _ => return false,
    }
    if !chars.all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return false;
    }
    !matches!(
        name,
        "int"
            | "float"
            | "bool"
            | "str"
            | "void"
            | "json"
            | "vec"
            | "option"
            | "result"
            | "fn"
            | "type"
    )
}

/// Implemented for Rust callables that can be exposed to scripts.
/// `Args` is a tuple of the callable's argument types (this is what lets one
/// trait cover several arities).
pub trait IntoHostFn<Args> {
    fn param_types() -> Vec<Type>;
    fn ret_type() -> Type;
    fn into_callback(self) -> HostCallback;
}

macro_rules! impl_into_host_fn {
    ($($arg:ident),*) => {
        impl<Func, Ret, $($arg),*> IntoHostFn<($($arg,)*)> for Func
        where
            Func: Fn($($arg),*) -> Ret + Send + Sync + 'static,
            Ret: IntoValue + Typed,
            $($arg: FromValue + Typed,)*
        {
            fn param_types() -> Vec<Type> {
                vec![$(<$arg as Typed>::ntek_type()),*]
            }

            fn ret_type() -> Type {
                <Ret as Typed>::ntek_type()
            }

            #[allow(non_snake_case, unused_mut, unused_variables)]
            fn into_callback(self) -> HostCallback {
                Arc::new(move |args: &[Value]| -> Result<Value> {
                    let mut it = args.iter().cloned();
                    $(
                        let $arg = <$arg as FromValue>::from_value(
                            it.next().ok_or_else(|| Error::host("missing argument"))?,
                        )?;
                    )*
                    Ok((self)($($arg),*).into_value())
                })
            }
        }
    };
}

impl_into_host_fn!();
impl_into_host_fn!(A);
impl_into_host_fn!(A, B);
impl_into_host_fn!(A, B, C);
impl_into_host_fn!(A, B, C, D);
