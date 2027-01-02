//! The `json` type: parsing and printing real JSON text.
//!
//! At runtime a json value is just a [`Value`]: `Null`, `Bool`, `Int`/`Float`
//! (JSON numbers), `Str`, `Vec` (array) and `Object` (string -> value map).
//! Objects are `BTreeMap`s, so keys come out sorted and output is deterministic.

use std::collections::{BTreeMap, HashMap};

use crate::check::TypeInfo;
use crate::error::{Error, Result};
use crate::types::{Type, VariantFields};
use crate::value::{EnumPayload, Object, Value};

const MAX_DEPTH: usize = 128;

/// Parse JSON text into a [`Value`]. Integers that fit `i64` become `Int`,
/// every other number becomes `Float`.
pub fn parse(text: &str) -> Result<Value> {
    let mut p = Parser {
        chars: text.chars().collect(),
        pos: 0,
    };
    p.skip_ws();
    let value = p.value(0)?;
    p.skip_ws();
    if p.pos < p.chars.len() {
        return Err(p.err("trailing characters after the JSON value"));
    }
    Ok(value)
}

/// Compact JSON text for a value. `Option::None` becomes `null`; `void`,
/// `result` and type descriptors cannot be represented and are errors.
pub fn stringify(value: &Value) -> Result<String> {
    write_to_string(value, Layout::Compact)
}

/// Like [`stringify`] but with a space after `,` and `:` (used for display).
pub fn stringify_spaced(value: &Value) -> Result<String> {
    write_to_string(value, Layout::Spaced)
}

/// Indented, multi-line JSON (two spaces per level).
pub fn stringify_pretty(value: &Value) -> Result<String> {
    write_to_string(value, Layout::Pretty)
}

fn write_to_string(value: &Value, layout: Layout) -> Result<String> {
    let mut out = String::new();
    write_value(value, &mut out, 0, layout)?;
    Ok(out)
}

impl Value {
    /// Parse JSON text (see [`parse`]).
    pub fn from_json(text: &str) -> Result<Value> {
        parse(text)
    }

    /// Serialise to compact JSON text (see [`stringify`]).
    pub fn to_json(&self) -> Result<String> {
        stringify(self)
    }

    /// Serialise to indented JSON text (see [`stringify_pretty`]).
    pub fn to_json_pretty(&self) -> Result<String> {
        stringify_pretty(self)
    }

    /// Build a dynamic json object from key/value pairs.
    pub fn json_object<K, I>(pairs: I) -> Value
    where
        K: Into<String>,
        I: IntoIterator<Item = (K, Value)>,
    {
        Value::Object(Object {
            type_name: None,
            fields: pairs.into_iter().map(|(k, v)| (k.into(), v)).collect(),
        })
    }

    // ---- accessors (host-side convenience, serde_json-style) ----------------
    //
    // These are for Rust hosts reading values a script (or `from_json`)
    // produced. They return `None` on a type mismatch instead of erroring;
    // hosts that need field-named errors can layer them over `get`.

    /// Field `key` of an object value, if present.
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Object(o) => o.fields.get(key),
            _ => None,
        }
    }

    /// The fields of an object value, if it is one.
    pub fn as_object(&self) -> Option<&Object> {
        match self {
            Value::Object(o) => Some(o),
            _ => None,
        }
    }

    /// The items of an array value, if it is one.
    pub fn as_array(&self) -> Option<&Vec<Value>> {
        match self {
            Value::Vec(items) => Some(items),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(b) => Some(*b),
            _ => None,
        }
    }

    /// Integer value: accepts `Int` and integral `Float` in `i64` range.
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Value::Int(n) => Some(*n),
            Value::Float(x)
                if x.is_finite()
                    && x.fract() == 0.0
                    && *x >= i64::MIN as f64
                    && *x < -(i64::MIN as f64) =>
            {
                Some(*x as i64)
            }
            _ => None,
        }
    }

    /// Non-negative integer value: accepts `Int` and integral `Float`.
    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Value::Int(n) => u64::try_from(*n).ok(),
            Value::Float(x)
                if x.is_finite() && x.fract() == 0.0 && *x >= 0.0 && *x < u64::MAX as f64 =>
            {
                Some(*x as u64)
            }
            _ => None,
        }
    }

    /// Numeric value as `f64`: accepts `Int` and `Float`.
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Value::Int(n) => Some(*n as f64),
            Value::Float(x) => Some(*x),
            _ => None,
        }
    }

    // ---- fallible field accessors (host-side decoding) --------------------
    //
    // The `req_*`/`opt_*` companions to the infallible accessors above:
    // they turn "field missing / wrong type" into a structured host error
    // naming the field, which is what config/protocol decoders report.

    /// Required field `name` of an object value.
    pub fn field(&self, name: &str) -> Result<&Value> {
        match self {
            Value::Object(o) => o
                .fields
                .get(name)
                .ok_or_else(|| Error::host(format!("missing field `{name}`"))),
            other => Err(Error::host(format!(
                "expected an object, got {}",
                other.type_of()
            ))),
        }
    }

    /// Optional field `name`: missing or `null` reads as `None`.
    pub fn opt_field(&self, name: &str) -> Option<&Value> {
        match self.get(name) {
            Some(Value::Null) | None => None,
            Some(f) => Some(f),
        }
    }

    pub fn req_str(&self, name: &str) -> Result<String> {
        let f = self.field(name)?;
        f.as_str().map(str::to_string).ok_or_else(|| {
            Error::host(format!(
                "field `{name}`: expected a string, got {}",
                f.type_of()
            ))
        })
    }

    pub fn opt_str(&self, name: &str) -> Result<Option<String>> {
        match self.opt_field(name) {
            None => Ok(None),
            Some(f) => f.as_str().map(|s| Some(s.to_string())).ok_or_else(|| {
                Error::host(format!(
                    "field `{name}`: expected a string, got {}",
                    f.type_of()
                ))
            }),
        }
    }

    pub fn req_bool(&self, name: &str) -> Result<bool> {
        let f = self.field(name)?;
        f.as_bool().ok_or_else(|| {
            Error::host(format!(
                "field `{name}`: expected a bool, got {}",
                f.type_of()
            ))
        })
    }

    pub fn req_i64(&self, name: &str) -> Result<i64> {
        let f = self.field(name)?;
        f.as_i64().ok_or_else(|| {
            Error::host(format!(
                "field `{name}`: expected an integer, got {}",
                f.type_of()
            ))
        })
    }

    pub fn req_i32(&self, name: &str) -> Result<i32> {
        i32::try_from(self.req_i64(name)?)
            .map_err(|_| Error::host(format!("field `{name}` is out of range for i32")))
    }

    pub fn req_u32(&self, name: &str) -> Result<u32> {
        u32::try_from(self.req_i64(name)?)
            .map_err(|_| Error::host(format!("field `{name}` is out of range for u32")))
    }

    pub fn req_u64(&self, name: &str) -> Result<u64> {
        u64::try_from(self.req_i64(name)?)
            .map_err(|_| Error::host(format!("field `{name}` is out of range for u64")))
    }

    pub fn req_u8(&self, name: &str) -> Result<u8> {
        u8::try_from(self.req_i64(name)?)
            .map_err(|_| Error::host(format!("field `{name}` is out of range for u8")))
    }

    pub fn req_f64(&self, name: &str) -> Result<f64> {
        let f = self.field(name)?;
        f.as_f64().ok_or_else(|| {
            Error::host(format!(
                "field `{name}`: expected a number, got {}",
                f.type_of()
            ))
        })
    }

    /// Required array field `name`.
    pub fn req_array(&self, name: &str) -> Result<&Vec<Value>> {
        let f = self.field(name)?;
        f.as_array().ok_or_else(|| {
            Error::host(format!(
                "field `{name}`: expected an array, got {}",
                f.type_of()
            ))
        })
    }
}

// ---- Rust struct <-> json value conversion (host side) ----------------------
//
// `ToJsonValue`/`FromJsonValue` convert between a Rust type and the JSON
// subset of `Value` (`Null`/`Bool`/`Int`/`Float`/`Str`/`Vec`/`Object`).
// They are the borrowed, document-oriented counterparts of the owned
// script-boundary traits in `convert` (`IntoValue`/`FromValue`): encoding
// borrows (`&self`), decoding borrows the value (`&Value`), and errors use
// the `field \`name\`: expected …` wording of the accessors above.
//
// With the `derive` feature (on by default) both traits can be derived:
// `#[derive(ntek::ToJsonValue, ntek::FromJsonValue)]`. See `ntek-derive`.

/// Convert a Rust value into its JSON-shaped [`Value`].
pub trait ToJsonValue {
    fn to_json_value(&self) -> Value;
}

/// Convert a JSON-shaped [`Value`] into a Rust value.
pub trait FromJsonValue: Sized {
    fn from_json_value(v: &Value) -> Result<Self>;
}

/// Add `field \`name\`: ` context to an error that does not already carry
/// field context (nested decoders report their innermost field, so their
/// message is kept unchanged). Used by the derive macros.
#[doc(hidden)]
pub fn wrap_field_error(name: &str, e: Error) -> Error {
    if e.message.starts_with("field `") || e.message.starts_with("missing field `") {
        e
    } else {
        Error {
            kind: e.kind,
            message: format!("field `{name}`: {}", e.message),
            span: e.span,
            module: e.module,
            trace: e.trace,
        }
    }
}

fn expected(expected: &str, v: &Value) -> Error {
    Error::host(format!("expected {expected}, got {}", v.type_of()))
}

impl ToJsonValue for Value {
    fn to_json_value(&self) -> Value {
        self.clone()
    }
}
impl FromJsonValue for Value {
    fn from_json_value(v: &Value) -> Result<Self> {
        Ok(v.clone())
    }
}

impl ToJsonValue for String {
    fn to_json_value(&self) -> Value {
        Value::Str(self.as_str().into())
    }
}
impl FromJsonValue for String {
    fn from_json_value(v: &Value) -> Result<Self> {
        match v {
            Value::Str(s) => Ok(s.to_string()),
            other => Err(expected("a string", other)),
        }
    }
}
impl ToJsonValue for &str {
    fn to_json_value(&self) -> Value {
        Value::Str((*self).into())
    }
}

impl ToJsonValue for bool {
    fn to_json_value(&self) -> Value {
        Value::Bool(*self)
    }
}
impl FromJsonValue for bool {
    fn from_json_value(v: &Value) -> Result<Self> {
        match v {
            Value::Bool(b) => Ok(*b),
            other => Err(expected("a bool", other)),
        }
    }
}

macro_rules! int_json_impls {
    ($($t:ty),* $(,)?) => {$(
        impl ToJsonValue for $t {
            fn to_json_value(&self) -> Value {
                // `as` truncation matches hand-written codecs for the
                // (JSON-unrepresentable) values above `i64::MAX`.
                Value::Int(*self as i64)
            }
        }
        impl FromJsonValue for $t {
            fn from_json_value(v: &Value) -> Result<Self> {
                v.as_i64()
                    .and_then(|n| <$t>::try_from(n).ok())
                    .ok_or_else(|| expected("an integer", v))
            }
        }
    )*};
}
int_json_impls!(i8, i16, i32, i64, isize, u8, u16, u32, u64, usize);

macro_rules! float_json_impls {
    ($($t:ty),* $(,)?) => {$(
        impl ToJsonValue for $t {
            fn to_json_value(&self) -> Value {
                Value::Float(*self as f64)
            }
        }
        impl FromJsonValue for $t {
            fn from_json_value(v: &Value) -> Result<Self> {
                v.as_f64()
                    .map(|x| x as $t)
                    .ok_or_else(|| expected("a number", v))
            }
        }
    )*};
}
float_json_impls!(f32, f64);

impl ToJsonValue for () {
    fn to_json_value(&self) -> Value {
        Value::Null
    }
}
impl FromJsonValue for () {
    fn from_json_value(v: &Value) -> Result<Self> {
        match v {
            Value::Null | Value::Void => Ok(()),
            other => Err(expected("null", other)),
        }
    }
}

impl<T: ToJsonValue> ToJsonValue for Vec<T> {
    fn to_json_value(&self) -> Value {
        Value::Vec(self.iter().map(ToJsonValue::to_json_value).collect())
    }
}
impl<T: FromJsonValue> FromJsonValue for Vec<T> {
    fn from_json_value(v: &Value) -> Result<Self> {
        match v.as_array() {
            Some(items) => items.iter().map(T::from_json_value).collect(),
            None => Err(expected("an array", v)),
        }
    }
}

impl<T: ToJsonValue> ToJsonValue for [T] {
    fn to_json_value(&self) -> Value {
        Value::Vec(self.iter().map(ToJsonValue::to_json_value).collect())
    }
}
impl<T: FromJsonValue, const N: usize> FromJsonValue for [T; N] {
    fn from_json_value(v: &Value) -> Result<Self> {
        let items: Vec<T> = Vec::from_json_value(v)?;
        let got = items.len();
        items
            .try_into()
            .map_err(|_| Error::host(format!("expected an array of {N} element(s), got {got}")))
    }
}

impl<T: ToJsonValue> ToJsonValue for Option<T> {
    fn to_json_value(&self) -> Value {
        match self {
            Some(inner) => inner.to_json_value(),
            None => Value::Null,
        }
    }
}
impl<T: FromJsonValue> FromJsonValue for Option<T> {
    fn from_json_value(v: &Value) -> Result<Self> {
        match v {
            Value::Null => Ok(None),
            other => T::from_json_value(other).map(Some),
        }
    }
}

macro_rules! map_json_impls {
    ($map:ident) => {
        impl<T: ToJsonValue> ToJsonValue for $map<String, T> {
            fn to_json_value(&self) -> Value {
                Value::Object(Object {
                    type_name: None,
                    fields: self
                        .iter()
                        .map(|(k, v)| (k.clone(), v.to_json_value()))
                        .collect(),
                })
            }
        }
        impl<T: FromJsonValue> FromJsonValue for $map<String, T> {
            fn from_json_value(v: &Value) -> Result<Self> {
                match v {
                    Value::Object(o) => o
                        .fields
                        .iter()
                        .map(|(k, f)| T::from_json_value(f).map(|t| (k.clone(), t)))
                        .collect(),
                    other => Err(expected("an object", other)),
                }
            }
        }
    };
}
map_json_impls!(BTreeMap);
map_json_impls!(HashMap);

// ---- parser ---------------------------------------------------------------

struct Parser {
    chars: Vec<char>,
    pos: usize,
}

impl Parser {
    fn err(&self, msg: &str) -> Error {
        Error::runtime(
            format!("invalid JSON: {msg} at position {}", self.pos),
            None,
        )
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += 1;
        Some(c)
    }

    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(' ' | '\t' | '\n' | '\r')) {
            self.pos += 1;
        }
    }

    fn expect(&mut self, c: char) -> Result<()> {
        if self.peek() == Some(c) {
            self.pos += 1;
            Ok(())
        } else {
            Err(self.err(&format!("expected `{c}`")))
        }
    }

    fn literal(&mut self, word: &str, value: Value) -> Result<Value> {
        for expected in word.chars() {
            if self.bump() != Some(expected) {
                return Err(self.err("invalid literal"));
            }
        }
        Ok(value)
    }

    fn value(&mut self, depth: usize) -> Result<Value> {
        if depth > MAX_DEPTH {
            return Err(self.err("nesting is too deep"));
        }
        match self.peek() {
            Some('{') => self.object(depth),
            Some('[') => self.array(depth),
            Some('"') => Ok(Value::Str(self.string()?.into())),
            Some('t') => self.literal("true", Value::Bool(true)),
            Some('f') => self.literal("false", Value::Bool(false)),
            Some('n') => self.literal("null", Value::Null),
            Some(c) if c == '-' || c.is_ascii_digit() => self.number(),
            Some(c) => Err(self.err(&format!("unexpected character `{c}`"))),
            None => Err(self.err("unexpected end of input")),
        }
    }

    fn object(&mut self, depth: usize) -> Result<Value> {
        self.expect('{')?;
        let mut fields = BTreeMap::new();
        self.skip_ws();
        if self.peek() == Some('}') {
            self.pos += 1;
            return Ok(Value::Object(Object {
                type_name: None,
                fields,
            }));
        }
        loop {
            self.skip_ws();
            if self.peek() != Some('"') {
                return Err(self.err("expected a string key"));
            }
            let key = self.string()?;
            self.skip_ws();
            self.expect(':')?;
            self.skip_ws();
            let v = self.value(depth + 1)?;
            fields.insert(key, v);
            self.skip_ws();
            match self.bump() {
                Some(',') => continue,
                Some('}') => break,
                _ => return Err(self.err("expected `,` or `}`")),
            }
        }
        Ok(Value::Object(Object {
            type_name: None,
            fields,
        }))
    }

    fn array(&mut self, depth: usize) -> Result<Value> {
        self.expect('[')?;
        let mut items = Vec::new();
        self.skip_ws();
        if self.peek() == Some(']') {
            self.pos += 1;
            return Ok(Value::Vec(items));
        }
        loop {
            self.skip_ws();
            items.push(self.value(depth + 1)?);
            self.skip_ws();
            match self.bump() {
                Some(',') => continue,
                Some(']') => break,
                _ => return Err(self.err("expected `,` or `]`")),
            }
        }
        Ok(Value::Vec(items))
    }

    fn string(&mut self) -> Result<String> {
        self.expect('"')?;
        let mut out = String::new();
        loop {
            match self.bump() {
                None => return Err(self.err("unterminated string")),
                Some('"') => return Ok(out),
                Some('\\') => match self.bump() {
                    Some('"') => out.push('"'),
                    Some('\\') => out.push('\\'),
                    Some('/') => out.push('/'),
                    Some('b') => out.push('\u{8}'),
                    Some('f') => out.push('\u{c}'),
                    Some('n') => out.push('\n'),
                    Some('r') => out.push('\r'),
                    Some('t') => out.push('\t'),
                    Some('u') => {
                        let c = self.unicode_escape()?;
                        out.push(c);
                    }
                    _ => return Err(self.err("invalid escape sequence")),
                },
                Some(c) if (c as u32) < 0x20 => {
                    return Err(self.err("control character in string"));
                }
                Some(c) => out.push(c),
            }
        }
    }

    fn hex4(&mut self) -> Result<u32> {
        let mut n = 0u32;
        for _ in 0..4 {
            let c = self
                .bump()
                .ok_or_else(|| self.err("truncated \\u escape"))?;
            let d = c
                .to_digit(16)
                .ok_or_else(|| self.err("invalid \\u escape"))?;
            n = n * 16 + d;
        }
        Ok(n)
    }

    fn unicode_escape(&mut self) -> Result<char> {
        let hi = self.hex4()?;
        if (0xD800..0xDC00).contains(&hi) {
            if self.bump() != Some('\\') || self.bump() != Some('u') {
                return Err(self.err("unpaired surrogate"));
            }
            let lo = self.hex4()?;
            if !(0xDC00..0xE000).contains(&lo) {
                return Err(self.err("invalid surrogate pair"));
            }
            let cp = 0x10000 + ((hi - 0xD800) << 10) + (lo - 0xDC00);
            char::from_u32(cp).ok_or_else(|| self.err("invalid code point"))
        } else {
            char::from_u32(hi).ok_or_else(|| self.err("invalid code point"))
        }
    }

    fn digits(&mut self) -> bool {
        let start = self.pos;
        while matches!(self.peek(), Some(c) if c.is_ascii_digit()) {
            self.pos += 1;
        }
        self.pos > start
    }

    fn number(&mut self) -> Result<Value> {
        let start = self.pos;
        if self.peek() == Some('-') {
            self.pos += 1;
        }
        match self.peek() {
            Some('0') => self.pos += 1,
            Some(c) if c.is_ascii_digit() => {
                self.digits();
            }
            _ => return Err(self.err("invalid number")),
        }
        let mut is_float = false;
        if self.peek() == Some('.') {
            is_float = true;
            self.pos += 1;
            if !self.digits() {
                return Err(self.err("invalid number"));
            }
        }
        if matches!(self.peek(), Some('e' | 'E')) {
            is_float = true;
            self.pos += 1;
            if matches!(self.peek(), Some('+' | '-')) {
                self.pos += 1;
            }
            if !self.digits() {
                return Err(self.err("invalid number"));
            }
        }
        let text: String = self.chars[start..self.pos].iter().collect();
        if !is_float {
            if let Ok(n) = text.parse::<i64>() {
                return Ok(Value::Int(n));
            }
        }
        let x: f64 = text.parse().map_err(|_| self.err("invalid number"))?;
        if !x.is_finite() {
            return Err(self.err("number is out of range"));
        }
        Ok(Value::Float(x))
    }
}

// ---- writer ---------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum Layout {
    Compact,
    Spaced,
    Pretty,
}

fn newline(out: &mut String, depth: usize) {
    out.push('\n');
    for _ in 0..depth {
        out.push_str("  ");
    }
}

fn write_value(v: &Value, out: &mut String, depth: usize, layout: Layout) -> Result<()> {
    if depth > MAX_DEPTH {
        return Err(Error::runtime("value is nested too deeply for JSON", None));
    }
    match v {
        Value::Null | Value::Option(None) => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Int(n) => out.push_str(&n.to_string()),
        Value::Float(x) => {
            if !x.is_finite() {
                return Err(Error::runtime(
                    "NaN and infinity cannot be written as JSON",
                    None,
                ));
            }
            if x.fract() == 0.0 && x.abs() < 1e15 {
                out.push_str(&format!("{x:.1}"));
            } else {
                out.push_str(&x.to_string());
            }
        }
        Value::Str(s) => write_string(s, out),
        // A unit variant is written as the bare variant name; a data
        // variant as a tagged object: `{"Circle": 1.5}` (one tuple
        // field), `{"Circle": [1, 2]}` (several), or
        // `{"Circle": {"w": 1}}` (named fields).
        Value::Enum(_, variant, payload) => {
            let unit = matches!(&**payload, EnumPayload::Tuple(items) if items.is_empty());
            if unit {
                write_string(variant, out);
            } else {
                out.push('{');
                if layout == Layout::Pretty {
                    newline(out, depth + 1);
                }
                write_string(variant, out);
                out.push(':');
                if layout != Layout::Compact {
                    out.push(' ');
                }
                match &**payload {
                    EnumPayload::Tuple(items) if items.len() == 1 => {
                        write_value(&items[0], out, depth + 1, layout)?;
                    }
                    EnumPayload::Tuple(items) => {
                        out.push('[');
                        for (i, item) in items.iter().enumerate() {
                            if i > 0 {
                                out.push(',');
                                if layout == Layout::Spaced {
                                    out.push(' ');
                                }
                            }
                            if layout == Layout::Pretty {
                                newline(out, depth + 2);
                            }
                            write_value(item, out, depth + 2, layout)?;
                        }
                        if layout == Layout::Pretty && !items.is_empty() {
                            newline(out, depth + 1);
                        }
                        out.push(']');
                    }
                    EnumPayload::Named(fs) => {
                        out.push('{');
                        for (i, (k, val)) in fs.iter().enumerate() {
                            if i > 0 {
                                out.push(',');
                                if layout == Layout::Spaced {
                                    out.push(' ');
                                }
                            }
                            if layout == Layout::Pretty {
                                newline(out, depth + 2);
                            }
                            write_string(k, out);
                            out.push(':');
                            if layout != Layout::Compact {
                                out.push(' ');
                            }
                            write_value(val, out, depth + 2, layout)?;
                        }
                        if layout == Layout::Pretty && !fs.is_empty() {
                            newline(out, depth + 1);
                        }
                        out.push('}');
                    }
                }
                if layout == Layout::Pretty {
                    newline(out, depth);
                }
                out.push('}');
            }
        }
        Value::Host(h) => {
            return Err(Error::runtime(
                format!(
                    "host value of type `{}` cannot be serialized to JSON",
                    h.type_name()
                ),
                None,
            ));
        }
        Value::Js(v) => {
            return Err(Error::runtime(
                format!(
                    "js value `{}` cannot be serialized to JSON; use `serialize(..)` to render it as JavaScript source",
                    v.name
                ),
                None,
            ));
        }
        Value::Deferred { name, .. } => {
            return Err(Error::runtime(
                format!("deferred call `{name}(...)` cannot be serialized to JSON"),
                None,
            ));
        }
        // Tuples serialize as JSON arrays.
        Value::Vec(items) | Value::Tuple(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                    if layout == Layout::Spaced {
                        out.push(' ');
                    }
                }
                if layout == Layout::Pretty {
                    newline(out, depth + 1);
                }
                write_value(item, out, depth + 1, layout)?;
            }
            if layout == Layout::Pretty && !items.is_empty() {
                newline(out, depth);
            }
            out.push(']');
        }
        Value::Object(obj) => {
            out.push('{');
            for (i, (k, val)) in obj.fields.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                    if layout == Layout::Spaced {
                        out.push(' ');
                    }
                }
                if layout == Layout::Pretty {
                    newline(out, depth + 1);
                }
                write_string(k, out);
                out.push(':');
                if layout != Layout::Compact {
                    out.push(' ');
                }
                write_value(val, out, depth + 1, layout)?;
            }
            if layout == Layout::Pretty && !obj.fields.is_empty() {
                newline(out, depth);
            }
            out.push('}');
        }
        Value::Option(Some(inner)) => write_value(inner, out, depth + 1, layout)?,
        Value::Void | Value::Result(_) | Value::Type(_) | Value::Function(_) | Value::Task(_) => {
            return Err(Error::runtime(
                format!("a `{}` value cannot be written as JSON", v.type_of()),
                None,
            ));
        }
    }
    Ok(())
}

fn write_string(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

// ---- decoding json into a declared type -------------------------------------------

/// Convert a json value into the shape of `ty`, checking everything.
///
/// - `int` needs an integer; `float` accepts integers and floats
/// - `option<T>` accepts `null` (and a missing object field) as `none`
/// - a schema needs every field (except `option` ones); extra keys are ignored
/// - errors carry a path such as `$.address.city` or `$.tags[2]`
pub fn decode(value: &Value, ty: &Type, info: &TypeInfo) -> std::result::Result<Value, String> {
    decode_at(value, ty, info, "$", 0)
}

fn describe(v: &Value) -> String {
    match v {
        Value::Null | Value::Option(None) => "null".to_string(),
        Value::Vec(_) => "array".to_string(),
        Value::Tuple(_) => "tuple".to_string(),
        Value::Object(_) => "object".to_string(),
        other => other.type_of().to_string(),
    }
}

fn decode_at(
    v: &Value,
    ty: &Type,
    info: &TypeInfo,
    path: &str,
    depth: usize,
) -> std::result::Result<Value, String> {
    if depth > MAX_DEPTH {
        return Err(format!("{path}: nesting is too deep"));
    }
    let mismatch = |expected: &str| format!("{path}: expected {expected}, found {}", describe(v));
    match ty {
        Type::Json => Ok(v.clone()),
        Type::Int => match v {
            Value::Int(_) => Ok(v.clone()),
            _ => Err(mismatch("int")),
        },
        Type::Float => match v {
            Value::Float(_) => Ok(v.clone()),
            Value::Int(n) => Ok(Value::Float(*n as f64)),
            _ => Err(mismatch("float")),
        },
        Type::Bool => match v {
            Value::Bool(_) => Ok(v.clone()),
            _ => Err(mismatch("bool")),
        },
        Type::Str => match v {
            Value::Str(_) => Ok(v.clone()),
            _ => Err(mismatch("str")),
        },
        Type::Vec(inner) => match v {
            Value::Vec(items) => {
                let mut out = Vec::with_capacity(items.len());
                for (i, item) in items.iter().enumerate() {
                    out.push(decode_at(
                        item,
                        inner,
                        info,
                        &format!("{path}[{i}]"),
                        depth + 1,
                    )?);
                }
                Ok(Value::Vec(out))
            }
            _ => Err(mismatch("array")),
        },
        Type::Tuple(slots) => match v {
            Value::Vec(items) | Value::Tuple(items) if items.len() == slots.len() => {
                let mut out = Vec::with_capacity(items.len());
                for (i, item) in items.iter().enumerate() {
                    out.push(decode_at(
                        item,
                        &slots[i],
                        info,
                        &format!("{path}[{i}]"),
                        depth + 1,
                    )?);
                }
                Ok(Value::Tuple(out))
            }
            Value::Vec(items) | Value::Tuple(items) => Err(format!(
                "{path}: expected a tuple of {} element(s), found {}",
                slots.len(),
                items.len()
            )),
            _ => Err(mismatch(&format!("a tuple of {} element(s)", slots.len()))),
        },
        Type::Option(inner) => match v {
            Value::Null | Value::Option(None) => Ok(Value::Option(None)),
            _ => Ok(Value::Option(Some(Box::new(decode_at(
                v,
                inner,
                info,
                path,
                depth + 1,
            )?)))),
        },
        Type::Object(name) => {
            let Some(schema) = info.objects.get(name) else {
                return Err(format!("{path}: unknown type `{name}`"));
            };
            let Value::Object(obj) = v else {
                return Err(mismatch(&format!("object `{name}`")));
            };
            let mut fields = BTreeMap::new();
            for (fname, fty) in &schema.fields {
                match obj.fields.get(fname) {
                    Some(fv) => {
                        let child = format!("{path}.{fname}");
                        fields.insert(fname.clone(), decode_at(fv, fty, info, &child, depth + 1)?);
                    }
                    None => match fty {
                        Type::Option(_) => {
                            fields.insert(fname.clone(), Value::Option(None));
                        }
                        _ => return Err(format!("{path}: missing field `{fname}`")),
                    },
                }
            }
            Ok(Value::Object(Object {
                type_name: Some(name.clone()),
                fields,
            }))
        }
        Type::Enum(name) => {
            let Some(schema) = info.enums.get(name) else {
                return Err(format!("{path}: unknown enum `{name}`"));
            };
            let variant_list = || {
                schema
                    .variants
                    .iter()
                    .map(|x| x.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            match v {
                Value::Str(s) => {
                    let Some(vs) = schema.variants.iter().find(|x| x.name == *s) else {
                        return Err(format!(
                            "{path}: `{s}` is not a variant of `{name}` (expected one of: {})",
                            variant_list()
                        ));
                    };
                    if !vs.is_unit() {
                        return Err(format!(
                            "{path}: variant `{s}` of `{name}` carries data; expected a tagged object"
                        ));
                    }
                    Ok(Value::Enum(
                        name.clone(),
                        s.to_string(),
                        Box::new(EnumPayload::Tuple(Vec::new())),
                    ))
                }
                Value::Enum(en, _, _) if en == name => Ok(v.clone()),
                Value::Object(obj) => {
                    // Tagged object: exactly one key naming the variant.
                    let mut it = obj.fields.iter();
                    let Some((variant_name, inner)) = it.next() else {
                        return Err(format!("{path}: an empty object is not a `{name}` value"));
                    };
                    if it.next().is_some() {
                        return Err(format!(
                            "{path}: a tagged enum object has exactly one key"
                        ));
                    }
                    let Some(vs) = schema.variants.iter().find(|x| &x.name == variant_name)
                    else {
                        return Err(format!(
                            "{path}: `{variant_name}` is not a variant of `{name}` (expected one of: {})",
                            variant_list()
                        ));
                    };
                    match (&vs.fields, inner) {
                        // Array form: `{"Pair": [1, "x"]}`. A JSON array
                        // is a `Value::Vec`; a script-built tuple also
                        // decodes. Covers the single-field form too.
                        (VariantFields::Tuple(ts), Value::Vec(items) | Value::Tuple(items))
                            if ts.len() == items.len() =>
                        {
                            let mut out = Vec::with_capacity(items.len());
                            for (item, t) in items.iter().zip(ts.iter()) {
                                out.push(decode_at(item, t, info, path, depth + 1)?);
                            }
                            Ok(Value::Enum(
                                name.clone(),
                                variant_name.clone(),
                                Box::new(EnumPayload::Tuple(out)),
                            ))
                        }
                        (VariantFields::Tuple(ts), _) if ts.len() == 1 => {
                            // Newtype form: the bare value.
                            let d = decode_at(inner, &ts[0], info, path, depth + 1)?;
                            Ok(Value::Enum(
                                name.clone(),
                                variant_name.clone(),
                                Box::new(EnumPayload::Tuple(vec![d])),
                            ))
                        }
                        (VariantFields::Tuple(ts), _) => Err(format!(
                            "{path}: variant `{variant_name}` of `{name}` expects {} value(s)",
                            ts.len()
                        )),
                        (VariantFields::Named(fs), Value::Object(fobj)) => {
                            let mut out = Vec::with_capacity(fs.len());
                            for (fname, fty) in fs {
                                let Some(fv) = fobj
                                    .fields
                                    .iter()
                                    .find(|(k, _)| **k == *fname)
                                    .map(|(_, v)| v)
                                else {
                                    return Err(format!(
                                        "{path}: variant `{variant_name}` is missing field `{fname}`"
                                    ));
                                };
                                out.push((
                                    fname.clone(),
                                    decode_at(fv, fty, info, path, depth + 1)?,
                                ));
                            }
                            Ok(Value::Enum(
                                name.clone(),
                                variant_name.clone(),
                                Box::new(EnumPayload::Named(out)),
                            ))
                        }
                        (VariantFields::Named(fs), _) => Err(format!(
                            "{path}: variant `{variant_name}` of `{name}` expects an object with fields {}",
                            fs.iter()
                                .map(|(n, _)| n.as_str())
                                .collect::<Vec<_>>()
                                .join(", ")
                        )),
                        (VariantFields::Unit, _) => Err(format!(
                            "{path}: variant `{variant_name}` carries no data"
                        )),
                    }
                }
                _ => Err(mismatch(&format!(
                    "a variant name of `{name}`, or a tagged object"
                ))),
            }
        }
        Type::Result(..)
        | Type::Void
        | Type::Descriptor
        | Type::Function(..)
        | Type::Task(..)
        | Type::Host(..)
        | Type::Js => Err(format!("{path}: cannot decode into `{ty}`")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accessors() {
        let v = Value::from_json(
            r#"{"name":"Ann","age":30,"ratio":2.0,"half":2.5,"neg":-1,"ok":true,"tags":["a"]}"#,
        )
        .unwrap();
        assert_eq!(v.get("name").and_then(Value::as_str), Some("Ann"));
        assert_eq!(v.get("age").and_then(Value::as_i64), Some(30));
        assert_eq!(v.get("age").and_then(Value::as_u64), Some(30));
        assert_eq!(v.get("age").and_then(Value::as_f64), Some(30.0));
        // integral floats count as integers; fractional ones do not
        assert_eq!(v.get("ratio").and_then(Value::as_i64), Some(2));
        assert_eq!(v.get("half").and_then(Value::as_i64), None);
        assert_eq!(v.get("half").and_then(Value::as_f64), Some(2.5));
        assert_eq!(v.get("neg").and_then(Value::as_i64), Some(-1));
        assert_eq!(v.get("neg").and_then(Value::as_u64), None);
        assert_eq!(v.get("ok").and_then(Value::as_bool), Some(true));
        assert_eq!(v.get("name").and_then(Value::as_bool), None);
        assert_eq!(
            v.get("tags").and_then(Value::as_array).map(|a| a.len()),
            Some(1)
        );
        assert!(v.as_object().is_some());
        assert!(v.as_array().is_none());
        // mismatches and missing keys are None, never panics
        assert_eq!(v.get("missing"), None);
        assert_eq!(Value::Int(1).get("name"), None);
        assert_eq!(Value::Str("x".into()).as_str(), Some("x"));
        assert_eq!(Value::Null.as_str(), None);
        assert_eq!(Value::Bool(true).as_i64(), None);
    }

    #[test]
    fn fallible_accessors() {
        let v = Value::from_json(
            r#"{"name":"Ann","age":30,"ratio":2.5,"bad":"x","items":[1,2],"opt":null}"#,
        )
        .unwrap();
        assert_eq!(v.req_str("name").unwrap(), "Ann");
        assert_eq!(v.req_i64("age").unwrap(), 30);
        assert_eq!(v.req_i32("age").unwrap(), 30);
        assert_eq!(v.req_u32("age").unwrap(), 30);
        assert_eq!(v.req_u8("age").unwrap(), 30);
        assert_eq!(v.req_f64("ratio").unwrap(), 2.5);
        assert_eq!(v.req_array("items").unwrap().len(), 2);
        assert_eq!(v.field("name").unwrap().as_str(), Some("Ann"));
        // optional: missing and null both read as None
        assert_eq!(v.opt_str("missing").unwrap(), None);
        assert_eq!(v.opt_str("opt").unwrap(), None);
        assert_eq!(v.opt_str("name").unwrap().as_deref(), Some("Ann"));
        assert!(v.opt_field("opt").is_none());
        assert!(v.opt_field("name").is_some());
        // errors name the field and the expected kind
        let e = v.req_str("missing").unwrap_err();
        assert!(e.message.contains("missing field `missing`"), "{e}");
        let e = v.req_i64("bad").unwrap_err();
        assert!(
            e.message.contains("field `bad`: expected an integer"),
            "{e}"
        );
        let e = v.req_str("age").unwrap_err();
        assert!(e.message.contains("expected a string"), "{e}");
        let e = Value::Int(1).field("x").unwrap_err();
        assert!(e.message.contains("expected an object"), "{e}");
    }

    #[test]
    fn json_value_blanket_impls() {
        // Vec / Option<T> / map round-trips through the trait pair
        let v = vec!["a".to_string(), "b".to_string()];
        let encoded = v.to_json_value();
        assert_eq!(encoded, Value::from_json(r#"["a","b"]"#).unwrap());
        assert_eq!(Vec::<String>::from_json_value(&encoded).unwrap(), v);

        let none: Option<String> = None;
        assert_eq!(none.to_json_value(), Value::Null);
        assert_eq!(
            Option::<String>::from_json_value(&Value::Null).unwrap(),
            None
        );

        let mut map = BTreeMap::new();
        map.insert("x".to_string(), 3i32);
        let encoded = map.to_json_value();
        assert_eq!(encoded, Value::from_json(r#"{"x":3}"#).unwrap());
        assert_eq!(
            BTreeMap::<String, i32>::from_json_value(&encoded).unwrap(),
            map
        );

        // range-checked scalar decode
        assert!(u8::from_json_value(&Value::Int(300)).is_err());
        assert_eq!(u8::from_json_value(&Value::Int(3)).unwrap(), 3);
        // Value passes through untouched
        let raw = Value::from_json(r#"{"k":[1,2]}"#).unwrap();
        assert_eq!(raw.to_json_value(), raw);
        assert_eq!(Value::from_json_value(&raw).unwrap(), raw);
    }
}

#[cfg(all(test, feature = "derive"))]
mod derive_tests {
    use super::*;
    use crate::{FromJsonValue, ToJsonValue};

    #[derive(Debug, PartialEq, ToJsonValue, FromJsonValue)]
    #[ntek(rename_all = "camelCase")]
    struct PixelImage {
        width: u32,
        color_space: String,
    }

    #[derive(Debug, PartialEq, ToJsonValue, FromJsonValue)]
    #[ntek(rename_all = "lowercase")]
    enum CaptureSource {
        Selection,
        Subject,
        Layer,
    }

    #[derive(Debug, PartialEq, ToJsonValue, FromJsonValue)]
    #[ntek(tag = "kind", rename_all = "lowercase")]
    enum PlaceSource {
        Pixels { image: PixelImage },
        File { path: String },
    }

    #[derive(Debug, PartialEq, ToJsonValue, FromJsonValue)]
    #[ntek(tag = "kind", rename_all = "lowercase")]
    enum LayerRef {
        Active,
        Id {
            #[ntek(rename = "layerId")]
            layer_id: u32,
        },
    }

    #[derive(Debug, PartialEq, ToJsonValue, FromJsonValue)]
    struct AdjustParams {
        channel: String,
        delta: i32,
        range: Option<String>,
    }

    fn default_upscale() -> bool {
        true
    }

    #[derive(Debug, PartialEq, ToJsonValue, FromJsonValue)]
    struct ConfigItem {
        name: String,
        #[ntek(default)]
        prompts: Vec<String>,
        #[ntek(default = "default_upscale")]
        upscale: bool,
    }

    #[derive(Debug, PartialEq, ToJsonValue, FromJsonValue)]
    struct Wrapper {
        id: u64,
    }

    #[derive(Debug, PartialEq, ToJsonValue, FromJsonValue)]
    struct ResponseLike {
        #[ntek(null)]
        id: Option<String>,
        result: Option<i32>,
    }

    #[test]
    fn struct_camel_case_roundtrip() {
        let img = PixelImage {
            width: 4,
            color_space: "srgb".into(),
        };
        let encoded = img.to_json_value();
        assert_eq!(
            encoded,
            Value::from_json(r#"{"width":4,"colorSpace":"srgb"}"#).unwrap()
        );
        assert_eq!(PixelImage::from_json_value(&encoded).unwrap(), img);
        // missing required field names the field
        let e =
            PixelImage::from_json_value(&Value::from_json(r#"{"width":4}"#).unwrap()).unwrap_err();
        assert!(e.message.contains("missing field `colorSpace`"), "{e}");
        // wrong type names the field and the expected kind
        let e = PixelImage::from_json_value(
            &Value::from_json(r#"{"width":"x","colorSpace":"srgb"}"#).unwrap(),
        )
        .unwrap_err();
        assert!(
            e.message.contains("field `width`: expected an integer"),
            "{e}"
        );
    }

    #[test]
    fn unit_enum_is_its_wire_name() {
        assert_eq!(
            CaptureSource::Subject.to_json_value(),
            Value::Str("subject".into())
        );
        assert_eq!(
            CaptureSource::from_json_value(&Value::Str("layer".into())).unwrap(),
            CaptureSource::Layer
        );
        assert!(CaptureSource::from_json_value(&Value::Str("nope".into())).is_err());
        assert!(CaptureSource::from_json_value(&Value::Int(1)).is_err());
    }

    #[test]
    fn tagged_enums_roundtrip() {
        let p = PlaceSource::Pixels {
            image: PixelImage {
                width: 1,
                color_space: "srgb".into(),
            },
        };
        let encoded = p.to_json_value();
        assert_eq!(
            encoded,
            Value::from_json(r#"{"kind":"pixels","image":{"width":1,"colorSpace":"srgb"}}"#)
                .unwrap()
        );
        assert_eq!(PlaceSource::from_json_value(&encoded).unwrap(), p);

        let f = PlaceSource::File {
            path: "x.psd".into(),
        };
        assert_eq!(PlaceSource::from_json_value(&f.to_json_value()).unwrap(), f);

        let id = LayerRef::Id { layer_id: 7 };
        assert_eq!(
            id.to_json_value(),
            Value::from_json(r#"{"kind":"id","layerId":7}"#).unwrap()
        );
        assert_eq!(LayerRef::from_json_value(&id.to_json_value()).unwrap(), id);
        assert_eq!(
            LayerRef::from_json_value(&LayerRef::Active.to_json_value()).unwrap(),
            LayerRef::Active
        );
        let e =
            LayerRef::from_json_value(&Value::from_json(r#"{"kind":"wat"}"#).unwrap()).unwrap_err();
        assert!(e.message.contains("unknown variant `wat`"), "{e}");
    }

    #[test]
    fn option_fields_skip_when_none() {
        let a = AdjustParams {
            channel: "hue".into(),
            delta: -1,
            range: None,
        };
        let encoded = a.to_json_value();
        assert_eq!(
            encoded,
            Value::from_json(r#"{"channel":"hue","delta":-1}"#).unwrap()
        );
        assert_eq!(AdjustParams::from_json_value(&encoded).unwrap(), a);
        // missing and explicit null both decode as None
        assert_eq!(
            AdjustParams::from_json_value(
                &Value::from_json(r#"{"channel":"hue","delta":1,"range":null}"#).unwrap()
            )
            .unwrap()
            .range,
            None
        );
    }

    #[test]
    fn defaults_fill_missing_fields() {
        let c = ConfigItem::from_json_value(&Value::from_json(r#"{"name":"x"}"#).unwrap()).unwrap();
        assert_eq!(
            c,
            ConfigItem {
                name: "x".into(),
                prompts: vec![],
                upscale: true
            }
        );
        // present values win over defaults
        let c = ConfigItem::from_json_value(
            &Value::from_json(r#"{"name":"x","upscale":false,"prompts":["a"]}"#).unwrap(),
        )
        .unwrap();
        assert_eq!(c.prompts, vec!["a".to_string()]);
        assert!(!c.upscale);
        // u64 field (HelloParams-shaped)
        assert_eq!(
            Wrapper { id: 9 }.to_json_value(),
            Value::from_json(r#"{"id":9}"#).unwrap()
        );
    }

    #[test]
    fn null_attr_encodes_none_as_explicit_null() {
        let r = ResponseLike {
            id: None,
            result: Some(3),
        };
        assert_eq!(
            r.to_json_value(),
            Value::from_json(r#"{"id":null,"result":3}"#).unwrap()
        );
        // the other Option field is still omitted when None
        let r = ResponseLike {
            id: Some("r1".into()),
            result: None,
        };
        assert_eq!(
            r.to_json_value(),
            Value::from_json(r#"{"id":"r1"}"#).unwrap()
        );
        assert_eq!(
            ResponseLike::from_json_value(&Value::from_json(r#"{"id":null}"#).unwrap()).unwrap(),
            ResponseLike {
                id: None,
                result: None
            }
        );
    }
}
