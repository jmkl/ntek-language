//! Conversions between Rust types and script values (spec §15).
//!
//! `Typed` gives a Rust type its script type, so host functions can declare
//! their signature automatically ("host functions MUST declare their
//! parameter and return types").

use std::collections::{BTreeMap, HashMap};

use crate::error::{Error, Result};
use crate::types::Type;
use crate::value::{Object, Value};

pub trait Typed {
    fn ntek_type() -> Type;
}

pub trait IntoValue {
    fn into_value(self) -> Value;
}

pub trait FromValue: Sized {
    fn from_value(value: Value) -> Result<Self>;
}

fn mismatch(expected: &str, got: &Value) -> Error {
    Error::host(format!("expected {expected}, got {}", got.type_of()))
}

// ---- Value (dynamic json) ------------------------------------------------

impl Typed for Value {
    fn ntek_type() -> Type {
        Type::Json
    }
}
impl IntoValue for Value {
    fn into_value(self) -> Value {
        self
    }
}
impl FromValue for Value {
    fn from_value(value: Value) -> Result<Self> {
        Ok(value)
    }
}

// ---- unit ----------------------------------------------------------------

impl Typed for () {
    fn ntek_type() -> Type {
        Type::Void
    }
}
impl IntoValue for () {
    fn into_value(self) -> Value {
        Value::Void
    }
}

// ---- int -----------------------------------------------------------------

impl Typed for i64 {
    fn ntek_type() -> Type {
        Type::Int
    }
}
impl IntoValue for i64 {
    fn into_value(self) -> Value {
        Value::Int(self)
    }
}
impl FromValue for i64 {
    fn from_value(value: Value) -> Result<Self> {
        match value {
            Value::Int(n) => Ok(n),
            other => Err(mismatch("int", &other)),
        }
    }
}

// ---- float (accepts int, per the int -> float rule) -------------------------

impl Typed for f64 {
    fn ntek_type() -> Type {
        Type::Float
    }
}
impl IntoValue for f64 {
    fn into_value(self) -> Value {
        Value::Float(self)
    }
}
impl FromValue for f64 {
    fn from_value(value: Value) -> Result<Self> {
        match value {
            Value::Float(x) => Ok(x),
            Value::Int(n) => Ok(n as f64),
            other => Err(mismatch("float", &other)),
        }
    }
}

// ---- bool ----------------------------------------------------------------

impl Typed for bool {
    fn ntek_type() -> Type {
        Type::Bool
    }
}
impl IntoValue for bool {
    fn into_value(self) -> Value {
        Value::Bool(self)
    }
}
impl FromValue for bool {
    fn from_value(value: Value) -> Result<Self> {
        match value {
            Value::Bool(b) => Ok(b),
            other => Err(mismatch("bool", &other)),
        }
    }
}

// ---- str -----------------------------------------------------------------

impl Typed for String {
    fn ntek_type() -> Type {
        Type::Str
    }
}
impl IntoValue for String {
    fn into_value(self) -> Value {
        Value::Str(self.into())
    }
}
impl FromValue for String {
    fn from_value(value: Value) -> Result<Self> {
        match value {
            Value::Str(s) => Ok(s.to_string()),
            other => Err(mismatch("str", &other)),
        }
    }
}

// ---- vec<T> --------------------------------------------------------------

impl<T: Typed> Typed for Vec<T> {
    fn ntek_type() -> Type {
        Type::Vec(Box::new(T::ntek_type()))
    }
}
impl<T: IntoValue> IntoValue for Vec<T> {
    fn into_value(self) -> Value {
        Value::Vec(self.into_iter().map(IntoValue::into_value).collect())
    }
}
impl<T: FromValue> FromValue for Vec<T> {
    fn from_value(value: Value) -> Result<Self> {
        match value {
            Value::Vec(items) => items.into_iter().map(T::from_value).collect(),
            other => Err(mismatch("vec", &other)),
        }
    }
}

// ---- option<T> -----------------------------------------------------------

impl<T: Typed> Typed for Option<T> {
    fn ntek_type() -> Type {
        Type::Option(Box::new(T::ntek_type()))
    }
}
impl<T: IntoValue> IntoValue for Option<T> {
    fn into_value(self) -> Value {
        Value::Option(self.map(|v| Box::new(v.into_value())))
    }
}
impl<T: FromValue> FromValue for Option<T> {
    fn from_value(value: Value) -> Result<Self> {
        match value {
            Value::Option(Some(inner)) => Ok(Some(T::from_value(*inner)?)),
            Value::Option(None) | Value::Null => Ok(None),
            other => Err(mismatch("option", &other)),
        }
    }
}

// ---- result<T, E> ----------------------------------------------------------

impl<T: Typed, E: Typed> Typed for std::result::Result<T, E> {
    fn ntek_type() -> Type {
        Type::Result(Box::new(T::ntek_type()), Box::new(E::ntek_type()))
    }
}
impl<T: IntoValue, E: IntoValue> IntoValue for std::result::Result<T, E> {
    fn into_value(self) -> Value {
        Value::Result(
            self.map(|v| Box::new(v.into_value()))
                .map_err(|e| Box::new(e.into_value())),
        )
    }
}
impl<T: FromValue, E: FromValue> FromValue for std::result::Result<T, E> {
    fn from_value(value: Value) -> Result<Self> {
        match value {
            Value::Result(Ok(v)) => Ok(Ok(T::from_value(*v)?)),
            Value::Result(Err(e)) => Ok(Err(E::from_value(*e)?)),
            other => Err(mismatch("result", &other)),
        }
    }
}

// ---- json objects: HashMap / BTreeMap with string keys ----------------------
//
// A Rust map crosses the boundary as a dynamic `json` object.

impl<T> Typed for HashMap<String, T> {
    fn ntek_type() -> Type {
        Type::Json
    }
}
impl<T: IntoValue> IntoValue for HashMap<String, T> {
    fn into_value(self) -> Value {
        Value::Object(Object {
            type_name: None,
            fields: self.into_iter().map(|(k, v)| (k, v.into_value())).collect(),
        })
    }
}
impl<T: FromValue> FromValue for HashMap<String, T> {
    fn from_value(value: Value) -> Result<Self> {
        match value {
            Value::Object(obj) => obj
                .fields
                .into_iter()
                .map(|(k, v)| -> Result<(String, T)> { Ok((k, T::from_value(v)?)) })
                .collect(),
            other => Err(mismatch("json object", &other)),
        }
    }
}

impl<T> Typed for BTreeMap<String, T> {
    fn ntek_type() -> Type {
        Type::Json
    }
}
impl<T: IntoValue> IntoValue for BTreeMap<String, T> {
    fn into_value(self) -> Value {
        Value::Object(Object {
            type_name: None,
            fields: self.into_iter().map(|(k, v)| (k, v.into_value())).collect(),
        })
    }
}
impl<T: FromValue> FromValue for BTreeMap<String, T> {
    fn from_value(value: Value) -> Result<Self> {
        match value {
            Value::Object(obj) => obj
                .fields
                .into_iter()
                .map(|(k, v)| -> Result<(String, T)> { Ok((k, T::from_value(v)?)) })
                .collect(),
            other => Err(mismatch("json object", &other)),
        }
    }
}
