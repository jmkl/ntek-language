//! Recursive-descent parser (spec §16, §20).
//!
//! Statements are parsed by hand; expressions use precedence climbing for the
//! binary levels (spec §7.5). Semantic restrictions that EBNF cannot express
//! are enforced here where they are purely syntactic:
//!
//! - assignment targets must be an identifier, index or field access
//! - parameters with defaults must trail parameters without (spec §10.3)
//!
//! Everything that needs types (return paths, `if let` compatibility, ...)
//! belongs to the checker.

use crate::ast::*;
use crate::error::{Error, Result};
use crate::lexer::Lexer;
use crate::span::Span;
use crate::token::{Token, TokenKind};

pub struct Parser {
    tokens: Vec<Token>,
    pos: usize,
    /// Current nesting of the syntax tree being built.
    depth: usize,
    /// Height of the tree built by the current chain, including its subtrees.
    peak: usize,
    max_nesting: usize,
}

/// Default limit on syntax nesting (see `Limits::max_nesting`).
pub const DEFAULT_MAX_NESTING: usize = 200;

impl Parser {
    /// `tokens` must come from `Lexer::tokenize` (it always ends with `Eof`).
    pub fn new(tokens: Vec<Token>) -> Self {
        Self::with_max_nesting(tokens, DEFAULT_MAX_NESTING)
    }

    /// Like [`Parser::new`] but with an explicit nesting limit. Anything
    /// nested deeper (parentheses, blocks, generics, or a long chain of
    /// operators / `.` / calls) is a parse error instead of a stack overflow.
    pub fn with_max_nesting(tokens: Vec<Token>, max_nesting: usize) -> Self {
        debug_assert!(matches!(
            tokens.last().map(|t| &t.kind),
            Some(TokenKind::Eof)
        ));
        Self {
            tokens,
            pos: 0,
            depth: 0,
            peak: 0,
            max_nesting,
        }
    }

    fn descend(&mut self, span: Span) -> Result<()> {
        self.depth += 1;
        self.peak = self.peak.max(self.depth);
        self.check_nesting(self.depth, span)
    }

    /// One more link of a left-nested chain: it sits on top of everything
    /// parsed so far, however deep that was.
    fn link(&mut self, span: Span) -> Result<()> {
        self.peak += 1;
        self.check_nesting(self.peak, span)
    }

    fn check_nesting(&self, height: usize, span: Span) -> Result<()> {
        if height > self.max_nesting {
            return Err(Error::parse(
                format!("code is nested too deeply (limit {})", self.max_nesting),
                span,
            ));
        }
        Ok(())
    }

    fn ascend(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }

    /// `program = { declaration | statement } ;`
    pub fn parse_program(mut self) -> Result<Program> {
        let mut items = Vec::new();
        while !self.at_end() {
            items.push(self.parse_stmt()?);
        }
        Ok(Program {
            items,
            modules: vec![ModuleInfo::default()],
        })
    }

    // ====================================================================
    // Statements and declarations
    // ====================================================================

    fn parse_stmt(&mut self) -> Result<Stmt> {
        let span = self.peek().span;
        self.descend(span)?;
        let result = self.parse_stmt_inner();
        self.ascend();
        result
    }

    fn parse_stmt_inner(&mut self) -> Result<Stmt> {
        let start = self.peek().span;
        let kind = match self.peek().kind.clone() {
            TokenKind::Let | TokenKind::Const => StmtKind::Var(self.parse_var_decl()?),
            TokenKind::AtGlobal => StmtKind::Var(self.parse_global_decl()?),
            TokenKind::JsBlock { signature, body } => {
                StmtKind::Js(self.parse_js_decl(signature, body)?)
            }
            TokenKind::Fn => StmtKind::Fn(self.parse_fn_decl()?),
            // `json Name = {` is a declaration; any other `json` falls through
            // to the expression parser, which rejects it (spec §20).
            TokenKind::Json if self.is_object_decl_start() => {
                StmtKind::Object(self.parse_object_decl()?)
            }
            TokenKind::Enum => StmtKind::Enum(self.parse_enum_decl()?),
            TokenKind::Match => {
                self.advance();
                let scrutinee = self.parse_expr()?;
                let arms = self.parse_match_arms()?;
                StmtKind::Match { scrutinee, arms }
            }
            TokenKind::Import => self.parse_import()?,
            TokenKind::Return => self.parse_return()?,
            TokenKind::Break => {
                self.advance();
                self.expect(&TokenKind::Semi)?;
                StmtKind::Break
            }
            TokenKind::Continue => {
                self.advance();
                self.expect(&TokenKind::Semi)?;
                StmtKind::Continue
            }
            TokenKind::If => StmtKind::If(self.parse_if()?),
            TokenKind::While => self.parse_while()?,
            TokenKind::For => self.parse_for()?,
            TokenKind::LBrace => StmtKind::Block(self.parse_block()?),
            _ => {
                let expr = self.parse_expr()?;
                if self.eat(&TokenKind::Semi) {
                    StmtKind::Expr(expr)
                } else if self.check(&TokenKind::RBrace) {
                    // Last expression of a block without `;`: its
                    // value is the block's value (implicit return).
                    StmtKind::TailExpr(expr)
                } else {
                    self.expect(&TokenKind::Semi)?;
                    StmtKind::Expr(expr)
                }
            }
        };
        Ok(Stmt {
            kind,
            span: start.to(self.prev_span()),
        })
    }

    /// `( "let" | "const" ) pattern [ ":" type ] "=" expression ";"`
    /// where `pattern = identifier | "(" pattern { "," pattern } ")"`.
    fn parse_var_decl(&mut self) -> Result<VarDecl> {
        let keyword = self.advance();
        let mutable = keyword.kind == TokenKind::Let;
        let pattern = self.parse_bind_pat()?;

        // `let x: int = 1;` or, with the type inferred, `let x = 1;`
        let ty = if self.eat(&TokenKind::Colon) {
            Some(self.parse_type()?)
        } else {
            None
        };
        self.expect(&TokenKind::Eq)?;
        let init = self.parse_expr()?;
        self.expect(&TokenKind::Semi)?;
        Ok(VarDecl {
            mutable,
            global: false,
            pattern,
            ty,
            init,
        })
    }

    /// `identifier | "(" pattern { "," pattern } ")"` — tuple
    /// destructuring, nestable: `let (a, (b, c)) = pair;`.
    fn parse_bind_pat(&mut self) -> Result<crate::ast::BindPat> {
        if self.check(&TokenKind::LParen) {
            self.advance();
            let mut pats = Vec::new();
            loop {
                pats.push(self.parse_bind_pat()?);
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
            }
            let close = self.expect(&TokenKind::RParen)?;
            if pats.is_empty() {
                return Err(Error::parse(
                    "a destructuring pattern needs at least one name",
                    close.span,
                ));
            }
            Ok(crate::ast::BindPat::Tuple(pats))
        } else {
            Ok(crate::ast::BindPat::Name(self.expect_ident()?))
        }
    }

    /// `"@global" identifier [ ":" type ] "=" expression ";"`
    ///
    /// Always mutable and persistent (see `Engine::globals_handle`); the
    /// name must be SCREAMING_SNAKE_CASE, Rust-const style.
    fn parse_global_decl(&mut self) -> Result<VarDecl> {
        self.advance(); // @global
        let name = self.expect_ident()?;
        if !is_screaming_snake(&name.name) {
            return Err(Error::parse(
                format!(
                    "`@global` names must be UPPERCASE (SCREAMING_SNAKE_CASE), got `{}`",
                    name.name
                ),
                name.span,
            ));
        }
        let ty = if self.eat(&TokenKind::Colon) {
            Some(self.parse_type()?)
        } else {
            None
        };
        self.expect(&TokenKind::Eq)?;
        let init = self.parse_expr()?;
        self.expect(&TokenKind::Semi)?;
        Ok(VarDecl {
            mutable: true,
            global: true,
            pattern: crate::ast::BindPat::Name(name),
            ty,
            init,
        })
    }

    /// `@js name(p: T, ...) { raw body }@` — the lexer captured the
    /// whole block as one token; sub-parse the signature text here.
    fn parse_js_decl(&mut self, signature: String, body: String) -> Result<JsDecl> {
        let token_span = self.peek().span;
        self.advance(); // the JsBlock token
        let tokens = Lexer::new(&signature).tokenize().map_err(|e| {
            Error::parse(
                format!("invalid `@js` signature: {}", e.message),
                token_span,
            )
        })?;
        let mut sub = Parser::new(tokens);
        let name = sub
            .expect_ident()
            .map_err(|e| Error::parse(e.message.clone(), token_span))?;
        sub.expect(&TokenKind::LParen)
            .map_err(|e| Error::parse(e.message.clone(), token_span))?;
        let mut params = Vec::new();
        if !sub.check(&TokenKind::RParen) {
            loop {
                let pname = sub
                    .expect_ident()
                    .map_err(|e| Error::parse(e.message.clone(), token_span))?;
                sub.expect(&TokenKind::Colon)
                    .map_err(|e| Error::parse(e.message.clone(), token_span))?;
                let ty = sub
                    .parse_type()
                    .map_err(|e| Error::parse(e.message.clone(), token_span))?;
                if sub.eat(&TokenKind::Eq) {
                    return Err(Error::parse(
                        "`@js` parameters cannot have defaults",
                        token_span,
                    ));
                }
                params.push(Param {
                    name: pname,
                    ty,
                    default: None,
                });
                if !sub.eat(&TokenKind::Comma) {
                    break;
                }
            }
        }
        sub.expect(&TokenKind::RParen)
            .map_err(|e| Error::parse(e.message.clone(), token_span))?;
        if !sub.at_end() {
            return Err(Error::parse(
                format!("unexpected trailing text in `@js` signature `{signature}`"),
                token_span,
            ));
        }
        // Sub-lexer spans are relative to the signature text; the
        // signature starts right after `@js` in the main source.
        let mut name = name;
        name.span = remap_span(name.span, token_span);
        let mut params = params;
        for p in &mut params {
            p.name.span = remap_span(p.name.span, token_span);
            remap_type_spans(&mut p.ty, token_span);
        }
        Ok(JsDecl { name, params, body })
    }

    /// `"fn" identifier "(" [ parameters ] ")" [ ":" type ] block`
    fn parse_fn_decl(&mut self) -> Result<FnDecl> {
        self.advance(); // fn
        let mut name = self.expect_ident()?;
        // `fn Point::len(..)`: a method is an ordinary function whose name
        // is prefixed with its type (`Point::len`); method-call syntax
        // `p.len()` resolves that name.
        while self.eat(&TokenKind::ColonColon) {
            let seg = self.expect_ident()?;
            name.name.push_str("::");
            name.name.push_str(&seg.name);
            name.span = name.span.to(seg.span);
        }
        self.expect(&TokenKind::LParen)?;

        let mut params = Vec::new();
        let mut seen_default = false;
        if !self.check(&TokenKind::RParen) {
            loop {
                let pname = self.expect_ident()?;
                self.expect(&TokenKind::Colon)?;
                let ty = self.parse_type()?;
                let default = if self.eat(&TokenKind::Eq) {
                    Some(self.parse_expr()?)
                } else {
                    None
                };

                if default.is_some() {
                    seen_default = true;
                } else if seen_default {
                    return Err(Error::parse(
                        format!(
                            "parameter `{}` has no default but follows a parameter with one",
                            pname.name
                        ),
                        pname.span,
                    ));
                }
                params.push(Param {
                    name: pname,
                    ty,
                    default,
                });

                if !self.eat(&TokenKind::Comma) {
                    break;
                }
            }
        }
        self.expect(&TokenKind::RParen)?;

        let ret = if self.eat(&TokenKind::Colon) {
            Some(self.parse_type()?)
        } else {
            None
        };
        let body = self.parse_block()?;
        Ok(FnDecl {
            name,
            params,
            ret,
            body,
        })
    }

    /// `json` followed by an identifier and `=` starts an object declaration.
    fn is_object_decl_start(&self) -> bool {
        matches!(self.kind_at(1), TokenKind::Ident(_)) && matches!(self.kind_at(2), TokenKind::Eq)
    }

    /// `"json" identifier "=" "{" [ field { "," field } [ "," ] ] "}" ";"`
    fn parse_object_decl(&mut self) -> Result<ObjectDecl> {
        self.advance(); // json
        let name = self.expect_ident()?;
        self.expect(&TokenKind::Eq)?;
        self.expect(&TokenKind::LBrace)?;

        let mut fields = Vec::new();
        while !self.check(&TokenKind::RBrace) {
            let fname = self.expect_ident()?;
            self.expect(&TokenKind::Colon)?;
            let ty = self.parse_type()?;
            fields.push(FieldDecl { name: fname, ty });
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        self.expect(&TokenKind::RBrace)?;
        self.expect(&TokenKind::Semi)?;
        Ok(ObjectDecl { name, fields })
    }

    /// `"{" { statement | declaration } "}"`
    fn parse_block(&mut self) -> Result<Block> {
        let open = self.expect(&TokenKind::LBrace)?;
        let mut stmts = Vec::new();
        while !self.check(&TokenKind::RBrace) {
            if self.at_end() {
                return Err(Error::parse(
                    "unclosed block: expected `}`",
                    self.peek().span,
                ));
            }
            stmts.push(self.parse_stmt()?);
        }
        let close = self.expect(&TokenKind::RBrace)?;
        Ok(Block {
            stmts,
            span: open.span.to(close.span),
        })
    }

    /// `enum Name { A, B, C }` (a trailing comma is allowed)
    fn parse_enum_decl(&mut self) -> Result<EnumDecl> {
        self.advance(); // enum
        let name = self.expect_ident()?;
        self.expect(&TokenKind::LBrace)?;
        let mut variants: Vec<EnumVariant> = Vec::new();
        while !self.check(&TokenKind::RBrace) {
            let v = self.expect_ident()?;
            if variants.iter().any(|x| x.name.name == v.name) {
                return Err(Error::parse(
                    format!("duplicate variant `{}` in enum `{}`", v.name, name.name),
                    v.span,
                ));
            }
            let fields = self.parse_variant_fields(&v)?;
            variants.push(EnumVariant { name: v, fields });
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        let close = self.expect(&TokenKind::RBrace)?;
        if variants.is_empty() {
            return Err(Error::parse(
                "an enum needs at least one variant",
                close.span,
            ));
        }
        Ok(EnumDecl { name, variants })
    }

    /// The optional payload of an enum variant: tuple-style
    /// `(f64, str)` or named-style `{ w: f64, h: f64 }`. The two
    /// cannot mix in one variant; an empty tuple is a unit variant.
    fn parse_variant_fields(&mut self, v: &Ident) -> Result<Vec<VariantField>> {
        if self.check(&TokenKind::LParen) {
            self.advance();
            let mut fields = Vec::new();
            while !self.check(&TokenKind::RParen) {
                let ty = self.parse_type()?;
                fields.push(VariantField { name: None, ty });
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
            }
            self.expect(&TokenKind::RParen)?;
            return Ok(fields);
        }
        if self.check(&TokenKind::LBrace) {
            self.advance();
            let mut fields: Vec<VariantField> = Vec::new();
            while !self.check(&TokenKind::RBrace) {
                let fname = self.expect_ident()?;
                let duplicate = fields.iter().any(|f| match &f.name {
                    Some(n) => n.name == fname.name,
                    None => false,
                });
                if duplicate {
                    return Err(Error::parse(
                        format!("duplicate field `{}` in variant `{}`", fname.name, v.name),
                        fname.span,
                    ));
                }
                self.expect(&TokenKind::Colon)?;
                let ty = self.parse_type()?;
                fields.push(VariantField {
                    name: Some(fname),
                    ty,
                });
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
            }
            self.expect(&TokenKind::RBrace)?;
            return Ok(fields);
        }
        Ok(Vec::new())
    }

    /// `import a;`, `import a::b::c;`, or a selective
    /// `import a::{x, y};` (the braces disambiguate the last
    /// segment from a file path: `a::b` names file `a/b.ntek`,
    /// `a::{b}` names item `b` of module `a`).
    fn parse_import(&mut self) -> Result<StmtKind> {
        self.advance(); // import
        let mut path = vec![self.expect_ident()?];
        while self.check(&TokenKind::ColonColon) && *self.kind_at(1) != TokenKind::LBrace {
            self.advance();
            path.push(self.expect_ident()?);
        }
        if self.eat(&TokenKind::ColonColon) {
            self.expect(&TokenKind::LBrace)?;
            let mut names = Vec::new();
            if !self.check(&TokenKind::RBrace) {
                loop {
                    names.push(self.expect_ident()?);
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                    if self.check(&TokenKind::RBrace) {
                        break;
                    }
                }
            }
            self.expect(&TokenKind::RBrace)?;
            self.expect(&TokenKind::Semi)?;
            return Ok(StmtKind::ImportSelective { path, names });
        }
        self.expect(&TokenKind::Semi)?;
        Ok(StmtKind::Import(path))
    }

    /// `{ pattern => body, ... }`. As a statement an arm body may be a block;
    /// as an expression every body is an expression (`{` starts an object).
    fn parse_match_arms(&mut self) -> Result<Vec<MatchArm>> {
        let open = self.expect(&TokenKind::LBrace)?;
        let mut arms = Vec::new();
        while !self.check(&TokenKind::RBrace) {
            if self.at_end() {
                return Err(Error::parse(
                    "unclosed match: expected `}`",
                    self.peek().span,
                ));
            }
            let start = self.peek().span;
            let pattern = self.parse_pat()?;
            self.expect(&TokenKind::FatArrow)?;
            // `{` after `=>` is always a block (Rust's rule): a block arm
            // in value position contributes its tail value. An object
            // literal arm needs parentheses: `_ => ({ a: 1 })`.
            let body = if self.check(&TokenKind::LBrace) {
                ArmBody::Block(self.parse_block()?)
            } else {
                ArmBody::Expr(self.parse_expr()?)
            };
            let is_block = matches!(body, ArmBody::Block(_));
            let span = start.to(self.prev_span());
            arms.push(MatchArm {
                pattern,
                body,
                span,
            });
            if !self.eat(&TokenKind::Comma) && !is_block && !self.check(&TokenKind::RBrace) {
                return Err(Error::parse(
                    format!(
                        "expected `,` or `}}` after a match arm, found `{}`",
                        self.peek().kind
                    ),
                    self.peek().span,
                ));
            }
        }
        self.expect(&TokenKind::RBrace)?;
        if arms.is_empty() {
            return Err(Error::parse("a match needs at least one arm", open.span));
        }
        Ok(arms)
    }

    /// `pattern = alternative { "|" alternative }`
    fn parse_pat(&mut self) -> Result<Pat> {
        let span = self.peek().span;
        self.descend(span)?;
        let first = self.parse_pat_alternative()?;
        let result = if self.check(&TokenKind::Pipe) {
            let mut alts = vec![first];
            while self.eat(&TokenKind::Pipe) {
                alts.push(self.parse_pat_alternative()?);
            }
            let span = span.to(self.prev_span());
            Pat {
                kind: PatKind::Or(alts),
                span,
            }
        } else {
            first
        };
        self.ascend();
        Ok(result)
    }

    fn parse_pat_alternative(&mut self) -> Result<Pat> {
        let tok = self.peek().clone();
        let kind = match tok.kind.clone() {
            TokenKind::Int(n) => {
                self.advance();
                PatKind::Int(n)
            }
            TokenKind::Minus => {
                self.advance();
                match self.peek().kind.clone() {
                    TokenKind::Int(n) => {
                        self.advance();
                        PatKind::Int(-n)
                    }
                    other => {
                        return Err(Error::parse(
                            format!("expected a number after `-` in a pattern, found `{other}`"),
                            self.peek().span,
                        ));
                    }
                }
            }
            TokenKind::Str(s) => {
                self.advance();
                PatKind::Str(s)
            }
            TokenKind::Template(s) => {
                let span = tok.span;
                self.advance();
                PatKind::Str(static_template_text(&s, span)?)
            }
            TokenKind::True => {
                self.advance();
                PatKind::Bool(true)
            }
            TokenKind::False => {
                self.advance();
                PatKind::Bool(false)
            }
            TokenKind::LParen => {
                self.advance();
                let first = self.parse_pat()?;
                if !self.check(&TokenKind::Comma) {
                    // Plain grouping: `(pat)` is just `pat`.
                    self.expect(&TokenKind::RParen)?;
                    return Ok(first);
                }
                // Tuple pattern: `(a, b)`, `(a,)` for a 1-tuple.
                let mut elems = vec![first];
                while self.eat(&TokenKind::Comma) {
                    if self.check(&TokenKind::RParen) {
                        break;
                    }
                    elems.push(self.parse_pat()?);
                }
                self.expect(&TokenKind::RParen)?;
                PatKind::Tuple(elems)
            }
            TokenKind::Ident(name) => {
                self.advance();
                if name == "_" {
                    PatKind::Wildcard
                } else if name == "none"
                    && !self.check(&TokenKind::ColonColon)
                    && !self.check(&TokenKind::LParen)
                    && !self.check(&TokenKind::LBrace)
                {
                    PatKind::None
                } else {
                    let mut segments = vec![name.clone()];
                    while self.eat(&TokenKind::ColonColon) {
                        segments.push(self.expect_ident()?.name);
                    }
                    if self.check(&TokenKind::LParen)
                        && !matches!(name.as_str(), "some" | "ok" | "err" | "none")
                    {
                        // Tuple-style payload: `Circle(a, b)` (bare or
                        // qualified). `some/ok/err` keep their meaning
                        // as option/result constructors.
                        self.advance();
                        let mut args = Vec::new();
                        while !self.check(&TokenKind::RParen) {
                            args.push(self.parse_pat()?);
                            if !self.eat(&TokenKind::Comma) {
                                break;
                            }
                        }
                        self.expect(&TokenKind::RParen)?;
                        PatKind::Variant {
                            segments,
                            args,
                            named: Vec::new(),
                            rest: false,
                        }
                    } else if self.check(&TokenKind::LBrace) {
                        // Named-style payload: `Rect { w }` (shorthand),
                        // `Rect { w: x }` (rename), `Rect { .. }` (rest).
                        self.advance();
                        let mut named = Vec::new();
                        let mut rest = false;
                        while !self.check(&TokenKind::RBrace) {
                            if self.eat(&TokenKind::DotDot) {
                                rest = true;
                                break;
                            }
                            let fname = self.expect_ident()?;
                            let rename = if self.eat(&TokenKind::Colon) {
                                Some(self.expect_ident()?.name)
                            } else {
                                None
                            };
                            named.push((fname.name, rename));
                            if !self.eat(&TokenKind::Comma) {
                                break;
                            }
                        }
                        self.expect(&TokenKind::RBrace)?;
                        PatKind::Variant {
                            segments,
                            args: Vec::new(),
                            named,
                            rest,
                        }
                    } else if segments.len() == 1
                        && self.check(&TokenKind::LParen)
                        && matches!(name.as_str(), "some" | "ok" | "err")
                    {
                        // `some(p)` / `ok(p)` / `err(p)` constructors take
                        // exactly one pattern.
                        self.advance();
                        let inner = Box::new(self.parse_pat()?);
                        self.expect(&TokenKind::RParen)?;
                        match name.as_str() {
                            "some" => PatKind::Some(inner),
                            "ok" => PatKind::Ok(inner),
                            _ => PatKind::Err(inner),
                        }
                    } else if segments.len() == 1 {
                        PatKind::Ident(name)
                    } else {
                        PatKind::Variant {
                            segments,
                            args: Vec::new(),
                            named: Vec::new(),
                            rest: false,
                        }
                    }
                }
            }
            other => {
                return Err(Error::parse(
                    format!("expected a pattern, found `{other}`"),
                    tok.span,
                ));
            }
        };
        Ok(Pat {
            kind,
            span: tok.span.to(self.prev_span()),
        })
    }

    fn parse_return(&mut self) -> Result<StmtKind> {
        self.advance(); // return
        let value = if self.check(&TokenKind::Semi) {
            None
        } else {
            Some(self.parse_expr()?)
        };
        self.expect(&TokenKind::Semi)?;
        Ok(StmtKind::Return(value))
    }

    /// Both `if expr block [else ...]` and `if let pattern = expr block [else block]`.
    fn parse_if(&mut self) -> Result<IfStmt> {
        self.advance(); // if

        if self.eat(&TokenKind::Let) {
            let pattern = self.parse_pat()?;
            self.expect(&TokenKind::Eq)?;
            let value = self.parse_expr()?;
            let then_block = self.parse_block()?;
            let else_branch = if self.eat(&TokenKind::Else) {
                if self.check(&TokenKind::If) {
                    let span = self.peek().span;
                    self.descend(span)?;
                    let inner = self.parse_if()?;
                    self.ascend();
                    Some(Box::new(ElseBranch::If(inner)))
                } else {
                    Some(Box::new(ElseBranch::Block(self.parse_block()?)))
                }
            } else {
                None
            };
            return Ok(IfStmt {
                cond: IfCond::Let { pattern, value },
                then_block,
                else_branch,
            });
        }

        let cond = self.parse_expr()?;
        let then_block = self.parse_block()?;
        let else_branch = if self.eat(&TokenKind::Else) {
            if self.check(&TokenKind::If) {
                let span = self.peek().span;
                self.descend(span)?;
                let inner = self.parse_if()?;
                self.ascend();
                Some(Box::new(ElseBranch::If(inner)))
            } else {
                Some(Box::new(ElseBranch::Block(self.parse_block()?)))
            }
        } else {
            None
        };
        Ok(IfStmt {
            cond: IfCond::Expr(cond),
            then_block,
            else_branch,
        })
    }

    fn parse_while(&mut self) -> Result<StmtKind> {
        self.advance(); // while
        let cond = self.parse_expr()?;
        let body = self.parse_block()?;
        Ok(StmtKind::While { cond, body })
    }

    /// Three forms:
    ///   `for i in a..b { }` / `for i in a..=b { }`   numeric range
    ///   `for x in expr { }`                          each element
    ///   `for k, v in expr { }`                       (index, element) or (key, value)
    fn parse_for(&mut self) -> Result<StmtKind> {
        self.advance(); // for
        let first = self.expect_ident()?;
        let mut vars = vec![first];
        if self.eat(&TokenKind::Comma) {
            vars.push(self.expect_ident()?);
        }
        self.expect(&TokenKind::In)?;
        let start = self.parse_expr()?;

        let inclusive = if self.eat(&TokenKind::DotDotEq) {
            Some(true)
        } else if self.eat(&TokenKind::DotDot) {
            Some(false)
        } else {
            None
        };

        let Some(inclusive) = inclusive else {
            let body = self.parse_block()?;
            return Ok(StmtKind::ForEach {
                vars,
                iter: start,
                body,
            });
        };

        if vars.len() != 1 {
            return Err(Error::parse(
                "a range loop takes a single loop variable",
                vars[1].span,
            ));
        }
        let var = vars.remove(0);
        let end = self.parse_expr()?;
        let body = self.parse_block()?;
        Ok(StmtKind::For {
            var,
            range: RangeExpr {
                start,
                end,
                inclusive,
            },
            body,
        })
    }

    // ====================================================================
    // Types
    // ====================================================================

    /// `type = primitive | generic | identifier ;`
    pub fn parse_type(&mut self) -> Result<TypeExpr> {
        let span = self.peek().span;
        self.descend(span)?;
        let result = self.parse_type_inner();
        self.ascend();
        result
    }

    fn parse_type_inner(&mut self) -> Result<TypeExpr> {
        let start = self.peek().span;

        // `json` is a keyword token but also a valid type name.
        if self.check(&TokenKind::Json) {
            self.advance();
            return Ok(TypeExpr {
                kind: TypeExprKind::Named("json".to_string()),
                span: start,
            });
        }

        // `fn(params) -> ret` function type (`fn` is a keyword token too).
        if self.check(&TokenKind::Fn) {
            self.advance();
            self.expect(&TokenKind::LParen)?;
            let mut params = Vec::new();
            if !self.check(&TokenKind::RParen) {
                loop {
                    params.push(self.parse_type()?);
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
            }
            self.expect(&TokenKind::RParen)?;
            self.expect(&TokenKind::Minus)?;
            self.expect(&TokenKind::Gt)?;
            let ret = Box::new(self.parse_type()?);
            return Ok(TypeExpr {
                kind: TypeExprKind::Function { params, ret },
                span: start.to(self.prev_span()),
            });
        }

        let name = self.expect_ident()?;
        match name.name.as_str() {
            "vec" | "option" | "task" => {
                self.expect(&TokenKind::Lt)?;
                let inner = Box::new(self.parse_type()?);
                let close = self.expect_gt()?;
                let kind = match name.name.as_str() {
                    "vec" => TypeExprKind::Vec(inner),
                    "task" => TypeExprKind::Task(inner),
                    _ => TypeExprKind::Option(inner),
                };
                Ok(TypeExpr {
                    kind,
                    span: start.to(close.span),
                })
            }
            "result" => {
                self.expect(&TokenKind::Lt)?;
                let ok = Box::new(self.parse_type()?);
                self.expect(&TokenKind::Comma)?;
                let err = Box::new(self.parse_type()?);
                let close = self.expect_gt()?;
                Ok(TypeExpr {
                    kind: TypeExprKind::Result(ok, err),
                    span: start.to(close.span),
                })
            }
            "tuple" => {
                self.expect(&TokenKind::Lt)?;
                let mut elems = Vec::new();
                if !self.check(&TokenKind::Gt) {
                    loop {
                        elems.push(self.parse_type()?);
                        if !self.eat(&TokenKind::Comma) {
                            break;
                        }
                    }
                }
                let close = self.expect_gt()?;
                if elems.is_empty() {
                    return Err(Error::parse(
                        "`tuple` needs at least one type element",
                        start.to(close.span),
                    ));
                }
                Ok(TypeExpr {
                    kind: TypeExprKind::Tuple(elems),
                    span: start.to(close.span),
                })
            }
            _ => {
                // Qualified type names: `mod::Point` (joined into one
                // string; the checker resolves it against the
                // referencing file's module bindings).
                let mut joined = name.name.clone();
                let mut end = name.span;
                while self.eat(&TokenKind::ColonColon) {
                    let seg = self.expect_ident()?;
                    joined.push_str("::");
                    joined.push_str(&seg.name);
                    end = seg.span;
                }
                Ok(TypeExpr {
                    kind: TypeExprKind::Named(joined),
                    span: name.span.to(end),
                })
            }
        }
    }

    // ====================================================================
    // Expressions (spec §7.5)
    //
    //   assignment (right-assoc)  <  ?:  <  ||  <  &&  <  == !=
    //   <  < > <= >=  <  + -  <  * / %  <  unary ! -  <  postfix ( ) [ ] .
    // ====================================================================

    pub fn parse_expr(&mut self) -> Result<Expr> {
        let span = self.peek().span;
        self.descend(span)?;
        let result = self.parse_assignment();
        self.ascend();
        result
    }

    /// `assignment = conditional | postfix assignment_op assignment`
    fn parse_assignment(&mut self) -> Result<Expr> {
        let lhs = self.parse_conditional()?;

        let op = match &self.peek().kind {
            TokenKind::Eq => AssignOp::Assign,
            TokenKind::PlusEq => AssignOp::Add,
            TokenKind::MinusEq => AssignOp::Sub,
            TokenKind::StarEq => AssignOp::Mul,
            TokenKind::SlashEq => AssignOp::Div,
            _ => return Ok(lhs),
        };

        if !matches!(
            lhs.kind,
            ExprKind::Ident(_) | ExprKind::Index { .. } | ExprKind::Field { .. }
        ) {
            return Err(Error::parse("invalid assignment target", lhs.span));
        }

        self.advance();
        let span = self.peek().span;
        self.descend(span)?;
        let value = self.parse_assignment()?; // right-associative
        self.ascend();
        let span = lhs.span.to(value.span);
        Ok(Expr {
            kind: ExprKind::Assign {
                op,
                target: Box::new(lhs),
                value: Box::new(value),
            },
            span,
        })
    }

    /// `conditional = logical_or [ "?" expression ":" expression ]`
    fn parse_conditional(&mut self) -> Result<Expr> {
        let cond = self.parse_binary(1)?;
        if !self.eat(&TokenKind::Question) {
            return Ok(cond);
        }
        let then = self.parse_expr()?;
        self.expect(&TokenKind::Colon)?;
        let otherwise = self.parse_expr()?;
        let span = cond.span.to(otherwise.span);
        Ok(Expr {
            kind: ExprKind::Ternary {
                cond: Box::new(cond),
                then: Box::new(then),
                otherwise: Box::new(otherwise),
            },
            span,
        })
    }

    /// Precedence climbing over `|| && == != < > <= >= + - * / %`.
    /// All of these are left-associative.
    fn parse_binary(&mut self, min_prec: u8) -> Result<Expr> {
        // A flat chain `a + b + c + ...` builds a left-nested tree, so each
        // link counts as one level of nesting.
        let base_depth = self.depth;
        let outer_peak = std::mem::replace(&mut self.peak, base_depth);
        let mut lhs = self.parse_unary()?;
        loop {
            let Some((prec, op)) = binary_op(&self.peek().kind) else {
                break;
            };
            if prec < min_prec {
                break;
            }
            let op_span = self.advance().span;
            self.link(op_span)?;
            self.descend(op_span)?;
            let rhs = self.parse_binary(prec + 1)?;
            let span = lhs.span.to(rhs.span);
            lhs = Expr {
                kind: ExprKind::Binary {
                    op,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span,
            };
        }
        self.depth = base_depth;
        self.peak = self.peak.max(outer_peak);
        Ok(lhs)
    }

    /// `unary = ( "!" | "-" | "try" ) unary | postfix`
    fn parse_unary(&mut self) -> Result<Expr> {
        if self.check(&TokenKind::Try) {
            let tok = self.advance();
            self.descend(tok.span)?;
            let operand = self.parse_unary()?;
            self.ascend();
            let span = tok.span.to(operand.span);
            return Ok(Expr {
                kind: ExprKind::Try(Box::new(operand)),
                span,
            });
        }
        let op = match &self.peek().kind {
            TokenKind::Bang => Some(UnaryOp::Not),
            TokenKind::Minus => Some(UnaryOp::Neg),
            _ => None,
        };
        if let Some(op) = op {
            let tok = self.advance();
            self.descend(tok.span)?;
            let operand = self.parse_unary()?;
            self.ascend();
            let span = tok.span.to(operand.span);
            return Ok(Expr {
                kind: ExprKind::Unary {
                    op,
                    expr: Box::new(operand),
                },
                span,
            });
        }
        self.parse_postfix()
    }

    /// `postfix = primary { "(" [ arguments ] ")" | "[" index "]" | "["
    /// slice "]" | "." identifier }` where `slice` is
    /// `[start? ".." end?]`.
    fn parse_postfix(&mut self) -> Result<Expr> {
        // `a.b.c(...)[0]...` also builds a left-nested tree.
        let base_depth = self.depth;
        let outer_peak = std::mem::replace(&mut self.peak, base_depth);
        let mut expr = self.parse_primary()?;
        loop {
            // `Shape::Rect { w: 2 }` — named-style variant construction:
            // only after a qualified path, and only when the braces hold
            // a field list (`ident :`), so `for x in mod::v { .. }` and
            // block bodies are never swallowed.
            let ctor = self.check(&TokenKind::LBrace)
                && matches!(expr.kind, ExprKind::Path { ref segments } if segments.len() >= 2)
                && matches!(self.kind_at(1), TokenKind::Ident(_))
                && matches!(self.kind_at(2), TokenKind::Colon);
            if self.check(&TokenKind::LParen)
                || self.check(&TokenKind::LBracket)
                || self.check(&TokenKind::Dot)
                || ctor
            {
                let span = self.peek().span;
                self.link(span)?;
                self.descend(span)?;
            }
            if self.check(&TokenKind::LParen) {
                self.advance();
                let mut args = Vec::new();
                if !self.check(&TokenKind::RParen) {
                    loop {
                        // Named argument: `label: expr` (an identifier
                        // followed by a single colon; `::` paths and
                        // ternaries cannot look like this at arg start).
                        let label = if matches!(self.peek().kind, TokenKind::Ident(_))
                            && matches!(self.kind_at(1), TokenKind::Colon)
                        {
                            let id = self.expect_ident()?;
                            self.expect(&TokenKind::Colon)?;
                            Some(id)
                        } else {
                            None
                        };
                        let value = self.parse_expr()?;
                        let arg = match label {
                            Some(label) => {
                                let span = label.span.to(value.span);
                                Expr {
                                    kind: ExprKind::NamedArg {
                                        label,
                                        expr: Box::new(value),
                                    },
                                    span,
                                }
                            }
                            None => value,
                        };
                        args.push(arg);
                        if !self.eat(&TokenKind::Comma) {
                            break;
                        }
                    }
                }
                let close = self.expect(&TokenKind::RParen)?;
                let span = expr.span.to(close.span);
                expr = make_call(expr, args, span)?;
            } else if ctor {
                self.advance(); // {
                let mut fields = Vec::new();
                while !self.check(&TokenKind::RBrace) {
                    if self.check(&TokenKind::DotDot) {
                        return Err(Error::parse(
                            "variant construction does not take `..base`",
                            self.peek().span,
                        ));
                    }
                    let fname = self.expect_ident()?;
                    self.expect(&TokenKind::Colon)?;
                    let value = self.parse_expr()?;
                    fields.push(ObjectField::Field { name: fname, value });
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                let close = self.expect(&TokenKind::RBrace)?;
                let span = expr.span.to(close.span);
                let ExprKind::Path { segments } = &expr.kind else {
                    unreachable!("`ctor` is only true after a qualified path");
                };
                expr = Expr {
                    kind: ExprKind::StructCtor {
                        path: segments.clone(),
                        fields,
                    },
                    span,
                };
            } else if self.check(&TokenKind::LBracket) {
                self.advance();
                // Slice: `v[a..b]`, `v[a..]`, `v[..b]`, `v[..]`. `..` is
                // not a binary operator, so an index expression stops
                // before it and the two forms never collide.
                let start = if self.check(&TokenKind::DotDot) {
                    None
                } else {
                    Some(Box::new(self.parse_expr()?))
                };
                if self.eat(&TokenKind::DotDot) {
                    let end = if self.check(&TokenKind::RBracket) {
                        None
                    } else {
                        Some(Box::new(self.parse_expr()?))
                    };
                    let close = self.expect(&TokenKind::RBracket)?;
                    let span = expr.span.to(close.span);
                    expr = Expr {
                        kind: ExprKind::Slice {
                            target: Box::new(expr),
                            start,
                            end,
                        },
                        span,
                    };
                } else {
                    let index = start.expect("an index expression precedes `]`");
                    let close = self.expect(&TokenKind::RBracket)?;
                    let span = expr.span.to(close.span);
                    expr = Expr {
                        kind: ExprKind::Index {
                            target: Box::new(expr),
                            index,
                        },
                        span,
                    };
                }
            } else if self.check(&TokenKind::Question) && self.question_is_postfix() {
                let q = self.advance();
                let span = expr.span.to(q.span);
                expr = Expr {
                    kind: ExprKind::Question(Box::new(expr)),
                    span,
                };
            } else if self.check(&TokenKind::Dot) {
                self.advance();
                // `t.0` — positional access on a tuple. (`1.5` is a single
                // float token from the lexer, so this cannot swallow one.)
                let name = match self.peek().kind.clone() {
                    TokenKind::Int(n) => {
                        let tok = self.advance();
                        Ident {
                            name: n.to_string(),
                            span: tok.span,
                        }
                    }
                    _ => self.expect_ident()?,
                };
                let span = expr.span.to(name.span);
                expr = Expr {
                    kind: ExprKind::Field {
                        target: Box::new(expr),
                        name,
                    },
                    span,
                };
            } else {
                break;
            }
        }
        self.depth = base_depth;
        self.peak = self.peak.max(outer_peak);
        Ok(expr)
    }

    /// `lambda = "|" [ params ] "|" body | "||" body`
    /// `body = block | binary_expr` (no ternary: parenthesise if needed)
    fn parse_lambda(&mut self) -> Result<Expr> {
        let start = self.peek().span;
        let mut params = Vec::new();
        if self.eat(&TokenKind::OrOr) {
            // `|| body` — empty parameter list (OrOr in operand position
            // can only be this; binary `||` is handled by parse_binary).
            params = Vec::new();
        } else {
            self.expect(&TokenKind::Pipe)?;
            if !self.check(&TokenKind::Pipe) {
                loop {
                    let name = self.expect_ident()?;
                    let ty = if self.eat(&TokenKind::Colon) {
                        Some(self.parse_type()?)
                    } else {
                        None
                    };
                    params.push(crate::ast::LambdaParam { name, ty });
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
            }
            self.expect(&TokenKind::Pipe)?;
        }
        let body = if self.check(&TokenKind::LBrace) {
            crate::ast::LambdaBody::Block(self.parse_block()?)
        } else {
            crate::ast::LambdaBody::Expr(Box::new(self.parse_binary(1)?))
        };
        Ok(Expr {
            kind: ExprKind::Lambda { params, body },
            span: start.to(self.prev_span()),
        })
    }

    /// `("ok" | "err" | "some") "(" expression ")"`
    fn parse_construct(&mut self) -> Result<Expr> {
        let start = self.advance();
        let kind = match &start.kind {
            TokenKind::Ident(n) if n == "ok" => crate::ast::CtorKind::Ok,
            TokenKind::Ident(n) if n == "err" => crate::ast::CtorKind::Err,
            _ => crate::ast::CtorKind::Some,
        };
        self.expect(&TokenKind::LParen)?;
        let arg = self.parse_expr()?;
        let close = self.expect(&TokenKind::RParen)?;
        Ok(Expr {
            kind: ExprKind::Construct {
                kind,
                arg: Some(Box::new(arg)),
            },
            span: start.span.to(close.span),
        })
    }

    fn parse_primary(&mut self) -> Result<Expr> {
        let tok = self.peek().clone();
        let kind = match tok.kind {
            TokenKind::Int(n) => {
                self.advance();
                ExprKind::Int(n)
            }
            TokenKind::Float(x) => {
                self.advance();
                ExprKind::Float(x)
            }
            TokenKind::Str(s) => {
                self.advance();
                ExprKind::Str(s)
            }
            TokenKind::Template(s) => {
                self.advance();
                ExprKind::Template(template_pieces(&s, tok.span)?)
            }
            TokenKind::True => {
                self.advance();
                ExprKind::Bool(true)
            }
            TokenKind::False => {
                self.advance();
                ExprKind::Bool(false)
            }
            TokenKind::Pipe | TokenKind::OrOr => {
                // `|| || || x` recurses without passing any other guard.
                self.descend(tok.span)?;
                let lambda = self.parse_lambda();
                self.ascend();
                return lambda;
            }
            TokenKind::Ident(name) => {
                if (name == "decode" || name == "deserialize")
                    && matches!(self.kind_at(1), TokenKind::Lt)
                {
                    return self.parse_decode(name == "deserialize");
                }
                if matches!(name.as_str(), "ok" | "err" | "some")
                    && matches!(self.kind_at(1), TokenKind::LParen)
                {
                    return self.parse_construct();
                }
                if name == "none" && !matches!(self.kind_at(1), TokenKind::ColonColon) {
                    // Bare `none` is the empty-option constructor (as in
                    // patterns); a qualified `mod::none` stays a path.
                    let start = self.advance();
                    return Ok(Expr {
                        kind: ExprKind::Construct {
                            kind: crate::ast::CtorKind::None,
                            arg: None,
                        },
                        span: start.span,
                    });
                }
                self.advance();
                if self.check(&TokenKind::ColonColon) {
                    // `Enum::Variant`, `mod::item`, `mod::Enum::Variant`
                    let mut segments = vec![Ident {
                        name,
                        span: tok.span,
                    }];
                    while self.eat(&TokenKind::ColonColon) {
                        segments.push(self.expect_ident()?);
                    }
                    let span = tok.span.to(segments.last().unwrap().span);
                    return Ok(Expr {
                        kind: ExprKind::Path { segments },
                        span,
                    });
                }
                ExprKind::Ident(name)
            }
            TokenKind::Match => {
                self.advance();
                let scrutinee = self.parse_expr()?;
                let arms = self.parse_match_arms()?;
                let span = tok.span.to(self.prev_span());
                return Ok(Expr {
                    kind: ExprKind::Match {
                        scrutinee: Box::new(scrutinee),
                        arms,
                    },
                    span,
                });
            }
            // `if` in expression position: `let x = if c { 1 } else { 2 };`
            // (the branches' tails are the values; `else` is required).
            TokenKind::If => {
                let i = self.parse_if()?;
                let span = tok.span.to(self.prev_span());
                return Ok(Expr {
                    kind: ExprKind::If(Box::new(i)),
                    span,
                });
            }
            TokenKind::Defer => return self.parse_defer(),
            // `typeof(x)` is a keyword in the lexer but is called like a
            // function; the checker/interpreter treat the name `typeof`
            // specially.
            TokenKind::Typeof => {
                self.advance();
                ExprKind::Ident("typeof".to_string())
            }
            TokenKind::LParen => {
                self.advance();
                let first = self.parse_expr()?;
                if self.check(&TokenKind::Comma) {
                    // Tuple literal: `(a, b, ...)`, two or more elements.
                    let mut items = vec![first];
                    while self.eat(&TokenKind::Comma) {
                        if self.check(&TokenKind::RParen) {
                            break; // trailing comma
                        }
                        items.push(self.parse_expr()?);
                    }
                    let close = self.expect(&TokenKind::RParen)?;
                    let span = tok.span.to(close.span);
                    return Ok(Expr {
                        kind: ExprKind::Tuple(items),
                        span,
                    });
                }
                self.expect(&TokenKind::RParen)?;
                return Ok(first);
            }
            TokenKind::LBracket => return self.parse_array(),
            TokenKind::LBrace => return self.parse_object_literal(),
            other => {
                return Err(Error::parse(
                    format!("expected expression, found `{other}`"),
                    tok.span,
                ));
            }
        };
        Ok(Expr {
            kind,
            span: tok.span,
        })
    }

    /// `defer name(args)` — capture a call as data instead of executing
    /// it. The argument syntax matches a call's (labels are parsed the
    /// same way and rejected later by the checker, which keeps the error
    /// span on the label itself).
    fn parse_defer(&mut self) -> Result<Expr> {
        let start = self.advance().span; // `defer`
        let first = self.expect_ident()?;
        let name = if self.check(&TokenKind::ColonColon) {
            // Qualified callee: `defer mod::f(args)` — joined into
            // one name string the checker resolves like a path call.
            let mut joined = first.name.clone();
            let mut end = first.span;
            while self.eat(&TokenKind::ColonColon) {
                let seg = self.expect_ident()?;
                joined.push_str("::");
                joined.push_str(&seg.name);
                end = seg.span;
            }
            Ident {
                name: joined,
                span: first.span.to(end),
            }
        } else {
            first
        };
        self.expect(&TokenKind::LParen)?;
        let mut args = Vec::new();
        if !self.check(&TokenKind::RParen) {
            loop {
                let label = if matches!(self.peek().kind, TokenKind::Ident(_))
                    && matches!(self.kind_at(1), TokenKind::Colon)
                {
                    let id = self.expect_ident()?;
                    self.expect(&TokenKind::Colon)?;
                    Some(id)
                } else {
                    None
                };
                let value = self.parse_expr()?;
                let arg = match label {
                    Some(label) => {
                        let span = label.span.to(value.span);
                        Expr {
                            kind: ExprKind::NamedArg {
                                label,
                                expr: Box::new(value),
                            },
                            span,
                        }
                    }
                    None => value,
                };
                args.push(arg);
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
            }
        }
        let close = self.expect(&TokenKind::RParen)?;
        let span = start.to(close.span);
        Ok(Expr {
            kind: ExprKind::Defer { name, args },
            span,
        })
    }

    /// `decode<Type>(expr)` / `deserialize<Type>(expr)`
    fn parse_decode(&mut self, from_text: bool) -> Result<Expr> {
        let start = self.advance().span; // decode / deserialize
        self.expect(&TokenKind::Lt)?;
        let ty = self.parse_type()?;
        self.expect_gt()?;
        self.expect(&TokenKind::LParen)?;
        let arg = self.parse_expr()?;
        let close = self.expect(&TokenKind::RParen)?;
        Ok(Expr {
            kind: ExprKind::Decode {
                from_text,
                ty,
                arg: Box::new(arg),
            },
            span: start.to(close.span),
        })
    }

    /// `"[" [ expression { "," expression } ] "]"`
    fn parse_array(&mut self) -> Result<Expr> {
        let open = self.expect(&TokenKind::LBracket)?;
        let mut items = Vec::new();
        if !self.check(&TokenKind::RBracket) {
            loop {
                items.push(self.parse_expr()?);
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
            }
        }
        let close = self.expect(&TokenKind::RBracket)?;
        Ok(Expr {
            kind: ExprKind::Array(items),
            span: open.span.to(close.span),
        })
    }

    /// `"{" [ field { "," field } [ "," ] ] "}"` where `field = identifier ":" expression`
    fn parse_object_literal(&mut self) -> Result<Expr> {
        let open = self.expect(&TokenKind::LBrace)?;
        let mut fields = Vec::new();
        while !self.check(&TokenKind::RBrace) {
            // `..base` (struct update) is only allowed as the last entry.
            if self.eat(&TokenKind::DotDot) {
                let base = self.parse_expr()?;
                fields.push(ObjectField::Spread(base));
                break;
            }
            // Keys may be identifiers or JSON-style string literals.
            let name = match self.peek().kind.clone() {
                TokenKind::Str(s) => {
                    let tok = self.advance();
                    Ident {
                        name: s,
                        span: tok.span,
                    }
                }
                TokenKind::Template(s) => {
                    let tok = self.advance();
                    Ident {
                        name: static_template_text(&s, tok.span)?,
                        span: tok.span,
                    }
                }
                _ => self.expect_ident()?,
            };
            self.expect(&TokenKind::Colon)?;
            let value = self.parse_expr()?;
            fields.push(ObjectField::Field { name, value });
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        let close = self.expect(&TokenKind::RBrace)?;
        Ok(Expr {
            kind: ExprKind::Object(fields),
            span: open.span.to(close.span),
        })
    }

    // ====================================================================
    // Cursor helpers
    // ====================================================================

    fn peek(&self) -> &Token {
        &self.tokens[self.pos]
    }

    /// Kind of the token `offset` positions ahead (clamped to `Eof`).
    fn kind_at(&self, offset: usize) -> &TokenKind {
        let i = (self.pos + offset).min(self.tokens.len() - 1);
        &self.tokens[i].kind
    }

    /// Is the `?` at the cursor the postfix `?` operator rather than the
    /// ternary conditional's `?`? Postfix wins when the following token
    /// cannot start a then-expression (binary operators other than unary
    /// `-`, closers, separators). Ambiguous followers (`(`, `[`, `-`,
    /// `!`, literals, identifiers) belong to the ternary, so e.g.
    /// `cond ? -x : y` stays a conditional and `(opt?)[0]` needs the
    /// parentheses to index a `?` result.
    fn question_is_postfix(&self) -> bool {
        use TokenKind::*;
        matches!(
            self.kind_at(1),
            Dot | Plus
                | Star
                | Slash
                | Percent
                | EqEq
                | BangEq
                | Lt
                | LtEq
                | Gt
                | GtEq
                | AndAnd
                | OrOr
                | RParen
                | RBracket
                | RBrace
                | LBrace
                | Comma
                | Semi
                | Colon
                | FatArrow
                | Eof
        )
    }

    fn at_end(&self) -> bool {
        matches!(self.peek().kind, TokenKind::Eof)
    }

    fn advance(&mut self) -> Token {
        let tok = self.tokens[self.pos].clone();
        if !matches!(tok.kind, TokenKind::Eof) {
            self.pos += 1;
        }
        tok
    }

    fn check(&self, kind: &TokenKind) -> bool {
        &self.peek().kind == kind
    }

    fn eat(&mut self, kind: &TokenKind) -> bool {
        if self.check(kind) {
            self.advance();
            true
        } else {
            false
        }
    }

    fn expect(&mut self, kind: &TokenKind) -> Result<Token> {
        if self.check(kind) {
            Ok(self.advance())
        } else {
            let found = self.peek();
            Err(Error::parse(
                format!("expected `{kind}`, found `{}`", found.kind),
                found.span,
            ))
        }
    }

    /// Expect the `>` that closes a generic. `vec<int>= x` lexes `>=` as one
    /// token; split it so the `=` is still seen.
    fn expect_gt(&mut self) -> Result<Token> {
        if self.check(&TokenKind::GtEq) {
            let tok = self.tokens[self.pos].clone();
            let gt = Token {
                kind: TokenKind::Gt,
                span: Span::new(
                    tok.span.start,
                    tok.span.start + 1,
                    tok.span.line,
                    tok.span.col,
                )
                .in_file(tok.span.file),
            };
            self.tokens[self.pos] = Token {
                kind: TokenKind::Eq,
                span: Span::new(
                    tok.span.start + 1,
                    tok.span.end,
                    tok.span.line,
                    tok.span.col + 1,
                )
                .in_file(tok.span.file),
            };
            return Ok(gt);
        }
        self.expect(&TokenKind::Gt)
    }

    fn expect_ident(&mut self) -> Result<Ident> {
        let tok = self.peek().clone();
        match &tok.kind {
            TokenKind::Ident(name) => {
                self.advance();
                Ok(Ident {
                    name: name.clone(),
                    span: tok.span,
                })
            }
            other => Err(Error::parse(
                format!("expected identifier, found `{other}`"),
                tok.span,
            )),
        }
    }

    /// Span of the token just consumed.
    fn prev_span(&self) -> Span {
        self.tokens[self.pos.saturating_sub(1)].span
    }
}

/// Binary operator precedence (higher binds tighter) and its AST operator.
fn binary_op(kind: &TokenKind) -> Option<(u8, BinaryOp)> {
    Some(match kind {
        TokenKind::OrOr => (1, BinaryOp::Or),
        TokenKind::AndAnd => (2, BinaryOp::And),
        TokenKind::EqEq => (3, BinaryOp::Eq),
        TokenKind::BangEq => (3, BinaryOp::Ne),
        TokenKind::Lt => (4, BinaryOp::Lt),
        TokenKind::Gt => (4, BinaryOp::Gt),
        TokenKind::LtEq => (4, BinaryOp::Le),
        TokenKind::GtEq => (4, BinaryOp::Ge),
        TokenKind::Plus => (5, BinaryOp::Add),
        TokenKind::Minus => (5, BinaryOp::Sub),
        TokenKind::Star => (6, BinaryOp::Mul),
        TokenKind::Slash => (6, BinaryOp::Div),
        TokenKind::Percent => (6, BinaryOp::Rem),
        _ => return None,
    })
}

/// Does this string literal contain a `{}`/`{name}` placeholder?
/// (`{{`/`}}` are escaped braces, not placeholders.) The `f` format
/// shorthand applies only to literals that actually interpolate.
fn literal_has_placeholder(text: &str) -> bool {
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '{' {
            continue;
        }
        match chars.peek() {
            // `{{` is an escaped literal brace.
            Some('{') => {
                chars.next();
            }
            // `{}` or `{name}` — a placeholder.
            Some(_) => return true,
            None => {}
        }
    }
    false
}

/// Build a call. `print("..{x}..", a)` and `format("..{x}..", a)` are
/// desugared here: the string literal and its arguments become one template
/// expression, so everything after parsing only deals with plain strings.
fn make_call(callee: Expr, mut args: Vec<Expr>, span: Span) -> Result<Expr> {
    let name = match &callee.kind {
        ExprKind::Ident(n)
            if n == "print"
                || n == "write"
                || n == "flush"
                || n == "format"
                || n == "fmt"
                || n == "f" =>
        {
            Some(n.clone())
        }
        _ => None,
    };
    let Some(name) = name else {
        return Ok(Expr {
            kind: ExprKind::Call {
                callee: Box::new(callee),
                args,
            },
            span,
        });
    };

    // `f` is the format shorthand only when its first argument is a
    // string literal that actually interpolates (`{}`/`{name}`);
    // otherwise `f(...)` is an ordinary call — scripts commonly use
    // `f` as a variable, function, or `@js` function name, and a
    // silent reformat would be a correctness trap.
    let use_literal = match args.first() {
        Some(a) if matches!(a.kind, ExprKind::Str(_)) => {
            name != "f"
                || matches!(&a.kind, ExprKind::Str(t) if literal_has_placeholder(t))
        }
        _ => false,
    };
    if use_literal {
        let Expr {
            kind,
            span: literal,
        } = args.remove(0);
        let ExprKind::Str(text) = kind else {
            return Err(Error::parse(
                "internal error: expected a string literal",
                literal,
            ));
        };
        let pieces = format_pieces(&text, literal, args)?;
        let template = Expr {
            kind: ExprKind::Template(pieces),
            span,
        };
        if name == "format" || name == "fmt" || name == "f" {
            return Ok(template);
        }
        return Ok(Expr {
            kind: ExprKind::Call {
                callee: Box::new(callee),
                args: vec![template],
            },
            span,
        });
    }

    // `format(`...{x}...`)`: a backtick template already interpolates, so
    // `format` just returns it (extra arguments would be unused).
    // `f` is excluded: a backtick first argument is an ordinary call
    // there (see the literal-branch gate above).
    if (name == "format" || name == "fmt")
        && matches!(args.first().map(|a| &a.kind), Some(ExprKind::Template(_)))
    {
        if args.len() > 1 {
            return Err(Error::parse(
                "`format`/`fmt` with a backtick template takes no extra arguments (the template interpolates `${expr}` itself)",
                span,
            ));
        }
        return Ok(args.remove(0));
    }

    if name == "format" || name == "fmt" {
        return Err(Error::parse(
            "`format`/`fmt` needs a string literal as its first argument, e.g. format(\"{x}\")",
            span,
        ));
    }
    if name == "f" {
        // `f` is the format shorthand only when its first argument is
        // a string literal or template (handled above); otherwise it
        // is an ordinary call — scripts commonly use `f` as a variable
        // or closure name, and that must keep working.
        return Ok(Expr {
            kind: ExprKind::Call {
                callee: Box::new(callee),
                args,
            },
            span,
        });
    }
    if args.len() > 1 {
        return Err(Error::parse(
            "`print` takes one value; to print several, start with a string literal: print(\"{} {}\", a, b)",
            span,
        ));
    }
    Ok(Expr {
        kind: ExprKind::Call {
            callee: Box::new(callee),
            args,
        },
        span,
    })
}

/// Split a backtick template string into text and expressions.
///
/// JS-style: `${expr}` embeds any expression (parsed as a sub-expression,
/// so error spans point inside the interpolation). Everything else —
/// including lone `{`, `}`, and `$` — is literal text, so JS/JSON braces
/// need no escaping. An unclosed or empty `${}` is a parse error, and a
/// literal `${` cannot be written directly (`$${x}` is `$` + value of x).
fn template_pieces(text: &str, literal: Span) -> Result<Vec<TemplatePiece>> {
    let mut pieces: Vec<TemplatePiece> = Vec::new();
    let mut buf = String::new();
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut i = 0;
    while i < chars.len() {
        let (pos, c) = chars[i];
        let next_char = chars.get(i + 1).map(|x| x.1);
        match c {
            '$' if next_char == Some('{') => {
                // Find the matching `}`, skipping nested braces and any
                // braces inside strings/comments in the expression.
                let start = pos + 2;
                let mut depth = 1usize;
                let mut close: Option<usize> = None;
                let mut j = i + 2;
                while j < chars.len() {
                    match chars[j].1 {
                        '"' | '\'' => {
                            let q = chars[j].1;
                            j += 1;
                            while j < chars.len() {
                                match chars[j].1 {
                                    '\\' => j += 1,
                                    c2 if c2 == q => break,
                                    _ => {}
                                }
                                j += 1;
                            }
                        }
                        '`' => {
                            j += 1;
                            while j < chars.len() && chars[j].1 != '`' {
                                j += 1;
                            }
                        }
                        '/' if chars.get(j + 1).map(|x| x.1) == Some('/') => {
                            while j < chars.len() && chars[j].1 != '\n' {
                                j += 1;
                            }
                            continue;
                        }
                        '/' if chars.get(j + 1).map(|x| x.1) == Some('*') => {
                            j += 2;
                            while j + 1 < chars.len()
                                && !(chars[j].1 == '*' && chars[j + 1].1 == '/')
                            {
                                j += 1;
                            }
                            j += 1;
                        }
                        '{' => depth += 1,
                        '}' => {
                            depth -= 1;
                            if depth == 0 {
                                close = Some(j);
                                break;
                            }
                        }
                        _ => {}
                    }
                    j += 1;
                }
                let Some(close) = close else {
                    return Err(Error::parse(
                        "unclosed `${` in template string",
                        span_in_template(text, literal, pos, pos + 2),
                    ));
                };
                let inner = &text[start..chars[close].0];
                if inner.trim().is_empty() {
                    return Err(Error::parse(
                        "empty interpolation in template string",
                        span_in_template(text, literal, pos, chars[close].0 + 1),
                    ));
                }
                if !buf.is_empty() {
                    pieces.push(TemplatePiece::Text(std::mem::take(&mut buf)));
                }
                let expr = parse_template_expr(inner, text, literal, start)?;
                // Backtick interpolations carry no `:spec`.
                pieces.push(TemplatePiece::Expr(expr, None));
                i = close + 1;
            }
            _ => {
                buf.push(c);
                i += 1;
            }
        }
    }
    if !buf.is_empty() || pieces.is_empty() {
        pieces.push(TemplatePiece::Text(buf));
    }
    Ok(pieces)
}

/// The text of a template string that contains no interpolation (used for
/// pattern literals and object keys, where the value must be static).
fn static_template_text(text: &str, literal: Span) -> Result<String> {
    let pieces = template_pieces(text, literal)?;
    let mut out = String::new();
    for piece in pieces {
        match piece {
            TemplatePiece::Text(t) => out.push_str(&t),
            TemplatePiece::Expr(e, _) => {
                return Err(Error::parse(
                    "interpolation is not allowed here (a static string is needed)",
                    e.span,
                ));
            }
        }
    }
    Ok(out)
}

/// Parse one `${expr}` interpolation body, shifting spans back into the
/// enclosing template string so errors point at the real source.
fn parse_template_expr(inner: &str, text: &str, literal: Span, start: usize) -> Result<Expr> {
    let (line, col) = position_in_template(text, literal, start);
    let byte_base = literal.start + 1 + start;
    let shift = |s: Span| {
        let shifted = if s.line == 1 {
            Span::new(
                s.start + byte_base,
                s.end + byte_base,
                line,
                col + s.col - 1,
            )
        } else {
            Span::new(
                s.start + byte_base,
                s.end + byte_base,
                line + s.line - 1,
                s.col,
            )
        };
        shifted.in_file(literal.file)
    };
    let tokens = Lexer::new(inner).tokenize().map_err(|e| {
        let span = e.span.map(shift).unwrap_or(literal);
        Error::parse(e.message, span)
    })?;
    let tokens: Vec<Token> = tokens
        .into_iter()
        .map(|t| Token {
            kind: t.kind,
            span: shift(t.span),
        })
        .collect();
    let mut sub = Parser::new(tokens);
    let expr = sub.parse_expr()?;
    if !sub.at_end() {
        let tok = sub.peek().clone();
        return Err(Error::parse(
            format!(
                "expected `}}` after template expression, found `{}`",
                tok.kind
            ),
            tok.span,
        ));
    }
    Ok(expr)
}

/// Line/column of byte offset `byte` inside template `text`, whose opening
/// backtick sits at `literal` (columns count characters, like the lexer).
fn position_in_template(text: &str, literal: Span, byte: usize) -> (u32, u32) {
    let (mut line, mut col) = (literal.line, literal.col + 1);
    for c in text[..byte].chars() {
        if c == '\n' {
            line += 1;
            col = 1;
        } else {
            col += 1;
        }
    }
    (line, col)
}

fn span_in_template(text: &str, literal: Span, from: usize, to: usize) -> Span {
    let (line, col) = position_in_template(text, literal, from);
    Span::new(literal.start + 1 + from, literal.start + 1 + to, line, col).in_file(literal.file)
}

/// Split a format string into text and expressions.
///
/// - `{}` takes the next argument
/// - `{name}` / `{user.address.city}` embed a variable or a field path
/// - `{{` and `}}` are literal braces
/// Parse the `:spec` of a format placeholder: `[fill][align][sign]
/// [width][.precision]` (Rust-style, minus type specifiers). `{:05}`
/// is the zero-pad flag; any other fill character must be followed by
/// an alignment (`{:0>5}`, `{:*^8}`).
fn parse_format_spec(spec: &str, span: Span) -> Result<FormatSpec> {
    let bad = |msg: &str| {
        Error::parse(format!("bad format spec `:{spec}`: {msg}"), span)
    };
    let cs: Vec<char> = spec.chars().collect();
    let is_align = |c: Option<&char>| matches!(c, Some('<' | '>' | '^'));
    let is_directive = |c: char| matches!(c, '<' | '>' | '^' | '+' | '-' | '.');
    let mut i = 0;
    let mut fill = ' ';
    // `{:05}`: a leading `0` followed by a digit is the zero-pad flag.
    if cs.first() == Some(&'0') && cs.get(1).is_some_and(|c| c.is_ascii_digit()) {
        fill = '0';
        i = 1;
    } else if !cs.is_empty() && !is_directive(cs[0]) && is_align(cs.get(1)) {
        // A fill character (anything that is not a directive), which
        // must be followed by an alignment.
        fill = cs[0];
        i = 1;
    }
    let mut align = None;
    if matches!(cs.get(i), Some('<' | '>' | '^')) {
        align = cs.get(i).copied();
        i += 1;
    }
    let mut sign = None;
    if matches!(cs.get(i), Some('+') | Some('-')) {
        sign = cs.get(i).copied();
        i += 1;
    }
    let mut width = None;
    if cs.get(i).is_some_and(|c| c.is_ascii_digit()) {
        let start = i;
        while cs.get(i).is_some_and(|c| c.is_ascii_digit()) {
            i += 1;
        }
        let text: String = cs[start..i].iter().collect();
        width = Some(text.parse().map_err(|_| bad("width is too large"))?);
    }
    let mut precision = None;
    if cs.get(i) == Some(&'.') {
        i += 1;
        if !cs.get(i).is_some_and(|c| c.is_ascii_digit()) {
            return Err(bad("precision needs digits after `.`"));
        }
        let start = i;
        while cs.get(i).is_some_and(|c| c.is_ascii_digit()) {
            i += 1;
        }
        let text: String = cs[start..i].iter().collect();
        precision = Some(text.parse().map_err(|_| bad("precision is too large"))?);
    }
    if i != cs.len() {
        return Err(bad("unexpected character after the spec"));
    }
    // Padding is built before the output limits apply, so bound it here.
    const MAX: usize = 100_000;
    if width.is_some_and(|w| w > MAX) || precision.is_some_and(|p| p > MAX) {
        return Err(bad("width/precision is too large (max 100000)"));
    }
    Ok(FormatSpec {
        fill,
        align,
        sign,
        width,
        precision,
    })
}

fn format_pieces(text: &str, literal: Span, args: Vec<Expr>) -> Result<Vec<TemplatePiece>> {
    let mut args: Vec<Option<Expr>> = args.into_iter().map(Some).collect();
    let total = args.len();
    let mut next = 0usize;
    let mut pieces: Vec<TemplatePiece> = Vec::new();
    let mut buf = String::new();
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    // spans inside the literal (exact for backtick strings, approximate when escapes were used)
    let span_at = |from: usize, to: usize| {
        Span::new(
            literal.start + 1 + from,
            literal.start + 1 + to,
            literal.line,
            literal.col + 1 + from as u32,
        )
        .in_file(literal.file)
    };

    let mut i = 0;
    while i < chars.len() {
        let (pos, c) = chars[i];
        let next_char = chars.get(i + 1).map(|x| x.1);
        match c {
            '{' if next_char == Some('{') => {
                buf.push('{');
                i += 2;
            }
            '}' if next_char == Some('}') => {
                buf.push('}');
                i += 2;
            }
            '}' => {
                return Err(Error::parse(
                    "unmatched `}` in format string (write `}}` for a literal brace)",
                    span_at(pos, pos + 1),
                ));
            }
            '{' => {
                let Some(rel) = chars[i + 1..].iter().position(|x| x.1 == '}') else {
                    return Err(Error::parse(
                        "unclosed `{` in format string (write `{{` for a literal brace)",
                        span_at(pos, pos + 1),
                    ));
                };
                let close = i + 1 + rel;
                let inner_end = chars[close].0;
                let inner = text[pos + 1..inner_end].trim();
                let here = span_at(pos, inner_end + 1);
                if !buf.is_empty() {
                    pieces.push(TemplatePiece::Text(std::mem::take(&mut buf)));
                }
                // An optional `:spec` after the name (or right after
                // `{` for an argument): `{:>5}`, `{name:.2}`.
                let (name, spec) = match inner.split_once(':') {
                    Some((n, s)) => (n.trim(), Some(parse_format_spec(s, here)?)),
                    None => (inner, None),
                };
                let expr = if name.is_empty() {
                    let index = next;
                    next += 1;
                    match args.get_mut(index).and_then(|slot| slot.take()) {
                        Some(e) => e,
                        None => {
                            return Err(Error::parse(
                                format!(
                                    "the format string has more `{{}}` placeholders than arguments ({total} given)"
                                ),
                                here,
                            ));
                        }
                    }
                } else {
                    path_expr(name, here)?
                };
                pieces.push(TemplatePiece::Expr(expr, spec));
                i = close + 1;
            }
            _ => {
                buf.push(c);
                i += 1;
            }
        }
    }
    if !buf.is_empty() || pieces.is_empty() {
        pieces.push(TemplatePiece::Text(buf));
    }

    let unused = args.iter().filter(|a| a.is_some()).count();
    if unused > 0 {
        return Err(Error::parse(
            format!("{unused} argument(s) are never used by the format string"),
            literal,
        ));
    }
    Ok(pieces)
}

/// `name` or `a.b.c` inside `{...}` of a format string.
fn path_expr(inner: &str, span: Span) -> Result<Expr> {
    let is_ident = |s: &str| {
        let mut chars = s.chars();
        matches!(chars.next(), Some(c) if c.is_ascii_alphabetic() || c == '_')
            && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
    };
    // `{a.b.c...}` builds a nested tree outside the parser's depth counter.
    if inner.split('.').count() > 32 {
        return Err(Error::parse("placeholder path is too long", span));
    }
    let mut parts = inner.split('.').map(str::trim);
    let first = parts.next().unwrap_or("");
    if !is_ident(first) {
        return Err(Error::parse(
            format!(
                "unsupported placeholder `{{{inner}}}`: use a variable name, a field path like `{{user.name}}`, or `{{}}` with an argument for other expressions"
            ),
            span,
        ));
    }
    let mut expr = Expr {
        kind: ExprKind::Ident(first.to_string()),
        span,
    };
    for part in parts {
        if !is_ident(part) {
            return Err(Error::parse(
                format!(
                    "unsupported placeholder `{{{inner}}}`: use a variable name, a field path like `{{user.name}}`, or `{{}}` with an argument for other expressions"
                ),
                span,
            ));
        }
        expr = Expr {
            kind: ExprKind::Field {
                target: Box::new(expr),
                name: Ident {
                    name: part.to_string(),
                    span,
                },
            },
            span,
        };
    }
    Ok(expr)
}

/// Remap a span from `@js` signature coordinates (relative to the
/// signature text, which starts at `base.start + 3`, right after
/// `@js`) into main-source coordinates.
fn remap_span(span: Span, base: Span) -> Span {
    Span {
        start: base.start + 3 + span.start,
        end: base.start + 3 + span.end,
        line: base.line + span.line.saturating_sub(1),
        col: if span.line <= 1 {
            base.col + 3 + span.col.saturating_sub(1)
        } else {
            span.col
        },
        file: base.file,
    }
}

fn remap_type_spans(te: &mut TypeExpr, base: Span) {
    te.span = remap_span(te.span, base);
    match &mut te.kind {
        TypeExprKind::Named(_) => {}
        TypeExprKind::Vec(t) | TypeExprKind::Option(t) | TypeExprKind::Task(t) => {
            remap_type_spans(t, base)
        }
        TypeExprKind::Result(a, b) => {
            remap_type_spans(a, base);
            remap_type_spans(b, base);
        }
        TypeExprKind::Tuple(elems) => {
            for t in elems {
                remap_type_spans(t, base);
            }
        }
        TypeExprKind::Function { params, ret } => {
            for p in params {
                remap_type_spans(p, base);
            }
            remap_type_spans(ret, base);
        }
    }
}

/// `SHOW`, `BG_EFFECT1`, `_X`: ASCII uppercase letters, digits and
/// underscores only, with at least one uppercase letter.
fn is_screaming_snake(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
        && name.chars().any(|c| c.is_ascii_uppercase())
}
