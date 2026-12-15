//! The standard library: methods on `str`, `vec` and `json` values, and the
//! numeric built-ins. The checker (`check.rs`) knows the signatures; this file
//! is the implementation.
//!
//! Notes
//! - `str` lengths and indexes count Unicode characters, not bytes.
//! - `slice(start, end)` clamps its indexes into range instead of failing
//!   (like JavaScript), so it never errors.
//! - Everything that can grow a string or a collection checks [`Limits`]
//!   *before* allocating.

use std::cmp::Ordering;

use crate::error::{Error, Result};
use crate::limits::Limits;
use crate::span::Span;
use crate::value::Value;

fn err(span: Span, message: impl Into<String>) -> Error {
    Error::runtime(message, Some(span))
}

fn some(v: Value) -> Value {
    Value::Option(Some(Box::new(v)))
}

fn none() -> Value {
    Value::Option(None)
}

fn option_of(v: Option<Value>) -> Value {
    match v {
        Some(v) => some(v),
        None => none(),
    }
}

fn check_str(len: usize, span: Span, limits: &Limits) -> Result<()> {
    if len > limits.max_string_len {
        return Err(err(
            span,
            format!("string is longer than {} bytes", limits.max_string_len),
        ));
    }
    Ok(())
}

fn check_items(len: usize, span: Span, limits: &Limits) -> Result<()> {
    if len > limits.max_collection_len {
        return Err(err(
            span,
            format!(
                "collection has more than {} items",
                limits.max_collection_len
            ),
        ));
    }
    Ok(())
}

/// Equality as the language defines it: numbers compare across `int`/`float`.
pub(crate) fn values_equal(l: &Value, r: &Value) -> bool {
    match (l, r) {
        (Value::Int(a), Value::Float(b)) => (*a as f64) == *b,
        (Value::Float(a), Value::Int(b)) => *a == (*b as f64),
        _ => l == r,
    }
}

fn clamp_index(i: i64, len: usize) -> usize {
    i.clamp(0, len as i64) as usize
}

fn float_to_int(x: f64, span: Span) -> Result<Value> {
    let lo = i64::MIN as f64;
    if x.is_finite() && x >= lo && x < -lo {
        Ok(Value::Int(x as i64))
    } else {
        Err(err(span, "float is out of range for `int`"))
    }
}

// ---- numeric built-ins ----------------------------------------------------------

/// `abs min max floor ceil round sqrt pow str`
pub fn math(name: &str, args: &[Value], span: Span, limits: &Limits) -> Result<Value> {
    let num = |i: usize| -> Result<f64> {
        match args.get(i) {
            Some(Value::Int(n)) => Ok(*n as f64),
            Some(Value::Float(x)) => Ok(*x),
            _ => Err(err(span, format!("`{name}` expects numbers"))),
        }
    };
    match name {
        "abs" => match args.first() {
            Some(Value::Int(n)) => n
                .checked_abs()
                .map(Value::Int)
                .ok_or_else(|| err(span, "integer overflow")),
            Some(Value::Float(x)) => Ok(Value::Float(x.abs())),
            _ => Err(err(span, "`abs` expects a number")),
        },
        "min" | "max" => match (args.first(), args.get(1)) {
            (Some(Value::Int(a)), Some(Value::Int(b))) => Ok(Value::Int(if name == "min" {
                std::cmp::min(*a, *b)
            } else {
                std::cmp::max(*a, *b)
            })),
            _ => {
                let (a, b) = (num(0)?, num(1)?);
                Ok(Value::Float(if name == "min" {
                    a.min(b)
                } else {
                    a.max(b)
                }))
            }
        },
        "floor" | "ceil" | "round" => match args.first() {
            Some(Value::Int(n)) => Ok(Value::Int(*n)),
            Some(Value::Float(x)) => {
                let rounded = match name {
                    "floor" => x.floor(),
                    "ceil" => x.ceil(),
                    _ => x.round(),
                };
                float_to_int(rounded, span)
            }
            _ => Err(err(span, format!("`{name}` expects a number"))),
        },
        "sqrt" => {
            let x = num(0)?;
            if x < 0.0 {
                Err(err(span, "`sqrt` of a negative number"))
            } else {
                Ok(Value::Float(x.sqrt()))
            }
        }
        "pow" => {
            let result = num(0)?.powf(num(1)?);
            if result.is_finite() {
                Ok(Value::Float(result))
            } else {
                Err(err(span, "`pow` result is not a finite number"))
            }
        }
        "str" => match args.first() {
            Some(Value::Str(s)) => Ok(Value::Str(s.clone())),
            Some(v) => {
                let text = v.to_string();
                check_str(text.len(), span, limits)?;
                Ok(Value::Str(text))
            }
            None => Err(err(span, "`str` expects a value")),
        },
        _ => Err(err(span, format!("unknown function `{name}`"))),
    }
}

// ---- methods that read ---------------------------------------------------------------

/// Methods that do not change their receiver.
pub fn call_method(
    name: &str,
    recv: &Value,
    args: &[Value],
    span: Span,
    limits: &Limits,
) -> Result<Value> {
    let bad = || {
        err(
            span,
            format!("method `{name}` is not available on `{}`", recv.type_of()),
        )
    };
    let arg_str = |i: usize| -> Result<&str> {
        match args.get(i) {
            Some(Value::Str(s)) => Ok(s.as_str()),
            _ => Err(err(span, format!("`{name}` expects a string argument"))),
        }
    };
    let arg_int = |i: usize| -> Result<i64> {
        match args.get(i) {
            Some(Value::Int(n)) => Ok(*n),
            _ => Err(err(span, format!("`{name}` expects an int argument"))),
        }
    };
    let arg_any = |i: usize| -> Result<&Value> {
        args.get(i)
            .ok_or_else(|| err(span, format!("`{name}` is missing an argument")))
    };

    match (recv, name) {
        // ---- str
        (Value::Str(s), "len") => Ok(Value::Int(s.chars().count() as i64)),
        (Value::Str(s), "is_empty") => Ok(Value::Bool(s.is_empty())),
        (Value::Str(s), "to_upper") => Ok(Value::Str(s.to_uppercase())),
        (Value::Str(s), "to_lower") => Ok(Value::Str(s.to_lowercase())),
        (Value::Str(s), "trim") => Ok(Value::Str(s.trim().to_string())),
        (Value::Str(s), "trim_start") => Ok(Value::Str(s.trim_start().to_string())),
        (Value::Str(s), "trim_end") => Ok(Value::Str(s.trim_end().to_string())),
        (Value::Str(s), "contains") => Ok(Value::Bool(s.contains(arg_str(0)?))),
        (Value::Str(s), "starts_with") => Ok(Value::Bool(s.starts_with(arg_str(0)?))),
        (Value::Str(s), "ends_with") => Ok(Value::Bool(s.ends_with(arg_str(0)?))),
        (Value::Str(s), "find") => Ok(match s.find(arg_str(0)?) {
            Some(byte) => some(Value::Int(s[..byte].chars().count() as i64)),
            None => none(),
        }),
        (Value::Str(s), "replace") => {
            let (from, to) = (arg_str(0)?, arg_str(1)?);
            if from.is_empty() {
                return Err(err(span, "`replace` needs a non-empty pattern"));
            }
            let count = s.matches(from).count();
            let new_len = s
                .len()
                .saturating_sub(count.saturating_mul(from.len()))
                .saturating_add(count.saturating_mul(to.len()));
            check_str(new_len, span, limits)?;
            Ok(Value::Str(s.replace(from, to)))
        }
        (Value::Str(s), "split") => {
            let sep = arg_str(0)?;
            if sep.is_empty() {
                return Err(err(
                    span,
                    "`split` needs a non-empty separator (use `chars()`)",
                ));
            }
            check_items(s.matches(sep).count() + 1, span, limits)?;
            Ok(Value::Vec(
                s.split(sep).map(|p| Value::Str(p.to_string())).collect(),
            ))
        }
        (Value::Str(s), "chars") => {
            check_items(s.chars().count(), span, limits)?;
            Ok(Value::Vec(
                s.chars().map(|c| Value::Str(c.to_string())).collect(),
            ))
        }
        (Value::Str(s), "slice") => {
            let len = s.chars().count();
            let (a, b) = (clamp_index(arg_int(0)?, len), clamp_index(arg_int(1)?, len));
            Ok(Value::Str(if a < b {
                s.chars().skip(a).take(b - a).collect()
            } else {
                String::new()
            }))
        }
        (Value::Str(s), "repeat") => {
            let n = arg_int(0)?;
            if n < 0 {
                return Err(err(span, "`repeat` needs a count of 0 or more"));
            }
            let total = s.len().checked_mul(n as usize).unwrap_or(usize::MAX);
            check_str(total, span, limits)?;
            Ok(Value::Str(s.repeat(n as usize)))
        }
        (Value::Str(s), "to_int") => Ok(match s.trim().parse::<i64>() {
            Ok(n) => some(Value::Int(n)),
            Err(_) => none(),
        }),
        (Value::Str(s), "to_float") => Ok(match s.trim().parse::<f64>() {
            Ok(x) if x.is_finite() => some(Value::Float(x)),
            _ => none(),
        }),

        // ---- vec (typed vectors and json arrays)
        (Value::Vec(items), "len") => Ok(Value::Int(items.len() as i64)),
        (Value::Vec(items), "is_empty") => Ok(Value::Bool(items.is_empty())),
        (Value::Vec(items), "contains") => {
            let needle = arg_any(0)?;
            Ok(Value::Bool(items.iter().any(|x| values_equal(x, needle))))
        }
        (Value::Vec(items), "index_of") => {
            let needle = arg_any(0)?;
            Ok(option_of(
                items
                    .iter()
                    .position(|x| values_equal(x, needle))
                    .map(|i| Value::Int(i as i64)),
            ))
        }
        (Value::Vec(items), "first") => Ok(option_of(items.first().cloned())),
        (Value::Vec(items), "last") => Ok(option_of(items.last().cloned())),
        (Value::Vec(items), "get") => match args.first() {
            Some(Value::Int(i)) if *i >= 0 => Ok(option_of(items.get(*i as usize).cloned())),
            Some(Value::Int(_)) => Ok(none()),
            _ => Err(bad()),
        },
        (Value::Vec(items), "slice") => {
            let len = items.len();
            let (a, b) = (clamp_index(arg_int(0)?, len), clamp_index(arg_int(1)?, len));
            Ok(Value::Vec(if a < b {
                items[a..b].to_vec()
            } else {
                Vec::new()
            }))
        }
        (Value::Vec(items), "join") => {
            let sep = arg_str(0)?;
            let mut out = String::new();
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push_str(sep);
                }
                match item {
                    Value::Str(s) => out.push_str(s),
                    other => out.push_str(&other.to_string()),
                }
                check_str(out.len(), span, limits)?;
            }
            Ok(Value::Str(out))
        }

        // ---- json objects
        (Value::Object(o), "len") => Ok(Value::Int(o.fields.len() as i64)),
        (Value::Object(o), "keys") => Ok(Value::Vec(
            o.fields.keys().map(|k| Value::Str(k.clone())).collect(),
        )),
        (Value::Object(o), "values") => Ok(Value::Vec(o.fields.values().cloned().collect())),
        (Value::Object(o), "has") => Ok(Value::Bool(o.fields.contains_key(arg_str(0)?))),
        (Value::Object(o), "get") => Ok(option_of(o.fields.get(arg_str(0)?).cloned())),

        // ---- json scalars
        (v, "is_null") => Ok(Value::Bool(matches!(v, Value::Null))),
        (Value::Int(n), "as_int") => Ok(some(Value::Int(*n))),
        (_, "as_int") => Ok(none()),
        (Value::Float(x), "as_float") => Ok(some(Value::Float(*x))),
        (Value::Int(n), "as_float") => Ok(some(Value::Float(*n as f64))),
        (_, "as_float") => Ok(none()),
        (Value::Str(s), "as_str") => Ok(some(Value::Str(s.clone()))),
        (_, "as_str") => Ok(none()),
        (Value::Bool(b), "as_bool") => Ok(some(Value::Bool(*b))),
        (_, "as_bool") => Ok(none()),
        (Value::Vec(items), "as_vec") => Ok(some(Value::Vec(items.clone()))),
        (_, "as_vec") => Ok(none()),

        _ => Err(bad()),
    }
}

// ---- methods that change their receiver ------------------------------------------------

/// `push pop insert remove reverse sort extend clear`
pub fn mutate(
    name: &str,
    place: &mut Value,
    args: Vec<Value>,
    span: Span,
    limits: &Limits,
) -> Result<Value> {
    let bad_type = |v: &Value| err(span, format!("cannot call `{name}` on a `{}`", v.type_of()));
    let mut args = args.into_iter();
    let mut next = || {
        args.next()
            .ok_or_else(|| err(span, format!("`{name}` is missing an argument")))
    };

    match (name, place) {
        ("push", Value::Vec(items)) => {
            let v = next()?;
            check_items(items.len() + 1, span, limits)?;
            items.push(v);
            Ok(Value::Void)
        }
        ("pop", Value::Vec(items)) => Ok(option_of(items.pop())),
        ("insert", Value::Vec(items)) => {
            let (index, v) = (next()?, next()?);
            let Value::Int(i) = index else {
                return Err(err(span, "`insert` expects an int index"));
            };
            if i < 0 || (i as usize) > items.len() {
                return Err(err(
                    span,
                    format!("index {i} out of range (length {})", items.len()),
                ));
            }
            check_items(items.len() + 1, span, limits)?;
            items.insert(i as usize, v);
            Ok(Value::Void)
        }
        ("remove", Value::Vec(items)) => {
            let Value::Int(i) = next()? else {
                return Err(err(span, "`remove` on a vec expects an int index"));
            };
            if i < 0 || (i as usize) >= items.len() {
                return Err(err(
                    span,
                    format!("index {i} out of range (length {})", items.len()),
                ));
            }
            Ok(items.remove(i as usize))
        }
        ("remove", Value::Object(obj)) => {
            let Value::Str(key) = next()? else {
                return Err(err(span, "`remove` on an object expects a string key"));
            };
            Ok(option_of(obj.fields.remove(&key)))
        }
        ("reverse", Value::Vec(items)) => {
            items.reverse();
            Ok(Value::Void)
        }
        ("sort", Value::Vec(items)) => {
            sort_values(items, span)?;
            Ok(Value::Void)
        }
        ("extend", Value::Vec(items)) => {
            let Value::Vec(more) = next()? else {
                return Err(err(span, "`extend` expects a vec"));
            };
            check_items(items.len().saturating_add(more.len()), span, limits)?;
            items.extend(more);
            Ok(Value::Void)
        }
        ("clear", Value::Vec(items)) => {
            items.clear();
            Ok(Value::Void)
        }
        ("clear", Value::Object(obj)) => {
            obj.fields.clear();
            Ok(Value::Void)
        }
        (_, other) => Err(bad_type(&*other)),
    }
}

fn sort_values(items: &mut [Value], span: Span) -> Result<()> {
    let as_f64 = |v: &Value| match v {
        Value::Int(n) => *n as f64,
        Value::Float(x) => *x,
        _ => 0.0,
    };
    if items.iter().all(|v| matches!(v, Value::Int(_))) {
        items.sort_by(|a, b| match (a, b) {
            (Value::Int(x), Value::Int(y)) => x.cmp(y),
            _ => Ordering::Equal,
        });
    } else if items
        .iter()
        .all(|v| matches!(v, Value::Int(_) | Value::Float(_)))
    {
        items.sort_by(|a, b| as_f64(a).partial_cmp(&as_f64(b)).unwrap_or(Ordering::Equal));
    } else if items.iter().all(|v| matches!(v, Value::Str(_))) {
        items.sort_by(|a, b| match (a, b) {
            (Value::Str(x), Value::Str(y)) => x.cmp(y),
            _ => Ordering::Equal,
        });
    } else {
        return Err(err(
            span,
            "`sort` needs a vec of numbers or a vec of strings",
        ));
    }
    Ok(())
}
