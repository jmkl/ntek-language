//! Built-in functions (spec §11). `print` formatting is fully implemented.

use crate::error::{Error, Result};
use crate::value::Value;

/// Number of `%` placeholders in a template (`%%` is a literal percent).
/// Lets the checker validate literal templates before execution (spec §11.1).
pub fn count_placeholders(template: &str) -> usize {
    let mut count = 0;
    let mut chars = template.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '%' {
            if chars.peek() == Some(&'%') {
                chars.next();
            } else {
                count += 1;
            }
        }
    }
    count
}

/// Expand `print`-style `%` placeholders. Each `%` consumes exactly one
/// argument, in order; `%%` emits a literal `%`.
pub fn format_print(template: &str, args: &[Value]) -> Result<String> {
    let mut out = String::new();
    let mut chars = template.chars().peekable();
    let mut next = 0usize;

    while let Some(c) = chars.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        if chars.peek() == Some(&'%') {
            chars.next();
            out.push('%');
            continue;
        }
        let arg = args.get(next).ok_or_else(|| {
            Error::runtime("print: more `%` placeholders than arguments", None)
        })?;
        out.push_str(&arg.to_string());
        next += 1;
    }

    if next != args.len() {
        return Err(Error::runtime(
            format!(
                "print: {} placeholder(s) but {} argument(s)",
                next,
                args.len()
            ),
            None,
        ));
    }
    Ok(out)
}

// `typeof`, `int()`, `float()` and the vec methods `push` / `len` are handled
// directly by the checker (`check.rs`) and interpreter (`interp.rs`).
