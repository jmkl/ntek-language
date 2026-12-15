//! Host (Rust) functions callable from scripts (spec §15).
//!
//! `Engine::register_fn("add", |a: i64, b: i64| a + b)` works for closures and
//! fns of up to four arguments whose argument/return types implement
//! `FromValue + Typed` / `IntoValue + Typed`. The script type signature is
//! derived from the Rust types, so the type checker can validate calls.

use std::collections::HashMap;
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
}

impl HostRegistry {
    pub fn insert(&mut self, func: HostFunction) {
        self.functions.insert(func.name.clone(), func);
    }

    pub fn get(&self, name: &str) -> Option<&HostFunction> {
        self.functions.get(name)
    }

    pub fn iter(&self) -> impl Iterator<Item = &HostFunction> {
        self.functions.values()
    }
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
