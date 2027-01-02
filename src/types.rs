//! The static type system (spec §3, §13).

use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Type {
    Int,
    Float,
    Bool,
    Str,
    /// Only valid as a function return type.
    Void,
    /// Dynamic JSON value.
    Json,
    Vec(Box<Type>),
    Option(Box<Type>),
    Result(Box<Type>, Box<Type>),
    /// A fixed-length heterogeneous product: `tuple<int, str>`. Always
    /// at least one element (there is no empty tuple).
    Tuple(Vec<Type>),
    /// Handle to a thread spawned with `spawn` / `thread::spawn`:
    /// `task<T>` joins to `result<T, str>`.
    Task(Box<Type>),
    /// A lambda/closure value: parameter types and return type.
    Function(Vec<Type>, Box<Type>),
    /// A named object schema declared with `json Name = { ... };`.
    Object(String),
    /// A user-declared `enum Name { A, B }`.
    Enum(String),
    /// An opaque host-defined type, registered by name from Rust
    /// (`Engine::register_host_type`). Nominal: only the same named
    /// host type is accepted where it is expected.
    Host(String),
    /// JavaScript code produced by calling an `@js` declaration.
    /// Opaque: the only useful operation is `serialize(..) -> str`.
    Js,
    /// The value of `typeof(x)` and of the type names `int`, `float`, `bool`, `str`
    /// when used as expressions (spec §11.2).
    Descriptor,
}

impl Type {
    pub fn from_primitive_name(name: &str) -> Option<Type> {
        Some(match name {
            "int" => Type::Int,
            "float" => Type::Float,
            "bool" => Type::Bool,
            "str" => Type::Str,
            "void" => Type::Void,
            "json" => Type::Json,
            "js" => Type::Js,
            _ => return None,
        })
    }

    pub fn is_numeric(&self) -> bool {
        matches!(self, Type::Int | Type::Float)
    }

    /// Can a value of type `other` be stored where `self` is expected?
    ///
    /// The only implicit numeric conversion in v0.2 is `int -> float` (spec
    /// §3.4). It is deliberately *not* applied inside generics: `vec<int>` is
    /// not a `vec<float>`. A dynamic `json` slot accepts any non-void value.
    /// `void` is never accepted anywhere.
    pub fn accepts(&self, other: &Type) -> bool {
        if *other == Type::Void {
            return false;
        }
        self == other || *self == Type::Json || matches!((self, other), (Type::Float, Type::Int))
    }
}

impl fmt::Display for Type {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Type::Int => f.write_str("int"),
            Type::Float => f.write_str("float"),
            Type::Bool => f.write_str("bool"),
            Type::Str => f.write_str("str"),
            Type::Void => f.write_str("void"),
            Type::Json => f.write_str("json"),
            Type::Js => f.write_str("js"),
            Type::Vec(t) => write!(f, "vec<{t}>"),
            Type::Option(t) => write!(f, "option<{t}>"),
            Type::Result(t, e) => write!(f, "result<{t}, {e}>"),
            Type::Task(t) => write!(f, "task<{t}>"),
            Type::Tuple(ts) => {
                let inner: Vec<String> = ts.iter().map(|t| t.to_string()).collect();
                write!(f, "tuple<{}>", inner.join(", "))
            }
            Type::Function(params, ret) => {
                let params: Vec<String> = params.iter().map(|p| p.to_string()).collect();
                write!(f, "fn({}) -> {ret}", params.join(", "))
            }
            Type::Object(name) | Type::Enum(name) | Type::Host(name) => f.write_str(name),
            Type::Descriptor => f.write_str("type"),
        }
    }
}

/// A resolved `enum Name { A, B(f64), C { x: int } }` declaration.
#[derive(Debug, Clone, PartialEq)]
pub struct EnumSchema {
    pub name: String,
    pub variants: Vec<VariantSchema>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct VariantSchema {
    pub name: String,
    pub fields: VariantFields,
}

/// The payload shape of one variant.
#[derive(Debug, Clone, PartialEq)]
pub enum VariantFields {
    /// No fields: `Red`
    Unit,
    /// Tuple-style fields in declaration order: `Circle(f64)`
    Tuple(Vec<Type>),
    /// Named-style fields in declaration order: `Rect { w: f64, h: f64 }`
    Named(Vec<(String, Type)>),
}

impl VariantSchema {
    pub fn is_unit(&self) -> bool {
        matches!(self.fields, VariantFields::Unit)
    }

    /// Field count (0 for a unit variant).
    pub fn arity(&self) -> usize {
        match &self.fields {
            VariantFields::Unit => 0,
            VariantFields::Tuple(ts) => ts.len(),
            VariantFields::Named(fs) => fs.len(),
        }
    }

    /// The declared type of a tuple-style field, if any.
    pub fn tuple_field(&self, i: usize) -> Option<&Type> {
        match &self.fields {
            VariantFields::Tuple(ts) => ts.get(i),
            _ => None,
        }
    }

    /// The declared type of a named-style field, if any.
    pub fn named_field(&self, name: &str) -> Option<&Type> {
        match &self.fields {
            VariantFields::Named(fs) => fs.iter().find(|(n, _)| n == name).map(|(_, t)| t),
            _ => None,
        }
    }

    pub fn is_named(&self) -> bool {
        matches!(self.fields, VariantFields::Named(_))
    }
}

/// A resolved `json Name = { ... };` declaration.
#[derive(Debug, Clone, PartialEq)]
pub struct ObjectSchema {
    pub name: String,
    pub fields: Vec<(String, Type)>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParamSig {
    pub name: String,
    pub ty: Type,
    pub has_default: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FnSig {
    pub name: String,
    pub params: Vec<ParamSig>,
    pub ret: Type,
}

impl FnSig {
    pub fn required_params(&self) -> usize {
        self.params.iter().filter(|p| !p.has_default).count()
    }
}
