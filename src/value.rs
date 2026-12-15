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

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Void,
    /// JSON `null` (the `null` literal; only meaningful in `json` values).
    Null,
    Int(i64),
    Float(f64),
    Bool(bool),
    Str(String),
    Vec(Vec<Value>),
    /// Both named object instances and dynamic `json` objects.
    Object(Object),
    Option(Option<Box<Value>>),
    Result(std::result::Result<Box<Value>, Box<Value>>),
    /// A type descriptor, produced by `typeof(x)` (spec §11.2).
    Type(Type),
    /// A value of a user `enum`: (enum name, variant name).
    Enum(String, String),
    /// A lambda closure: code plus the bindings it captured by value.
    Function(Arc<Closure>),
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
                Value::Vec(items) => depth + 1 > max || items.iter().any(|x| go(x, depth + 1, max)),
                Value::Object(o) => {
                    depth + 1 > max || o.fields.values().any(|x| go(x, depth + 1, max))
                }
                Value::Option(Some(b)) | Value::Result(Ok(b)) | Value::Result(Err(b)) => {
                    depth + 1 > max || go(b, depth + 1, max)
                }
                _ => false,
            }
        }
        go(self, 0, max)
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
            Value::Object(obj) => match &obj.type_name {
                Some(name) => Type::Object(name.clone()),
                None => Type::Json,
            },
            Value::Option(Some(v)) => Type::Option(Box::new(v.type_of())),
            Value::Option(None) => Type::Option(Box::new(Type::Json)),
            Value::Result(Ok(v)) => Type::Result(Box::new(v.type_of()), Box::new(Type::Json)),
            Value::Result(Err(e)) => Type::Result(Box::new(Type::Json), Box::new(e.type_of())),
            Value::Type(_) => Type::Descriptor,
            Value::Enum(name, _) => Type::Enum(name.clone()),
            Value::Function(c) => Type::Function(
                c.params.iter().map(|(_, t)| t.clone()).collect(),
                Box::new(c.ret.clone()),
            ),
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
            Value::Enum(_, variant) => f.write_str(variant),
            Value::Function(_) => f.write_str("<fn>"),
        }
    }
}
