//! Tokens (spec §2).

use std::fmt;

use crate::span::Span;

#[derive(Debug, Clone, PartialEq)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TokenKind {
    // Literals / names
    Int(i64),
    Float(f64),
    Str(String),
    /// Backtick-delimited template string (raw content between the backticks;
    /// `${expr}` interpolation is resolved by the parser).
    Template(String),
    Ident(String),

    // Keywords: let const fn return try if else for in while json true false typeof defer
    Let,
    Const,
    /// `@global`: persistent mutable declaration marker.
    AtGlobal,
    /// A whole `@js name(params) { raw body }@` block, captured verbatim
    /// by the lexer (signature text + raw body); the parser sub-parses
    /// the signature, the body is never tokenized.
    JsBlock {
        signature: String,
        body: String,
    },
    Fn,
    Return,
    Try,
    If,
    Else,
    For,
    In,
    While,
    Break,
    Continue,
    Json,
    True,
    False,
    Typeof,
    Match,
    Enum,
    Import,
    /// `defer name(args)`: capture a call as data (see `Value::Deferred`)
    /// instead of executing it.
    Defer,

    // Delimiters / punctuation
    LParen,
    RParen,
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    Comma,
    Colon,
    Semi,
    Dot,
    ColonColon,
    FatArrow,
    Pipe,
    DotDot,
    DotDotEq,
    Question,

    // Operators
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Bang,
    Eq,
    EqEq,
    BangEq,
    Lt,
    Gt,
    LtEq,
    GtEq,
    AndAnd,
    OrOr,
    PlusEq,
    MinusEq,
    StarEq,
    SlashEq,

    Eof,
}

impl TokenKind {
    /// Map an identifier-shaped word to its keyword token, if it is one.
    ///
    /// Note: `int`, `float`, `bool`, `str`, `vec`, `option`, `result`, `some`,
    /// `none`, `ok`, `err`, `print` are *not* keywords; they stay identifiers
    /// and are resolved contextually by the parser / checker.
    pub fn keyword(word: &str) -> Option<TokenKind> {
        Some(match word {
            "let" => TokenKind::Let,
            "const" => TokenKind::Const,
            "fn" => TokenKind::Fn,
            "return" => TokenKind::Return,
            "try" => TokenKind::Try,
            "if" => TokenKind::If,
            "else" => TokenKind::Else,
            "for" => TokenKind::For,
            "in" => TokenKind::In,
            "while" => TokenKind::While,
            "break" => TokenKind::Break,
            "continue" => TokenKind::Continue,
            "json" => TokenKind::Json,
            "true" => TokenKind::True,
            "false" => TokenKind::False,
            "typeof" => TokenKind::Typeof,
            "match" => TokenKind::Match,
            "enum" => TokenKind::Enum,
            "import" => TokenKind::Import,
            "defer" => TokenKind::Defer,
            _ => return None,
        })
    }
}

impl fmt::Display for TokenKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let TokenKind::JsBlock { signature, .. } = self {
            let head: String = signature.chars().take(48).collect();
            return write!(f, "@js {head} {{...}}@");
        }
        let s = match self {
            TokenKind::Int(n) => return write!(f, "{n}"),
            TokenKind::Float(x) => return write!(f, "{x}"),
            TokenKind::Str(s) => return write!(f, "{s:?}"),
            TokenKind::Template(s) => return write!(f, "`{s}`"),
            TokenKind::Ident(s) => return write!(f, "{s}"),
            TokenKind::Let => "let",
            TokenKind::Const => "const",
            TokenKind::AtGlobal => "@global",
            TokenKind::JsBlock { .. } => "@js {...}@", // handled above
            TokenKind::Fn => "fn",
            TokenKind::Return => "return",
            TokenKind::Try => "try",
            TokenKind::If => "if",
            TokenKind::Else => "else",
            TokenKind::For => "for",
            TokenKind::In => "in",
            TokenKind::While => "while",
            TokenKind::Break => "break",
            TokenKind::Continue => "continue",
            TokenKind::Json => "json",
            TokenKind::True => "true",
            TokenKind::False => "false",
            TokenKind::Typeof => "typeof",
            TokenKind::Match => "match",
            TokenKind::Enum => "enum",
            TokenKind::Import => "import",
            TokenKind::Defer => "defer",
            TokenKind::LParen => "(",
            TokenKind::RParen => ")",
            TokenKind::LBrace => "{",
            TokenKind::RBrace => "}",
            TokenKind::LBracket => "[",
            TokenKind::RBracket => "]",
            TokenKind::Comma => ",",
            TokenKind::Colon => ":",
            TokenKind::Semi => ";",
            TokenKind::Dot => ".",
            TokenKind::ColonColon => "::",
            TokenKind::FatArrow => "=>",
            TokenKind::Pipe => "|",
            TokenKind::DotDot => "..",
            TokenKind::DotDotEq => "..=",
            TokenKind::Question => "?",
            TokenKind::Plus => "+",
            TokenKind::Minus => "-",
            TokenKind::Star => "*",
            TokenKind::Slash => "/",
            TokenKind::Percent => "%",
            TokenKind::Bang => "!",
            TokenKind::Eq => "=",
            TokenKind::EqEq => "==",
            TokenKind::BangEq => "!=",
            TokenKind::Lt => "<",
            TokenKind::Gt => ">",
            TokenKind::LtEq => "<=",
            TokenKind::GtEq => ">=",
            TokenKind::AndAnd => "&&",
            TokenKind::OrOr => "||",
            TokenKind::PlusEq => "+=",
            TokenKind::MinusEq => "-=",
            TokenKind::StarEq => "*=",
            TokenKind::SlashEq => "/=",
            TokenKind::Eof => "end of file",
        };
        f.write_str(s)
    }
}
