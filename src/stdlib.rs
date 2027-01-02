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

use std::cell::{Cell, RefCell};
use std::cmp::Ordering;
use std::rc::Rc;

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

// ---- Lua-style patterns ----------------------------------------------------
//
// A deliberately small subset of Lua patterns (no backreferences, no
// balanced-match/frontier): literals, `.`, `%a %c %d %l %p %s %u %w %x %z`
// classes (uppercase = negation), `[...]` sets with ranges, `^`/`$`
// anchors, `(...)` captures, and greedy/lazy quantifiers `* + - ?`.
// Matching is a backtracking search over chars with a step cap.

#[derive(Clone)]
enum PatToken {
    Char(char),
    Any,
    Class(char),
    Set {
        negated: bool,
        ranges: Vec<(char, char)>,
        classes: Vec<char>,
    },
    CaptureStart(usize),
    CaptureEnd(usize),
    AnchorStart,
    AnchorEnd,
}

#[derive(Clone, Copy, PartialEq)]
enum Quant {
    One,
    Opt,
    Star,
    Plus,
    Lazy,
}

struct PatAtom {
    token: PatToken,
    quant: Quant,
}

fn class_code(c: char) -> std::result::Result<char, String> {
    let lower = c.to_ascii_lowercase();
    if "acdlnpsuwxz".contains(lower) {
        Ok(c)
    } else {
        Err(format!("invalid pattern class `%{c}`"))
    }
}

fn parse_pattern(pattern: &str) -> std::result::Result<(Vec<PatAtom>, usize), String> {
    let chars: Vec<char> = pattern.chars().collect();
    let mut atoms: Vec<PatAtom> = Vec::new();
    let mut open: Vec<usize> = Vec::new();
    let mut ncaps = 0usize;
    // A quantifier char applies to the preceding atom when there is one
    // and it takes no quantifier yet; otherwise it is a literal (Lua-style).
    fn apply_quant(atoms: &mut Vec<PatAtom>, q: Quant, literal: char) {
        let quantifiable = matches!(
            atoms.last(),
            Some(atom)
                if atom.quant == Quant::One
                    && matches!(
                        atom.token,
                        PatToken::Char(_)
                            | PatToken::Any
                            | PatToken::Class(_)
                            | PatToken::Set { .. }
                    )
        );
        match atoms.last_mut() {
            Some(atom) if quantifiable => atom.quant = q,
            _ => atoms.push(PatAtom {
                token: PatToken::Char(literal),
                quant: Quant::One,
            }),
        }
    }
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match c {
            '(' => {
                atoms.push(PatAtom {
                    token: PatToken::CaptureStart(ncaps),
                    quant: Quant::One,
                });
                open.push(ncaps);
                ncaps += 1;
                i += 1;
            }
            ')' => {
                let Some(idx) = open.pop() else {
                    return Err("unbalanced `)` in pattern".to_string());
                };
                atoms.push(PatAtom {
                    token: PatToken::CaptureEnd(idx),
                    quant: Quant::One,
                });
                i += 1;
            }
            '[' => {
                i += 1;
                let negated = if chars.get(i) == Some(&'^') {
                    i += 1;
                    true
                } else {
                    false
                };
                let mut ranges: Vec<(char, char)> = Vec::new();
                let mut classes: Vec<char> = Vec::new();
                let mut first = true;
                loop {
                    let Some(&ch) = chars.get(i) else {
                        return Err("missing `]` in character set".to_string());
                    };
                    if ch == ']' && !first {
                        i += 1;
                        break;
                    }
                    first = false;
                    if ch == '%' {
                        let code = *chars
                            .get(i + 1)
                            .ok_or_else(|| "trailing `%` in character set".to_string())?;
                        if code.is_ascii_alphanumeric() {
                            classes.push(class_code(code)?);
                        } else {
                            ranges.push((code, code));
                        }
                        i += 2;
                    } else if chars.get(i + 1) == Some(&'-')
                        && chars.get(i + 2).is_some_and(|n| *n != ']')
                    {
                        ranges.push((ch, chars[i + 2]));
                        i += 3;
                    } else {
                        ranges.push((ch, ch));
                        i += 1;
                    }
                }
                atoms.push(PatAtom {
                    token: PatToken::Set {
                        negated,
                        ranges,
                        classes,
                    },
                    quant: Quant::One,
                });
            }
            '%' => {
                let code = *chars
                    .get(i + 1)
                    .ok_or_else(|| "trailing `%` in pattern".to_string())?;
                if code.is_ascii_alphanumeric() {
                    atoms.push(PatAtom {
                        token: PatToken::Class(class_code(code)?),
                        quant: Quant::One,
                    });
                } else {
                    atoms.push(PatAtom {
                        token: PatToken::Char(code),
                        quant: Quant::One,
                    });
                }
                i += 2;
            }
            '.' => {
                atoms.push(PatAtom {
                    token: PatToken::Any,
                    quant: Quant::One,
                });
                i += 1;
            }
            '*' => {
                apply_quant(&mut atoms, Quant::Star, '*');
                i += 1;
            }
            '+' => {
                apply_quant(&mut atoms, Quant::Plus, '+');
                i += 1;
            }
            '-' => {
                apply_quant(&mut atoms, Quant::Lazy, '-');
                i += 1;
            }
            '?' => {
                apply_quant(&mut atoms, Quant::Opt, '?');
                i += 1;
            }
            '^' if i == 0 => {
                atoms.push(PatAtom {
                    token: PatToken::AnchorStart,
                    quant: Quant::One,
                });
                i += 1;
            }
            '$' if i == chars.len() - 1 => {
                atoms.push(PatAtom {
                    token: PatToken::AnchorEnd,
                    quant: Quant::One,
                });
                i += 1;
            }
            _ => {
                atoms.push(PatAtom {
                    token: PatToken::Char(c),
                    quant: Quant::One,
                });
                i += 1;
            }
        }
    }
    if !open.is_empty() {
        return Err("unclosed capture in pattern".to_string());
    }
    // The matcher recurses once per atom and copies the captures when it
    // backtracks, so both must be small.
    if atoms.len() > MAX_PATTERN_ATOMS || ncaps > MAX_PATTERN_CAPTURES {
        return Err("pattern is too complex".to_string());
    }
    Ok((atoms, ncaps))
}

fn class_matches(code: char, c: char) -> bool {
    let (lower, negated) = if code.is_ascii_uppercase() {
        (code.to_ascii_lowercase(), true)
    } else {
        (code, false)
    };
    let m = match lower {
        'a' => c.is_alphabetic(),
        'c' => c.is_control(),
        'd' => c.is_ascii_digit(),
        'l' => c.is_lowercase(),
        'p' => c.is_ascii_punctuation(),
        's' => c.is_whitespace(),
        'u' => c.is_uppercase(),
        'w' => c.is_alphanumeric(),
        'x' => c.is_ascii_hexdigit(),
        'z' => c == '\0',
        _ => false,
    };
    m != negated
}

fn token_matches(token: &PatToken, c: char) -> bool {
    match token {
        PatToken::Char(ch) => *ch == c,
        PatToken::Any => true,
        PatToken::Class(code) => class_matches(*code, c),
        PatToken::Set {
            negated,
            ranges,
            classes,
        } => {
            let inside = ranges.iter().any(|(lo, hi)| lo <= &c && &c <= hi)
                || classes.iter().any(|code| class_matches(*code, c));
            inside != *negated
        }
        _ => false,
    }
}

const MAX_PATTERN_ATOMS: usize = 256;
const MAX_PATTERN_CAPTURES: usize = 32;

thread_local! {
    /// Matcher steps not yet charged to the interpreter's step budget.
    static WORK: Cell<u64> = const { Cell::new(0) };
}

/// Take the pending builtin work of this thread.
pub(crate) fn take_work() -> u64 {
    WORK.with(|w| w.replace(0))
}

struct PatMatcher<'a> {
    chars: &'a [char],
    atoms: &'a [PatAtom],
    steps: usize,
    max_steps: usize,
}

impl<'a> PatMatcher<'a> {
    fn seq(
        &mut self,
        ti: usize,
        pos: usize,
        caps: &mut Vec<Option<(usize, usize)>>,
    ) -> std::result::Result<Option<usize>, String> {
        self.steps += 1;
        if self.steps > self.max_steps {
            return Err("pattern match exceeded step limit".to_string());
        }
        if ti == self.atoms.len() {
            return Ok(Some(pos));
        }
        let atom = &self.atoms[ti];
        match &atom.token {
            PatToken::AnchorStart => {
                if pos == 0 {
                    self.seq(ti + 1, pos, caps)
                } else {
                    Ok(None)
                }
            }
            PatToken::AnchorEnd => {
                if pos == self.chars.len() {
                    self.seq(ti + 1, pos, caps)
                } else {
                    Ok(None)
                }
            }
            PatToken::CaptureStart(idx) => {
                let saved = caps.clone();
                caps[*idx] = Some((pos, pos));
                match self.seq(ti + 1, pos, caps) {
                    Ok(Some(end)) => Ok(Some(end)),
                    Ok(None) => {
                        *caps = saved;
                        Ok(None)
                    }
                    Err(e) => Err(e),
                }
            }
            PatToken::CaptureEnd(idx) => {
                let saved = caps.clone();
                if let Some((start, _)) = caps[*idx] {
                    caps[*idx] = Some((start, pos));
                }
                match self.seq(ti + 1, pos, caps) {
                    Ok(Some(end)) => Ok(Some(end)),
                    Ok(None) => {
                        *caps = saved;
                        Ok(None)
                    }
                    Err(e) => Err(e),
                }
            }
            token => {
                let mut run = 0usize;
                while pos + run < self.chars.len() && token_matches(token, self.chars[pos + run]) {
                    run += 1;
                    self.steps += 1;
                    if self.steps > self.max_steps {
                        return Err("pattern match exceeded step limit".to_string());
                    }
                }
                let (min, max, greedy) = match atom.quant {
                    Quant::One => (1, 1usize, true),
                    Quant::Opt => (0, 1, true),
                    Quant::Star => (0, run, true),
                    Quant::Plus => (1, run, true),
                    Quant::Lazy => (0, run, false),
                };
                if run < min {
                    return Ok(None);
                }
                let max_try = max.min(run);
                // Iterate lazily: collecting the candidates cost O(input) memory
                // per recursion level. `run >= min`, so `max_try >= min`.
                for i in 0..=(max_try - min) {
                    let k = if greedy { max_try - i } else { min + i };
                    let saved = caps.clone();
                    if let Some(end) = self.seq(ti + 1, pos + k, caps)? {
                        return Ok(Some(end));
                    }
                    *caps = saved;
                }
                Ok(None)
            }
        }
    }
}

fn pattern_find(
    chars: &[char],
    atoms: &[PatAtom],
    ncaps: usize,
    max_steps: usize,
) -> std::result::Result<Option<(usize, usize, Vec<Option<(usize, usize)>>)>, String> {
    let anchored = matches!(atoms.first().map(|a| &a.token), Some(PatToken::AnchorStart));
    let mut matcher = PatMatcher {
        chars,
        atoms,
        steps: 0,
        max_steps,
    };
    let last = if anchored { 0 } else { chars.len() };
    let mut found = Ok(None);
    for start in 0..=last {
        let mut caps = vec![None; ncaps];
        match matcher.seq(0, start, &mut caps) {
            Ok(Some(end)) => {
                found = Ok(Some((start, end, caps)));
                break;
            }
            Ok(None) => {}
            Err(e) => {
                found = Err(e);
                break;
            }
        }
    }
    WORK.with(|w| w.set(w.get().saturating_add(matcher.steps as u64)));
    found
}

type Compiled = Rc<(Vec<PatAtom>, usize)>;

/// Recently used patterns; bounded in count and in pattern length.
const PATTERN_CACHE_LEN: usize = 16;
const PATTERN_CACHE_MAX_BYTES: usize = 512;

thread_local! {
    static PATTERNS: RefCell<Vec<(String, Compiled)>> = const { RefCell::new(Vec::new()) };
}

fn compile_pattern(pat: &str) -> std::result::Result<Compiled, String> {
    PATTERNS.with(|cache| {
        if let Some((_, hit)) = cache.borrow().iter().find(|(p, _)| p == pat) {
            return Ok(Rc::clone(hit));
        }
        let compiled = Rc::new(parse_pattern(pat)?);
        if pat.len() <= PATTERN_CACHE_MAX_BYTES {
            let mut cache = cache.borrow_mut();
            if cache.len() >= PATTERN_CACHE_LEN {
                cache.remove(0);
            }
            cache.push((pat.to_string(), Rc::clone(&compiled)));
        }
        Ok(compiled)
    })
}

fn pattern_match(
    chars: &[char],
    pat: &str,
    span: Span,
    limits: &Limits,
) -> Result<Option<(usize, usize, Vec<Option<(usize, usize)>>)>> {
    let compiled = compile_pattern(pat)
        .map_err(|msg| err(span, format!("invalid pattern `{pat}`: {msg}")))?;
    let cap = limits
        .max_steps
        .unwrap_or(1_000_000)
        .clamp(1_000, 1_000_000);
    pattern_find(chars, &compiled.0, compiled.1, cap as usize).map_err(|msg| err(span, msg))
}

fn to_chars(s: &str) -> Vec<char> {
    s.chars().collect()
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

// ---- pseudo-random numbers -------------------------------------------------
//
// A tiny xorshift64* generator with thread-local state (the engine is
// shared across threads; each thread gets its own stream). Seeded once
// from std's OS-seeded hasher keys. Deliberately NOT cryptographic
// and NOT reproducible across runs — enough for games, shuffling, and
// jitter in scripts, which is all a scripting language needs.

thread_local! {
    static RNG_STATE: Cell<u64> = Cell::new(rng_seed());
}

fn rng_seed() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    // OS-seeded keys from std: no clock or process id that a script could
    // recover from the random stream.
    let seed = std::collections::hash_map::RandomState::new()
        .build_hasher()
        .finish();
    if seed == 0 {
        0x9E37_79B9_7F4A_7C15
    } else {
        seed
    }
}

fn rng_next_u64() -> u64 {
    RNG_STATE.with(|s| {
        let mut x = s.get();
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        s.set(x);
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    })
}

/// Uniform float in [0, 1).
pub fn rand_float() -> f64 {
    (rng_next_u64() >> 11) as f64 * (1.0 / 9_007_199_254_740_992.0)
}

/// Uniform int in [0, n). Caller guarantees n > 0.
pub fn rand_int_below(n: i64) -> i64 {
    ((rng_next_u64() as u128 * n as u128) >> 64) as i64
}

/// Uniform int in `[lo, hi)`; `None` when the range is empty.
pub fn rand_range(lo: i64, hi: i64) -> Option<i64> {
    if hi <= lo {
        return None;
    }
    let span = (hi as i128 - lo as i128) as u128;
    let r = (rng_next_u64() as u128 * span) >> 64;
    Some((lo as i128 + r as i128) as i64)
}

/// Uniform float in `[lo, hi)`; `None` when the range is empty.
pub fn rand_float_range(lo: f64, hi: f64) -> Option<f64> {
    if !(hi > lo) {
        return None;
    }
    Some(lo + rand_float() * (hi - lo))
}

/// Fisher-Yates shuffle with the script RNG.
pub fn shuffle<T>(items: &mut [T]) {
    for i in (1..items.len()).rev() {
        let j = rand_int_below(i as i64 + 1) as usize;
        items.swap(i, j);
    }
}

// ---- encoding --------------------------------------------------------------

const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn base64_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
        out.push(BASE64[(n >> 18) as usize & 63] as char);
        out.push(BASE64[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            BASE64[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            BASE64[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

pub fn base64_decode(text: &str) -> std::result::Result<String, String> {
    let mut out: Vec<u8> = Vec::with_capacity(text.len() / 4 * 3);
    let mut acc: u32 = 0;
    let mut bits = 0u32;
    let mut padding = 0usize;
    for c in text.chars() {
        if c.is_whitespace() {
            continue;
        }
        if c == '=' {
            padding += 1;
            continue;
        }
        if padding > 0 {
            return Err("base64: data after padding".to_string());
        }
        let Some(v) = BASE64.iter().position(|&b| b as char == c) else {
            return Err(format!("base64: invalid character `{c}`"));
        };
        acc = (acc << 6) | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    if padding > 2 || (padding > 0 && (text.len() % 4 != 0)) {
        return Err("base64: invalid padding".to_string());
    }
    String::from_utf8(out).map_err(|_| "base64: bytes are not valid UTF-8".to_string())
}

pub fn hex_encode(data: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(data.len() * 2);
    for b in data {
        out.push(char::from(DIGITS[usize::from(b >> 4)]));
        out.push(char::from(DIGITS[usize::from(b & 15)]));
    }
    out
}

pub fn hex_decode(text: &str) -> std::result::Result<String, String> {
    let clean: Vec<u8> = text.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if clean.len() % 2 != 0 {
        return Err("hex: odd number of digits".to_string());
    }
    let mut out = Vec::with_capacity(clean.len() / 2);
    for pair in clean.chunks(2) {
        let hi = (pair[0] as char)
            .to_digit(16)
            .ok_or_else(|| format!("hex: invalid digit `{}`", pair[0] as char))?;
        let lo = (pair[1] as char)
            .to_digit(16)
            .ok_or_else(|| format!("hex: invalid digit `{}`", pair[1] as char))?;
        out.push((hi * 16 + lo) as u8);
    }
    String::from_utf8(out).map_err(|_| "hex: bytes are not valid UTF-8".to_string())
}

/// The one character of `s`, when it is exactly one character; the
/// character-classification methods are `false` for empty or
/// multi-character strings.
fn single_char(s: &str) -> Option<char> {
    let mut it = s.chars();
    match (it.next(), it.next()) {
        (Some(c), None) => Some(c),
        _ => None,
    }
}

/// The text-encoding builtins: `base64_encode/decode`,
/// `hex_encode/decode`, `utf8_bytes`, `utf8_from_bytes`.
pub fn encoding(name: &str, args: &[Value], span: Span) -> Result<Value> {
    let text = |what: &str| -> Result<&str> {
        match args.first() {
            Some(Value::Str(s)) => Ok(s),
            _ => Err(err(span, format!("`{what}` expects a string"))),
        }
    };
    let encoded = |r: std::result::Result<String, String>| -> Value {
        Value::Result(match r {
            Ok(s) => Ok(Box::new(Value::Str(s))),
            Err(msg) => Err(Box::new(Value::Str(msg))),
        })
    };
    match name {
        "base64_encode" => Ok(Value::Str(base64_encode(text(name)?.as_bytes()))),
        "base64_decode" => Ok(encoded(base64_decode(text(name)?))),
        "hex_encode" => Ok(Value::Str(hex_encode(text(name)?.as_bytes()))),
        "hex_decode" => Ok(encoded(hex_decode(text(name)?))),
        "utf8_bytes" => Ok(Value::Vec(
            text(name)?.bytes().map(|b| Value::Int(b as i64)).collect(),
        )),
        "utf8_from_bytes" => {
            let Some(Value::Vec(items)) = args.first() else {
                return Err(err(span, "`utf8_from_bytes` expects a vec<int>"));
            };
            let mut bytes: Vec<u8> = Vec::with_capacity(items.len());
            for item in items {
                match item {
                    Value::Int(n) if (0..=255).contains(n) => bytes.push(*n as u8),
                    other => {
                        return Err(err(
                            span,
                            format!("utf8_from_bytes: expected a byte, found `{other}`"),
                        ));
                    }
                }
            }
            Ok(Value::Result(match String::from_utf8(bytes) {
                Ok(s) => Ok(Box::new(Value::Str(s))),
                Err(_) => Err(Box::new(Value::Str(
                    "bytes are not valid UTF-8".to_string(),
                ))),
            }))
        }
        _ => Err(err(span, format!("unknown function `{name}`"))),
    }
}

/// `abs min max floor ceil round sqrt pow sin cos atan2 str`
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
        "sin" => Ok(Value::Float(num(0)?.sin())),
        "cos" => Ok(Value::Float(num(0)?.cos())),
        "atan2" => Ok(Value::Float(num(0)?.atan2(num(1)?))),
        "str" => match args.first() {
            Some(Value::Str(s)) => Ok(Value::Str(s.clone())),
            Some(v) => {
                let text = v.to_string();
                check_str(text.len(), span, limits)?;
                Ok(Value::Str(text.into()))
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
        // Character classification: true only for a string of exactly
        // one character of the class. `is_digit` is ASCII-only (like
        // the `%d` pattern class); the rest are Unicode-aware.
        (Value::Str(s), "is_digit") => Ok(Value::Bool(
            single_char(s).is_some_and(|c| c.is_ascii_digit()),
        )),
        (Value::Str(s), "is_alphabet") => Ok(Value::Bool(
            single_char(s).is_some_and(|c| c.is_alphabetic()),
        )),
        (Value::Str(s), "is_alnum") => Ok(Value::Bool(
            single_char(s).is_some_and(|c| c.is_alphanumeric()),
        )),
        (Value::Str(s), "is_whitespace") => Ok(Value::Bool(
            single_char(s).is_some_and(|c| c.is_whitespace()),
        )),
        (Value::Str(s), "is_upper") => Ok(Value::Bool(
            single_char(s).is_some_and(|c| c.is_uppercase()),
        )),
        (Value::Str(s), "is_lower") => Ok(Value::Bool(
            single_char(s).is_some_and(|c| c.is_lowercase()),
        )),
        (Value::Str(s), "to_upper") => Ok(Value::Str(s.to_uppercase().into())),
        (Value::Str(s), "to_lower") => Ok(Value::Str(s.to_lowercase().into())),
        (Value::Str(s), "trim") => Ok(Value::Str(s.trim().into())),
        (Value::Str(s), "trim_start") => Ok(Value::Str(s.trim_start().into())),
        (Value::Str(s), "trim_end") => Ok(Value::Str(s.trim_end().into())),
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
            Ok(Value::Str(s.replace(from, to).into()))
        }
        (Value::Str(s), "split") => {
            let sep = arg_str(0)?;
            if sep.is_empty() {
                return Err(err(
                    span,
                    "`split` needs a non-empty separator (use `chars()`)",
                ));
            }
            let count = s.matches(sep).count() + 1;
            check_items(count, span, limits)?;
            let mut parts = Vec::with_capacity(count);
            parts.extend(s.split(sep).map(|p| Value::Str(p.into())));
            Ok(Value::Vec(parts))
        }
        (Value::Str(s), "chars") => {
            let count = s.chars().count();
            check_items(count, span, limits)?;
            let mut chars = Vec::with_capacity(count);
            chars.extend(s.chars().map(|c| Value::Str(c.to_string().into())));
            Ok(Value::Vec(chars))
        }
        (Value::Str(s), "slice") => {
            let len = s.chars().count();
            let (a, b) = (clamp_index(arg_int(0)?, len), clamp_index(arg_int(1)?, len));
            Ok(Value::Str(
                if a >= b {
                    String::new()
                } else if s.is_ascii() {
                    s[a..b].to_string()
                } else {
                    s.chars().skip(a).take(b - a).collect::<String>()
                }
                .into(),
            ))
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
        (Value::Str(s), "find_pat") => Ok(match pattern_match(&to_chars(s), arg_str(0)?, span, limits)? {
            Some((start, _, _)) => some(Value::Int(start as i64)),
            None => none(),
        }),
        (Value::Str(s), "match_pat") => {
            let chars = to_chars(s);
            Ok(match pattern_match(&chars, arg_str(0)?, span, limits)? {
                Some((start, end, _)) => some(Value::Str(chars[start..end].iter().collect())),
                None => none(),
            })
        }
        (Value::Str(s), "captures") => {
            let chars = to_chars(s);
            Ok(match pattern_match(&chars, arg_str(0)?, span, limits)? {
                Some((start, end, caps)) => {
                    if caps.is_empty() {
                        Value::Vec(vec![Value::Str(chars[start..end].iter().collect())])
                    } else {
                        Value::Vec(
                            caps.iter()
                                .map(|c| match c {
                                    Some((a, b)) => Value::Str(chars[*a..*b].iter().collect()),
                                    None => Value::Str(String::new().into()),
                                })
                                .collect(),
                        )
                    }
                }
                None => Value::Vec(Vec::new()),
            })
        }
        (Value::Str(s), "matches") => Ok(Value::Bool(
            pattern_match(&to_chars(s), arg_str(0)?, span, limits)?.is_some(),
        )),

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
        (Value::Vec(items), "choice") => Ok(match items.len() {
            0 => none(),
            n => some(items[rand_int_below(n as i64) as usize].clone()),
        }),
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
            Ok(Value::Str(out.into()))
        }

        // ---- json objects
        (Value::Object(o), "len") => Ok(Value::Int(o.fields.len() as i64)),
        (Value::Object(o), "keys") => Ok(Value::Vec(
            o.fields
                .keys()
                .map(|k| Value::Str(k.as_str().into()))
                .collect(),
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
            Ok(option_of(obj.fields.remove(key.as_str())))
        }
        ("reverse", Value::Vec(items)) => {
            items.reverse();
            Ok(Value::Void)
        }
        ("shuffle", Value::Vec(items)) => {
            shuffle(items);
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

/// Sort in place, using rayon's parallel sort for big vectors when the
/// `parallel` feature is on (below this size the thread pool overhead
/// outweighs the gain).
fn sort_values(items: &mut [Value], span: Span) -> Result<()> {
    let as_f64 = |v: &Value| match v {
        Value::Int(n) => *n as f64,
        Value::Float(x) => *x,
        _ => 0.0,
    };
    #[cfg(feature = "parallel")]
    let parallel = items.len() >= 65536;
    #[cfg(not(feature = "parallel"))]
    let parallel = false;

    macro_rules! do_sort {
        ($cmp:expr) => {
            if parallel {
                #[cfg(feature = "parallel")]
                {
                    use rayon::prelude::*;
                    items.par_sort_by($cmp);
                }
            } else {
                items.sort_by($cmp);
            }
        };
    }

    if items.iter().all(|v| matches!(v, Value::Int(_))) {
        do_sort!(|a: &Value, b: &Value| match (a, b) {
            (Value::Int(x), Value::Int(y)) => x.cmp(y),
            _ => Ordering::Equal,
        });
    } else if items
        .iter()
        .all(|v| matches!(v, Value::Int(_) | Value::Float(_)))
    {
        // `total_cmp`: NaN with `partial_cmp` is not a total order, and the
        // std sorts may panic on that.
        do_sort!(|a: &Value, b: &Value| as_f64(a).total_cmp(&as_f64(b)));
    } else if items.iter().all(|v| matches!(v, Value::Str(_))) {
        do_sort!(|a: &Value, b: &Value| match (a, b) {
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
