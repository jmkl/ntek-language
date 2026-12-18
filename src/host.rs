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
use crate::types::Type;
use crate::value::Value;

pub type HostCallback = Arc<dyn Fn(&[Value]) -> Result<Value> + Send + Sync>;

#[derive(Clone)]
pub struct HostFunction {
    pub name: String,
    pub params: Vec<Type>,
    pub ret: Type,
    /// Optional one-line documentation shown by editor tooling on
    /// hover (set via `Engine::set_host_doc`); rides along in
    /// `host_signatures` / dump-hosts output as the `doc` field.
    pub doc: Option<String>,
    pub callback: HostCallback,
}

impl HostFunction {
    pub fn call(&self, args: &[Value]) -> Result<Value> {
        if args.len() != self.params.len() {
            return Err(Error::host(format!(
                "`{}` expects {} argument(s), got {}",
                self.name,
                self.params.len(),
                args.len()
            )));
        }
        (self.callback)(args)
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

fn is_valid_host_type_name(name: &str) -> bool {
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
        "int" | "float" | "bool" | "str" | "void" | "json" | "vec" | "option" | "result" | "fn"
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
