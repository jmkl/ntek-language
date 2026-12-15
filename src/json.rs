//! The `json` type: parsing and printing real JSON text.
//!
//! At runtime a json value is just a [`Value`]: `Null`, `Bool`, `Int`/`Float`
//! (JSON numbers), `Str`, `Vec` (array) and `Object` (string -> value map).
//! Objects are `BTreeMap`s, so keys come out sorted and output is deterministic.

use std::collections::BTreeMap;

use crate::error::{Error, Result};
use crate::check::TypeInfo;
use crate::types::Type;
use crate::value::{Object, Value};

const MAX_DEPTH: usize = 128;

/// Parse JSON text into a [`Value`]. Integers that fit `i64` become `Int`,
/// every other number becomes `Float`.
pub fn parse(text: &str) -> Result<Value> {
    let mut p = Parser { chars: text.chars().collect(), pos: 0 };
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
}

// ---- parser ---------------------------------------------------------------

struct Parser {
    chars: Vec<char>,
    pos: usize,
}

impl Parser {
    fn err(&self, msg: &str) -> Error {
        Error::runtime(format!("invalid JSON: {msg} at position {}", self.pos), None)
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
            Some('"') => Ok(Value::Str(self.string()?)),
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
            return Ok(Value::Object(Object { type_name: None, fields }));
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
        Ok(Value::Object(Object { type_name: None, fields }))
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
            let c = self.bump().ok_or_else(|| self.err("truncated \\u escape"))?;
            let d = c.to_digit(16).ok_or_else(|| self.err("invalid \\u escape"))?;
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
                return Err(Error::runtime("NaN and infinity cannot be written as JSON", None));
            }
            if x.fract() == 0.0 && x.abs() < 1e15 {
                out.push_str(&format!("{x:.1}"));
            } else {
                out.push_str(&x.to_string());
            }
        }
        Value::Str(s) => write_string(s, out),
        // an enum value is written as the name of its variant
        Value::Enum(_, variant) => write_string(variant, out),
        Value::Vec(items) => {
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
        Value::Void | Value::Result(_) | Value::Type(_) => {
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
pub fn decode(
    value: &Value,
    ty: &Type,
    info: &TypeInfo,
) -> std::result::Result<Value, String> {
    decode_at(value, ty, info, "$", 0)
}

fn describe(v: &Value) -> String {
    match v {
        Value::Null | Value::Option(None) => "null".to_string(),
        Value::Vec(_) => "array".to_string(),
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
                    out.push(decode_at(item, inner, info, &format!("{path}[{i}]"), depth + 1)?);
                }
                Ok(Value::Vec(out))
            }
            _ => Err(mismatch("array")),
        },
        Type::Option(inner) => match v {
            Value::Null | Value::Option(None) => Ok(Value::Option(None)),
            _ => Ok(Value::Option(Some(Box::new(decode_at(v, inner, info, path, depth + 1)?)))),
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
            Ok(Value::Object(Object { type_name: Some(name.clone()), fields }))
        }
        Type::Enum(name) => {
            let Some(schema) = info.enums.get(name) else {
                return Err(format!("{path}: unknown enum `{name}`"));
            };
            match v {
                Value::Str(s) if schema.variants.iter().any(|x| x == s) => {
                    Ok(Value::Enum(name.clone(), s.clone()))
                }
                Value::Enum(en, _) if en == name => Ok(v.clone()),
                Value::Str(s) => Err(format!(
                    "{path}: `{s}` is not a variant of `{name}` (expected one of: {})",
                    schema.variants.join(", ")
                )),
                _ => Err(mismatch(&format!("a string naming a variant of `{name}`"))),
            }
        }
        Type::Result(..) | Type::Void | Type::Descriptor => {
            Err(format!("{path}: cannot decode into `{ty}`"))
        }
    }
}

