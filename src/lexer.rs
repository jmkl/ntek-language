//! Lexer (spec §2, §8). Fully implemented.
//!
//! Notes:
//! - There is no `>>` token, so `vec<vec<int>>` lexes as two `Gt` tokens.
//! - `'...'` and `"..."` are single-line strings with escapes.
//! - `` `...` `` is a multiline template string: no escapes, and `${expr}`
//!   interpolation (resolved by the parser); other braces are literal.

use crate::error::{Error, Result};
use crate::span::Span;
use crate::token::{Token, TokenKind};

pub struct Lexer<'a> {
    src: &'a str,
    pos: usize,
    line: u32,
    col: u32,
    /// False until the first real token: `#!` lines (shebang plus
    /// `#!@flag:...` directives) are skipped only in this leading region.
    seen_token: bool,
}

impl<'a> Lexer<'a> {
    pub fn new(src: &'a str) -> Self {
        Self {
            src,
            pos: 0,
            line: 1,
            col: 1,
            seen_token: false,
        }
    }

    /// Lex the whole input. The returned vector always ends with `Eof`.
    pub fn tokenize(mut self) -> Result<Vec<Token>> {
        let mut tokens = Vec::new();
        loop {
            self.skip_trivia()?;
            let (start, line, col) = (self.pos, self.line, self.col);
            let Some(c) = self.bump() else {
                tokens.push(Token {
                    kind: TokenKind::Eof,
                    span: Span::new(start, start, line, col),
                });
                return Ok(tokens);
            };
            self.seen_token = true;

            let kind = match c {
                '(' => TokenKind::LParen,
                ')' => TokenKind::RParen,
                '{' => TokenKind::LBrace,
                '}' => TokenKind::RBrace,
                '[' => TokenKind::LBracket,
                ']' => TokenKind::RBracket,
                ',' => TokenKind::Comma,
                ':' => {
                    if self.eat(':') {
                        TokenKind::ColonColon
                    } else {
                        TokenKind::Colon
                    }
                }
                ';' => TokenKind::Semi,
                '@' => self.at_token(start, line, col)?,
                '?' => TokenKind::Question,
                '%' => TokenKind::Percent,
                '.' => {
                    if self.eat('.') {
                        if self.eat('=') {
                            TokenKind::DotDotEq
                        } else {
                            TokenKind::DotDot
                        }
                    } else {
                        TokenKind::Dot
                    }
                }
                '+' => {
                    if self.eat('=') {
                        TokenKind::PlusEq
                    } else {
                        TokenKind::Plus
                    }
                }
                '-' => {
                    if self.eat('=') {
                        TokenKind::MinusEq
                    } else {
                        TokenKind::Minus
                    }
                }
                '*' => {
                    if self.eat('=') {
                        TokenKind::StarEq
                    } else {
                        TokenKind::Star
                    }
                }
                '/' => {
                    if self.eat('=') {
                        TokenKind::SlashEq
                    } else {
                        TokenKind::Slash
                    }
                }
                '!' => {
                    if self.eat('=') {
                        TokenKind::BangEq
                    } else {
                        TokenKind::Bang
                    }
                }
                '=' => {
                    if self.eat('=') {
                        TokenKind::EqEq
                    } else if self.eat('>') {
                        TokenKind::FatArrow
                    } else {
                        TokenKind::Eq
                    }
                }
                '<' => {
                    if self.eat('=') {
                        TokenKind::LtEq
                    } else {
                        TokenKind::Lt
                    }
                }
                '>' => {
                    if self.eat('=') {
                        TokenKind::GtEq
                    } else {
                        TokenKind::Gt
                    }
                }
                '&' => {
                    if self.eat('&') {
                        TokenKind::AndAnd
                    } else {
                        let span = Span::new(start, self.pos, line, col);
                        return Err(Error::lex("expected `&&`", span));
                    }
                }
                '|' => {
                    if self.eat('|') {
                        TokenKind::OrOr
                    } else {
                        TokenKind::Pipe
                    }
                }
                '"' | '\'' => self.string(c, start, line, col)?,
                '`' => self.template_string(start, line, col)?,
                // After a `.` a number is a tuple position (`t.0.1`),
                // never a float: `x.1.5` is two positions, not the field
                // `1.5`.
                c if c.is_ascii_digit() => {
                    let after_dot =
                        matches!(tokens.last().map(|t| &t.kind), Some(TokenKind::Dot));
                    self.number(start, line, col, after_dot)?
                }
                c if is_ident_start(c) => self.ident(start),
                other => {
                    let span = Span::new(start, self.pos, line, col);
                    return Err(Error::lex(format!("unexpected character `{other}`"), span));
                }
            };

            tokens.push(Token {
                kind,
                span: Span::new(start, self.pos, line, col),
            });
        }
    }

    // ---- cursor helpers -------------------------------------------------

    fn peek(&self) -> Option<char> {
        self.src[self.pos..].chars().next()
    }

    fn peek_next(&self) -> Option<char> {
        let mut it = self.src[self.pos..].chars();
        it.next();
        it.next()
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += c.len_utf8();
        if c == '\n' {
            self.line += 1;
            self.col = 1;
        } else {
            self.col += 1;
        }
        Some(c)
    }

    fn eat(&mut self, expected: char) -> bool {
        if self.peek() == Some(expected) {
            self.bump();
            true
        } else {
            false
        }
    }

    // ---- sub-lexers -----------------------------------------------------

    /// Skip whitespace, `// line` comments and `/* block */` comments.
    /// `#!...` lines are also skipped, but only before the first token
    /// (the shebang line plus any `#!@flag:...` directive lines, so
    /// `chmod +x script.ntek` + `./script.ntek` works on Unix); a `#`
    /// anywhere else is a lex error.
    fn skip_trivia(&mut self) -> Result<()> {
        loop {
            match self.peek() {
                Some('#') if !self.seen_token && self.peek_next() == Some('!') => {
                    while let Some(c) = self.peek() {
                        if c == '\n' {
                            break;
                        }
                        self.bump();
                    }
                }
                Some(c) if c.is_whitespace() => {
                    self.bump();
                }
                Some('/') if self.peek_next() == Some('/') => {
                    while let Some(c) = self.peek() {
                        if c == '\n' {
                            break;
                        }
                        self.bump();
                    }
                }
                Some('/') if self.peek_next() == Some('*') => {
                    let (start, line, col) = (self.pos, self.line, self.col);
                    self.bump();
                    self.bump();
                    loop {
                        match self.bump() {
                            Some('*') if self.peek() == Some('/') => {
                                self.bump();
                                break;
                            }
                            Some(_) => {}
                            None => {
                                let span = Span::new(start, self.pos, line, col);
                                return Err(Error::lex("unterminated block comment", span));
                            }
                        }
                    }
                }
                _ => return Ok(()),
            }
        }
    }

    /// The first digit has already been consumed by `tokenize`.
    /// `after_dot` suppresses the fraction part (tuple positions).
    fn number(&mut self, start: usize, line: u32, col: u32, after_dot: bool) -> Result<TokenKind> {
        while matches!(self.peek(), Some(c) if c.is_ascii_digit() || c == '_') {
            self.bump();
        }
        let mut is_float = false;
        // `1.5` is a float; `0..10` is int, range, int; `t.0.1` is
        // dot, int, dot, int (the caller sets `after_dot`).
        if !after_dot
            && self.peek() == Some('.')
            && matches!(self.peek_next(), Some(c) if c.is_ascii_digit())
        {
            is_float = true;
            self.bump();
            while matches!(self.peek(), Some(c) if c.is_ascii_digit() || c == '_') {
                self.bump();
            }
        }
        let span = Span::new(start, self.pos, line, col);
        let text: String = self.src[start..self.pos]
            .chars()
            .filter(|c| *c != '_')
            .collect();
        if is_float {
            text.parse::<f64>()
                .map(TokenKind::Float)
                .map_err(|_| Error::lex(format!("invalid float literal `{text}`"), span))
        } else {
            text.parse::<i64>().map(TokenKind::Int).map_err(|_| {
                Error::lex(
                    format!("integer literal `{text}` is out of range for `int`"),
                    span,
                )
            })
        }
    }

    /// Read exactly `n` hex digits after `\x` / `\u` and turn them
    /// into a character. `None` when a digit is missing or not hex
    /// (the caller reports the error with the string's span).
    fn hex_escape(&mut self, n: usize) -> Option<char> {
        let mut code = 0u32;
        for _ in 0..n {
            let d = self.bump()?.to_digit(16)?;
            code = code * 16 + d;
        }
        char::from_u32(code)
    }

    /// The opening quote has already been consumed.
    fn string(&mut self, quote: char, start: usize, line: u32, col: u32) -> Result<TokenKind> {
        let mut value = String::new();
        loop {
            match self.bump() {
                None => {
                    let span = Span::new(start, self.pos, line, col);
                    return Err(Error::lex("unterminated string literal", span));
                }
                Some(c) if c == quote => return Ok(TokenKind::Str(value)),
                Some('\n') => {
                    let span = Span::new(start, self.pos, line, col);
                    return Err(Error::lex(
                        "newline in string literal (use backticks for multiline strings)",
                        span,
                    ));
                }
                Some('\\') => match self.bump() {
                    Some('n') => value.push('\n'),
                    Some('t') => value.push('\t'),
                    Some('r') => value.push('\r'),
                    Some('0') => value.push('\0'),
                    Some('\\') => value.push('\\'),
                    Some('"') => value.push('"'),
                    Some('\'') => value.push('\''),
                    // ESC: `"\e[31m"` is a shorter `"\u001B[31m"`.
                    Some('e') => value.push('\u{1b}'),
                    // `\xNN`: exactly two hex digits, one character
                    // (covers ASCII control bytes like `\x1b`).
                    Some('x') => match self.hex_escape(2) {
                        Some(c) => value.push(c),
                        None => {
                            let span = Span::new(start, self.pos, line, col);
                            return Err(Error::lex(
                                "`\\x` needs exactly two hex digits",
                                span,
                            ));
                        }
                    },
                    // `\uNNNN`: exactly four hex digits (Java/JSON style,
                    // e.g. `"\u001B[0m"` for ANSI reset).
                    Some('u') => match self.hex_escape(4) {
                        Some(c) => value.push(c),
                        None => {
                            let span = Span::new(start, self.pos, line, col);
                            return Err(Error::lex(
                                "`\\u` needs exactly four hex digits",
                                span,
                            ));
                        }
                    },
                    Some(other) => {
                        let span = Span::new(start, self.pos, line, col);
                        return Err(Error::lex(
                            format!("unknown escape sequence `\\{other}`"),
                            span,
                        ));
                    }
                    None => {
                        let span = Span::new(start, self.pos, line, col);
                        return Err(Error::lex("unterminated string literal", span));
                    }
                },
                Some(c) => value.push(c),
            }
        }
    }

    /// The opening backtick has already been consumed. Newlines are preserved
    /// (CRLF is normalized to LF); the raw content is returned for the parser
    /// to split into template pieces.
    fn template_string(&mut self, start: usize, line: u32, col: u32) -> Result<TokenKind> {
        let mut value = String::new();
        loop {
            match self.bump() {
                None => {
                    let span = Span::new(start, self.pos, line, col);
                    return Err(Error::lex("unterminated template string", span));
                }
                Some('`') => return Ok(TokenKind::Template(value)),
                Some('\r') if self.peek() == Some('\n') => {}
                Some(c) => value.push(c),
            }
        }
    }

    /// The `@` has already been consumed. `@global` is a plain token;
    /// `@js` swallows the whole block (`@js sig { raw }@`) as one token:
    /// signature text up to the first `{`, then the raw body up to the
    /// `}@` terminator. The body may contain anything except `}@`.
    fn at_token(&mut self, start: usize, line: u32, col: u32) -> Result<TokenKind> {
        while matches!(self.peek(), Some(c) if is_ident_continue(c)) {
            self.bump();
        }
        let word = &self.src[start + 1..self.pos];
        let span = Span::new(start, self.pos, line, col);
        if word == "global" {
            return Ok(TokenKind::AtGlobal);
        }
        if word.is_empty() {
            return Err(Error::lex(
                "unexpected character `@` (only `@global` and `@js` are supported)",
                span,
            ));
        }
        if word != "js" {
            return Err(Error::lex(
                format!("unknown token `@{word}` (only `@global` and `@js` are supported)"),
                span,
            ));
        }
        // Signature: raw text up to the first `{`.
        let sig_start = self.pos;
        loop {
            match self.peek() {
                Some('{') => break,
                Some(_) => {
                    self.bump();
                }
                None => {
                    let span = Span::new(start, self.pos, line, col);
                    return Err(Error::lex(
                        "unterminated `@js` declaration (expected `{`)",
                        span,
                    ));
                }
            }
        }
        // Untrimmed: signature offsets must line up with the main
        // source so the parser can remap sub-lexer spans.
        let signature = self.src[sig_start..self.pos].to_string();
        self.bump(); // `{`
        let body_start = self.pos;
        loop {
            match self.peek() {
                None => {
                    let span = Span::new(start, self.pos, line, col);
                    return Err(Error::lex("unterminated `@js` block (expected `}@`)", span));
                }
                Some('}') if self.peek_next() == Some('@') => {
                    let body = self.src[body_start..self.pos].to_string();
                    self.bump();
                    self.bump();
                    return Ok(TokenKind::JsBlock { signature, body });
                }
                Some(_) => {
                    self.bump();
                }
            }
        }
    }

    /// The first character has already been consumed.
    fn ident(&mut self, start: usize) -> TokenKind {
        while matches!(self.peek(), Some(c) if is_ident_continue(c)) {
            self.bump();
        }
        let word = &self.src[start..self.pos];
        TokenKind::keyword(word).unwrap_or_else(|| TokenKind::Ident(word.to_string()))
    }
}

fn is_ident_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_'
}

fn is_ident_continue(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}
