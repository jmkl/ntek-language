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

/// One script call that an error unwound through.
#[derive(Debug, Clone, PartialEq)]
pub struct Frame {
    /// The function's name, or `<closure>`.
    pub function: String,
    /// Where it was called from; `None` when the host called it.
    pub call_site: Option<Span>,
    /// The imported module holding `call_site`; `None` for the root script.
    pub module: Option<String>,
}

/// Frames kept per error; the innermost ones win.
const MAX_FRAMES: usize = 32;

#[derive(Debug, Clone, PartialEq)]
pub struct Error {
    pub kind: ErrorKind,
    pub message: String,
    pub span: Option<Span>,
    /// For errors inside an imported module: its name and source text, so the
    /// error can be shown without the caller knowing about the module.
    pub module: Option<(String, String)>,
    /// Boxed so errors stay small on the interpreter's hot path.
    #[allow(clippy::box_collection)]
    pub(crate) trace: Option<Box<Vec<Frame>>>,
}

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    pub fn new(kind: ErrorKind, message: impl Into<String>, span: Option<Span>) -> Self {
        Self {
            kind,
            message: message.into(),
            span,
            module: None,
            trace: None,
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

    /// The script calls a runtime error passed through, innermost first.
    pub fn trace(&self) -> &[Frame] {
        match &self.trace {
            Some(frames) => frames.as_slice(),
            None => &[],
        }
    }

    pub(crate) fn push_frame(&mut self, frame: Frame) {
        let trace = self.trace.get_or_insert_with(Box::default);
        if trace.len() < MAX_FRAMES {
            trace.push(frame);
        }
    }

    /// Render as `file:line:col: kind: message` plus a caret under the source line.
    pub fn render(&self, source: &str, file: &str) -> String {
        let (source, file) = match &self.module {
            Some((name, text)) => (text.as_str(), name.as_str()),
            None => (source, file),
        };
        let Some(span) = self.span else {
            return format!("{file}: {self}{}", self.render_trace());
        };
        let mut out = format!("{file}:{}:{}: {self}", span.line, span.col);
        let idx = (span.line as usize).saturating_sub(1);
        if let Some(text) = source.lines().nth(idx) {
            let pad = " ".repeat((span.col as usize).saturating_sub(1));
            out.push_str(&format!("\n  | {text}\n  | {pad}^"));
        }
        out.push_str(&self.render_trace());
        out
    }

    fn render_trace(&self) -> String {
        let mut out = String::new();
        for frame in self.trace() {
            out.push_str(&format!("\n  in `{}`", frame.function));
            if let Some(at) = frame.call_site {
                let module = frame.module.as_deref().map_or(String::new(), |m| format!("{m}:"));
                out.push_str(&format!(", called at {module}{}:{}", at.line, at.col));
            }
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
