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
    /// An opaque host-defined value (see `Engine::register_host_type`).
    Host(HostValue),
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
            (Value::Object(a), Value::Object(b)) => a == b,
            (Value::Option(a), Value::Option(b)) => a == b,
            (Value::Result(a), Value::Result(b)) => a == b,
            (Value::Type(a), Value::Type(b)) => a == b,
            (Value::Enum(an, av), Value::Enum(bn, bv)) => an == bn && av == bv,
            (Value::Function(a), Value::Function(b)) => a == b,
            (Value::Host(a), Value::Host(b)) => a == b,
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
            Value::Host(h) => Type::Host(h.type_name.clone()),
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
            Value::Host(h) => write!(f, "<{}>", h.type_name()),
        }
    }
}
