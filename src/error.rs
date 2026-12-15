//! Structured errors. The embedding layer MUST be able to handle these
//! without panicking (spec §14).

use std::fmt;

use crate::span::Span;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    Lex,
    Parse,
    Type,
    Runtime,
    /// Errors raised at the Rust <-> script boundary (bad host values, etc).
    Host,
    /// A skeleton stage that has not been written yet.
    Unimplemented,
}

impl ErrorKind {
    pub fn label(self) -> &'static str {
        match self {
            ErrorKind::Lex => "lex error",
            ErrorKind::Parse => "parse error",
            ErrorKind::Type => "type error",
            ErrorKind::Runtime => "runtime error",
            ErrorKind::Host => "host error",
            ErrorKind::Unimplemented => "not implemented",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Error {
    pub kind: ErrorKind,
    pub message: String,
    pub span: Option<Span>,
    /// For errors inside an imported module: its name and source text, so the
    /// error can be shown without the caller knowing about the module.
    pub module: Option<(String, String)>,
}

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    pub fn new(kind: ErrorKind, message: impl Into<String>, span: Option<Span>) -> Self {
        Self {
            kind,
            message: message.into(),
            span,
            module: None,
        }
    }

    pub fn lex(message: impl Into<String>, span: Span) -> Self {
        Self::new(ErrorKind::Lex, message, Some(span))
    }

    pub fn parse(message: impl Into<String>, span: Span) -> Self {
        Self::new(ErrorKind::Parse, message, Some(span))
    }

    pub fn type_error(message: impl Into<String>, span: Span) -> Self {
        Self::new(ErrorKind::Type, message, Some(span))
    }

    pub fn runtime(message: impl Into<String>, span: Option<Span>) -> Self {
        Self::new(ErrorKind::Runtime, message, span)
    }

    pub fn host(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Host, message, None)
    }

    pub fn unimplemented(what: &str) -> Self {
        Self::new(ErrorKind::Unimplemented, what, None)
    }

    /// Render as `file:line:col: kind: message` plus a caret under the source line.
    pub fn render(&self, source: &str, file: &str) -> String {
        let (source, file) = match &self.module {
            Some((name, text)) => (text.as_str(), name.as_str()),
            None => (source, file),
        };
        let Some(span) = self.span else {
            return format!("{file}: {self}");
        };
        let mut out = format!("{file}:{}:{}: {self}", span.line, span.col);
        let idx = (span.line as usize).saturating_sub(1);
        if let Some(text) = source.lines().nth(idx) {
            let pad = " ".repeat((span.col as usize).saturating_sub(1));
            out.push_str(&format!("\n  | {text}\n  | {pad}^"));
        }
        out
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.kind.label(), self.message)
    }
}

/// Host decoders commonly work in `Result<_, String>`; this lets `?`
/// convert an ntek error into its message string directly.
impl From<Error> for String {
    fn from(e: Error) -> String {
        e.message
    }
}

impl std::error::Error for Error {}
