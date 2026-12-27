//! Token-based formatting (used by the language server's
//! `textDocument/formatting`).
//!
//! The AST does not retain comments, so printing it back would lose them.
//! Instead this works on the lexer token stream (plus comments recovered
//! from the gaps between tokens):
//!
//! - bracket groups (`{}`, `[]`, `()`) render on one line with canonical
//!   spacing when they were written on one line, contain no comments, and
//!   fit within [`WIDTH`] columns;
//! - otherwise a group breaks: one element/statement per line, indented
//!   one level (4 spaces by default; [`format_source_with_indent`] lets
//!   the caller choose the width, e.g. the editor's `tab_size`), closing
//!   bracket on its own line;
//! - blank lines between elements are preserved (collapsed to one max),
//!   trailing whitespace is trimmed, and the file ends with a newline.
//!
//! A standalone `//#[skip_format]` comment exempts the following
//! declaration or statement from formatting: it is copied from the
//! source verbatim (relative indentation preserved), while the rest
//! of the file formats normally. Useful for hand-aligned tables of
//! key bindings and the like.
//!
//! Comments and the contents of backtick template strings (including
//! `${...}` bodies) are preserved verbatim: a template's leading
//! whitespace is string content, not indentation. `@js` bodies are the
//! exception: the whole block is reindented one level in (see
//! [`reindent_js_block`]), preserving the body's relative indentation.

use std::borrow::Cow;

use crate::error::{Error, Result};
use crate::lexer::Lexer;
use crate::token::TokenKind;

const WIDTH: usize = 120;

/// Reindents the body of a multiline `@js ... { ... }@` token: every
/// interior line is shifted to one level past `indent` (the closing `}@`
/// line back to `indent`), preserving the body's relative indentation by
/// stripping the whitespace prefix common to all interior lines first.
/// Idempotent. Single-line blocks are returned unchanged.
fn reindent_js_block(text: &str, indent: usize, indent_width: usize) -> String {
    if !text.contains('\n') {
        return text.to_owned();
    }
    let lines: Vec<&str> = text
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .collect();
    let last = lines.len() - 1;
    let closing_only = lines[last].trim() == "}@";

    // Whitespace prefix common to every non-blank interior line (plus the
    // closing line when it carries body content before `}@`).
    let body_lines: &[&str] = if closing_only {
        &lines[1..last]
    } else {
        &lines[1..]
    };
    let mut common: &str = "";
    let mut seen = false;
    for line in body_lines {
        if line.trim().is_empty() {
            continue;
        }
        let ws_len = line.len() - line.trim_start_matches([' ', '\t']).len();
        let ws = &line[..ws_len];
        common = if !seen {
            seen = true;
            ws
        } else {
            let n = common
                .bytes()
                .zip(ws.bytes())
                .take_while(|(a, b)| a == b)
                .count();
            &common[..n]
        };
        if common.is_empty() {
            break;
        }
    }

    let body_pad = " ".repeat(indent_width * (indent + 1));
    let mut out = String::with_capacity(text.len() + body_pad.len() * lines.len());
    out.push_str(lines[0]);
    for line in &lines[1..last] {
        out.push('\n');
        if !line.trim().is_empty() {
            out.push_str(&body_pad);
            out.push_str(line.strip_prefix(common).unwrap_or(line).trim_end());
        }
    }
    out.push('\n');
    if closing_only {
        out.push_str(&" ".repeat(indent_width * indent));
        out.push_str("}@");
    } else {
        out.push_str(&body_pad);
        out.push_str(
            lines[last]
                .strip_prefix(common)
                .unwrap_or(lines[last])
                .trim_end(),
        );
    }
    out
}

/// Re-indent a verbatim (`#[skip_format]`) slice: the first line is
/// already positioned by the caller, later lines are shifted by the
/// difference between the original and new starting columns so their
/// relative indentation (alignment) is preserved exactly.
fn shift_verbatim(text: &str, orig_col: usize, new_col: usize) -> String {
    if orig_col == new_col {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    for (idx, line) in text.split('\n').enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        if idx == 0 {
            out.push_str(line);
        } else if line.trim().is_empty() {
            // Blank line: emit nothing (no trailing whitespace).
        } else if new_col > orig_col {
            out.push_str(&" ".repeat(new_col - orig_col));
            out.push_str(line);
        } else {
            let mut skip = orig_col - new_col;
            let mut s = line;
            while skip > 0 && s.starts_with(' ') {
                s = &s[1..];
                skip -= 1;
            }
            out.push_str(s);
        }
    }
    out
}

// ---- token stream (code tokens + comments) --------------------------------

#[derive(Clone, Debug)]
enum LeafKind {
    Tok(TokenKind),
    LineComment,
    BlockComment,
}

#[derive(Clone, Debug)]
struct Leaf {
    start: usize,
    end: usize,
    line: u32,
    end_line: u32,
    kind: LeafKind,
    /// For a `?` token: true when it is the postfix propagation operator
    /// (`cwd()?;`) rather than the ternary question mark (`a ? b : c`).
    /// Decided from the next token, like the parser does.
    postfix_question: bool,
}

impl Leaf {
    fn text<'a>(&self, source: &'a str) -> &'a str {
        &source[self.start..self.end]
    }
    fn is_opener(&self) -> bool {
        matches!(
            self.kind,
            LeafKind::Tok(TokenKind::LBrace | TokenKind::LBracket | TokenKind::LParen)
        )
    }
    fn is_closer(&self) -> bool {
        matches!(
            self.kind,
            LeafKind::Tok(TokenKind::RBrace | TokenKind::RBracket | TokenKind::RParen)
        )
    }
}

/// Extract comments (in source order) from the gaps between code tokens.
fn collect_comments(source: &str, tokens: &[crate::token::Token]) -> Vec<Leaf> {
    let mut comments = Vec::new();
    let mut prev_end = 0usize;
    let mut bounds: Vec<usize> = tokens.iter().map(|t| t.span.start).collect();
    bounds.push(source.len());
    for &bound in &bounds {
        let gap = &source.as_bytes()[prev_end..bound];
        let mut i = 0;
        while i + 1 < gap.len() {
            if &gap[i..i + 2] == b"//" {
                let start = prev_end + i;
                let mut end = i;
                while end < gap.len() && gap[end] != b'\n' {
                    end += 1;
                }
                let text_end = prev_end + end;
                comments.push(Leaf {
                    start,
                    end: text_end,
                    line: line_of(source, start),
                    end_line: line_of(source, text_end),
                    kind: LeafKind::LineComment,
                    postfix_question: false,
                });
                i = end;
            } else if &gap[i..i + 2] == b"/*" {
                let start = prev_end + i;
                let mut end = i + 2;
                while end + 1 < gap.len() && &gap[end..end + 2] != b"*/" {
                    end += 1;
                }
                let text_end = (prev_end + end + 2).min(source.len());
                comments.push(Leaf {
                    start,
                    end: text_end,
                    line: line_of(source, start),
                    end_line: line_of(source, text_end),
                    kind: LeafKind::BlockComment,
                    postfix_question: false,
                });
                i = (end + 2).min(gap.len());
            } else {
                i += 1;
            }
        }
        prev_end = bound;
        // advance past this token for the next gap
        if let Some(tok) = tokens.iter().find(|t| t.span.start == bound) {
            prev_end = tok.span.end;
        }
    }
    comments
}

fn line_of(source: &str, byte: usize) -> u32 {
    source[..byte].matches('\n').count() as u32 + 1
}

// ---- bracket tree ----------------------------------------------------------

#[derive(Debug)]
enum Node {
    Leaf(usize),
    Group {
        open: usize,
        close: usize,
        children: Vec<Node>,
    },
}

fn build_tree(items: &[Leaf]) -> Result<Vec<Node>> {
    fn parse_seq(items: &[Leaf], pos: &mut usize, stop_at_closer: bool) -> Result<Vec<Node>> {
        let mut nodes = Vec::new();
        while *pos < items.len() {
            let item = &items[*pos];
            if item.is_closer() {
                if stop_at_closer {
                    return Ok(nodes);
                }
                return Err(Error::parse("unbalanced closing bracket", span_of(item)));
            }
            if item.is_opener() {
                let open = *pos;
                *pos += 1;
                let children = parse_seq(items, pos, true)?;
                if *pos >= items.len() {
                    return Err(Error::parse("unclosed bracket", span_of(&items[open])));
                }
                let close = *pos;
                *pos += 1;
                nodes.push(Node::Group {
                    open,
                    close,
                    children,
                });
            } else {
                nodes.push(Node::Leaf(*pos));
                *pos += 1;
            }
        }
        if stop_at_closer {
            return Err(Error::parse(
                "unclosed bracket",
                crate::span::Span::default(),
            ));
        }
        Ok(nodes)
    }
    let mut pos = 0;
    parse_seq(items, &mut pos, false)
}

fn span_of(leaf: &Leaf) -> crate::span::Span {
    crate::span::Span::new(leaf.start, leaf.end, leaf.line, 1)
}

// ---- spacing ---------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
enum Prev {
    Tok(TokenKind),
    Comment,
    Close(TokenKind),
}

#[derive(Clone, Default)]
struct SpaceState {
    prev: Option<Prev>,
    prev2: Option<Prev>,
    questions: usize,
    generics: usize,
    emitted: bool,
    /// Whether the most recent `?` was the postfix operator. After a
    /// ternary `?` a `+`/`-` is unary (`a ? -1 : b`), after a postfix
    /// one it is binary (`cwd()? + 1`).
    last_question_postfix: bool,
}

fn is_generic_lt(prev: &Option<Prev>) -> bool {
    match prev {
        Some(Prev::Tok(TokenKind::Ident(name))) => {
            name.starts_with(|c: char| c.is_ascii_uppercase())
                || matches!(
                    name.as_str(),
                    "vec"
                        | "option"
                        | "result"
                        | "tuple"
                        | "task"
                        | "decode"
                        | "deserialize"
                        | "int"
                        | "float"
                        | "bool"
                        | "str"
                        | "void"
                )
        }
        Some(Prev::Tok(TokenKind::Json)) => true,
        _ => false,
    }
}

fn is_value_end(p: &Prev) -> bool {
    matches!(
        p,
        Prev::Tok(
            TokenKind::Ident(_)
                | TokenKind::Int(_)
                | TokenKind::Float(_)
                | TokenKind::Str(_)
                | TokenKind::Template(_)
                | TokenKind::True
                | TokenKind::False
                | TokenKind::RParen
                | TokenKind::RBracket
                | TokenKind::RBrace
        ) | Prev::Close(_)
    )
}

fn is_unary_prev(p: &Option<Prev>) -> bool {
    match p {
        None => true,
        Some(Prev::Tok(k)) => {
            matches!(
                k,
                TokenKind::LParen
                    | TokenKind::LBracket
                    | TokenKind::LBrace
                    | TokenKind::Comma
                    | TokenKind::Semi
                    | TokenKind::Colon
                    | TokenKind::Question
                    | TokenKind::FatArrow
                    | TokenKind::Bang
                    | TokenKind::Minus
                    | TokenKind::Plus
                    | TokenKind::Star
                    | TokenKind::Slash
                    | TokenKind::Percent
                    | TokenKind::Eq
                    | TokenKind::EqEq
                    | TokenKind::BangEq
                    | TokenKind::Lt
                    | TokenKind::Gt
                    | TokenKind::LtEq
                    | TokenKind::GtEq
                    | TokenKind::AndAnd
                    | TokenKind::OrOr
                    | TokenKind::PlusEq
                    | TokenKind::MinusEq
                    | TokenKind::StarEq
                    | TokenKind::SlashEq
                    | TokenKind::Pipe
                    | TokenKind::DotDot
                    | TokenKind::DotDotEq
                    | TokenKind::Let
                    | TokenKind::Const
                    | TokenKind::Return
                    | TokenKind::If
                    | TokenKind::Else
                    | TokenKind::For
                    | TokenKind::In
                    | TokenKind::While
                    | TokenKind::Match
            )
        }
        Some(Prev::Comment) => false,
        Some(Prev::Close(_)) => false,
    }
}

fn needs_space(st: &SpaceState, curr: &LeafKind) -> bool {
    let Some(prev) = &st.prev else { return false };
    // No space before these.
    match curr {
        LeafKind::Tok(
            TokenKind::Comma
            | TokenKind::Semi
            | TokenKind::Dot
            | TokenKind::ColonColon
            | TokenKind::DotDot
            | TokenKind::DotDotEq
            | TokenKind::RParen
            | TokenKind::RBracket
            | TokenKind::RBrace,
        ) => return false,
        LeafKind::Tok(TokenKind::Colon) => return st.questions > 0,
        LeafKind::Tok(TokenKind::Gt) if st.generics > 0 => return false,
        LeafKind::Tok(TokenKind::LParen) => {
            // calls/indexes hug their target; keywords keep a space
            return !matches!(prev, Prev::Tok(TokenKind::Ident(_)) | Prev::Close(_))
                && !matches!(prev, Prev::Tok(TokenKind::RParen | TokenKind::RBracket))
                && !(matches!(prev, Prev::Tok(TokenKind::Gt)) && st.generics == 0);
        }
        LeafKind::Tok(TokenKind::LBracket) => return !is_value_end(prev),
        LeafKind::Tok(TokenKind::Lt) => return !is_generic_lt(&st.prev),
        _ => {}
    }
    match prev {
        Prev::Tok(
            TokenKind::LParen
            | TokenKind::LBracket
            | TokenKind::Dot
            | TokenKind::ColonColon
            | TokenKind::DotDot
            | TokenKind::DotDotEq
            | TokenKind::Bang,
        ) => false,
        Prev::Tok(TokenKind::LBrace) => false, // brace padding is added by the group renderer
        Prev::Tok(TokenKind::Minus | TokenKind::Plus) => {
            if matches!(st.prev2, Some(Prev::Tok(TokenKind::Question))) {
                st.last_question_postfix
            } else {
                !is_unary_prev(&st.prev2)
            }
        }
        Prev::Tok(TokenKind::Lt) => st.generics == 0,
        _ => true,
    }
}

fn bump_state(st: &mut SpaceState, leaf: &Leaf) {
    if let LeafKind::Tok(k) = &leaf.kind {
        if matches!(k, TokenKind::Lt) {
            // genericity was decided from the previous leaf before this one
            if is_generic_lt(&st.prev) {
                st.generics += 1;
            }
        } else if matches!(k, TokenKind::Gt) && st.generics > 0 {
            st.generics -= 1;
        } else if matches!(k, TokenKind::Question) {
            st.last_question_postfix = leaf.postfix_question;
            // Postfix `?` has no matching `:`; counting it would turn a
            // later type annotation's colon into a ternary colon.
            if !leaf.postfix_question {
                st.questions += 1;
            }
        } else if matches!(k, TokenKind::Colon) && st.questions > 0 {
            st.questions -= 1;
        }
    }
    st.prev2 = st.prev.clone();
    st.prev = Some(match &leaf.kind {
        LeafKind::Tok(k) => Prev::Tok(k.clone()),
        LeafKind::LineComment | LeafKind::BlockComment => Prev::Comment,
    });
    st.emitted = true;
}

// ---- rendering -------------------------------------------------------------

struct Renderer<'a> {
    source: &'a str,
    items: &'a [Leaf],
    indent_width: usize,
}

impl<'a> Renderer<'a> {
    fn contains_comment(&self, node: &Node) -> bool {
        match node {
            Node::Leaf(i) => matches!(
                self.items[*i].kind,
                LeafKind::LineComment | LeafKind::BlockComment
            ),
            Node::Group { children, .. } => children.iter().any(|c| self.contains_comment(c)),
        }
    }

    fn originally_multiline(&self, open: usize, close: usize) -> bool {
        self.items[open].line != self.items[close].line
    }

    /// Flat (single-line) rendering; used both for output and width checks.
    fn flat(&self, node: &Node, st: &mut SpaceState) -> String {
        match node {
            Node::Leaf(i) => {
                let leaf = &self.items[*i];
                let mut out = String::new();
                // A postfix `?` hugs its operand: `cwd()?`.
                if st.emitted && !leaf.postfix_question && needs_space(st, &leaf.kind) {
                    out.push(' ');
                }
                out.push_str(leaf.text(self.source));
                bump_state(st, leaf);
                out
            }
            Node::Group {
                open,
                close,
                children,
            } => {
                let open_leaf = &self.items[*open];
                let mut out = String::new();
                if st.emitted && needs_space(st, &open_leaf.kind) {
                    out.push(' ');
                }
                out.push_str(open_leaf.text(self.source));
                bump_state(st, open_leaf);
                let brace = matches!(open_leaf.kind, LeafKind::Tok(TokenKind::LBrace));
                if brace && !children.is_empty() {
                    out.push(' ');
                }
                for child in children {
                    out.push_str(&self.flat(child, st));
                }
                if brace && !children.is_empty() {
                    out.push(' ');
                }
                let close_leaf = &self.items[*close];
                out.push_str(close_leaf.text(self.source));
                st.prev2 = st.prev.clone();
                st.prev = Some(match &close_leaf.kind {
                    LeafKind::Tok(k) => Prev::Close(k.clone()),
                    _ => Prev::Comment,
                });
                st.emitted = true;
                out
            }
        }
    }

    fn first_kind(&self, node: &Node) -> &LeafKind {
        match node {
            Node::Leaf(i) => &self.items[*i].kind,
            Node::Group { open, .. } => &self.items[*open].kind,
        }
    }

    /// Multiline sequence rendering: each element on its own line.
    /// `out`/`col` are updated in place; the caller has already emitted
    /// any opening bracket + newline+indent for the first element.
    fn node_start_line(&self, node: &Node) -> u32 {
        match node {
            Node::Leaf(i) => self.items[*i].line,
            Node::Group { open, .. } => self.items[*open].line,
        }
    }

    fn node_end_line(&self, node: &Node) -> u32 {
        match node {
            Node::Leaf(i) => self.items[*i].end_line,
            Node::Group { close, .. } => self.items[*close].end_line,
        }
    }

    fn node_start_byte(&self, node: &Node) -> usize {
        match node {
            Node::Leaf(i) => self.items[*i].start,
            Node::Group { open, .. } => self.items[*open].start,
        }
    }

    fn node_end_byte(&self, node: &Node) -> usize {
        match node {
            Node::Leaf(i) => self.items[*i].end,
            Node::Group { close, .. } => self.items[*close].end,
        }
    }

    /// Is this node a standalone `//#[skip_format]` directive comment?
    fn is_skip_format_marker(&self, node: &Node) -> bool {
        let Node::Leaf(i) = node else { return false };
        let leaf = &self.items[*i];
        matches!(leaf.kind, LeafKind::LineComment)
            && leaf.text(self.source).trim_start_matches('/').trim() == "#[skip_format]"
    }

    /// Exclusive end index of the item starting at `start` in a
    /// sequence: through its first closing-brace group (plus a
    /// following `;`) or its first `;`, whichever comes first.
    fn skip_item_end(&self, nodes: &[Node], start: usize) -> usize {
        for j in start..nodes.len() {
            match &nodes[j] {
                Node::Group { close, .. }
                    if matches!(
                        self.items[*close].kind,
                        LeafKind::Tok(TokenKind::RBrace)
                    ) =>
                {
                    let mut e = j + 1;
                    if e < nodes.len() {
                        if let Node::Leaf(i) = &nodes[e] {
                            if matches!(
                                self.items[*i].kind,
                                LeafKind::Tok(TokenKind::Semi)
                            ) {
                                e += 1;
                            }
                        }
                    }
                    return e;
                }
                Node::Leaf(i)
                    if matches!(self.items[*i].kind, LeafKind::Tok(TokenKind::Semi)) =>
                {
                    return j + 1;
                }
                _ => {}
            }
        }
        nodes.len()
    }

    fn newline_indent(&self, out: &mut String, col: &mut usize, indent: usize, blank: bool) {
        if blank {
            out.push('\n');
        }
        out.push('\n');
        out.push_str(&" ".repeat(self.indent_width * indent));
        *col = indent * self.indent_width;
    }

    /// Renders a sequence of sibling nodes. The cursor must already be at
    /// the indentation position for the first node (start of file, or just
    /// after an opening bracket + newline + indent from the caller).
    /// Newlines are inserted at element boundaries only: after `,`/`;`,
    /// after a statement-ending group, and after line comments; blank
    /// lines from the source are preserved (collapsed to one).
    fn render_seq(
        &self,
        nodes: &[Node],
        indent: usize,
        out: &mut String,
        col: &mut usize,
        st: &mut SpaceState,
    ) {
        let mut prev_end_line: Option<u32> = None;
        let mut need_newline = false;
        let mut prev_separator = false;

        // `//#[skip_format]` markers: map the first node after a marker
        // (skipping further markers) to (end index, source byte range)
        // of the declaration/statement to emit verbatim.
        let mut skip_at: Vec<Option<(usize, usize, usize)>> = vec![None; nodes.len()];
        for i in 0..nodes.len() {
            if !self.is_skip_format_marker(&nodes[i]) {
                continue;
            }
            let mut target = i + 1;
            while target < nodes.len() && self.is_skip_format_marker(&nodes[target]) {
                target += 1;
            }
            if target < nodes.len() && skip_at[target].is_none() {
                let end = self.skip_item_end(nodes, target);
                if end > target {
                    skip_at[target] = Some((
                        end,
                        self.node_start_byte(&nodes[target]),
                        self.node_end_byte(&nodes[end - 1]),
                    ));
                }
            }
        }
        let mut skip_until = 0usize;

        for (idx, node) in nodes.iter().enumerate() {
            if idx > 0 && idx < skip_until {
                // Inside a verbatim region: already emitted as source text.
                prev_end_line = Some(self.node_end_line(node));
                continue;
            }
            let first = self.first_kind(node).clone();
            let start_line = self.node_start_line(node);
            let blank = prev_end_line.is_some_and(|l| start_line > l + 1);

            // Continuations cancel a pending newline: `} else {`, `;`,
            // `.len()`, call/index groups after a value, block after a
            // condition/`=`/`:`. Separators as the *current* node also
            // cancel (they cling to the previous element).
            if need_newline && !prev_separator {
                match &first {
                    LeafKind::Tok(
                        TokenKind::Comma
                        | TokenKind::Semi
                        | TokenKind::Dot
                        | TokenKind::ColonColon
                        | TokenKind::DotDot
                        | TokenKind::DotDotEq
                        | TokenKind::Else
                        | TokenKind::LParen
                        | TokenKind::LBracket
                        | TokenKind::LBrace
                        | TokenKind::EqEq
                        | TokenKind::BangEq
                        | TokenKind::Lt
                        | TokenKind::Gt
                        | TokenKind::LtEq
                        | TokenKind::GtEq
                        | TokenKind::Plus
                        | TokenKind::Minus
                        | TokenKind::Star
                        | TokenKind::Slash
                        | TokenKind::Percent
                        | TokenKind::AndAnd
                        | TokenKind::OrOr
                        | TokenKind::Question
                        | TokenKind::FatArrow
                        | TokenKind::Pipe,
                    ) => need_newline = false,
                    _ => {}
                }
            }

            let is_line_comment = matches!(first, LeafKind::LineComment);
            let mut own_line = idx == 0;
            if idx > 0 {
                if is_line_comment && prev_end_line.is_some_and(|l| l == start_line) {
                    // trailing comment stays on the element's line
                    out.push_str("  ");
                    *col += 2;
                } else if need_newline
                    || (matches!(first, LeafKind::LineComment | LeafKind::BlockComment)
                        && prev_end_line.is_some_and(|l| start_line > l))
                {
                    self.newline_indent(out, col, indent, blank);
                    own_line = true;
                    // At a fresh line start no separating space is due;
                    // prev/prev2/question/generic state carries over.
                    st.emitted = false;
                } else if matches!(node, Node::Leaf(i) if !self.items[*i].postfix_question)
                    && st.emitted
                    && needs_space(st, &first)
                {
                    out.push(' ');
                    *col += 1;
                }
                // Group nodes emit their own leading space (flat) or
                // handle it in the multiline branch of render_node.
            }

            let mut skipped_to: Option<usize> = None;
            let _was_multiline_group = if let Some((end, bs, be)) = skip_at[idx] {
                skipped_to = Some(end);
                skip_until = end;
                let text = &self.source[bs..be];
                let line_start = self.source[..bs].rfind('\n').map(|p| p + 1).unwrap_or(0);
                let orig_col = self.source[line_start..bs].chars().count();
                out.push_str(&shift_verbatim(text, orig_col, *col));
                *col = out.rsplit('\n').next().unwrap_or("").chars().count();
                st.prev2 = st.prev.clone();
                st.prev = Some(match &nodes[end - 1] {
                    Node::Group { close, .. } => match &self.items[*close].kind {
                        LeafKind::Tok(k) => Prev::Close(k.clone()),
                        _ => Prev::Comment,
                    },
                    Node::Leaf(i) => match &self.items[*i].kind {
                        LeafKind::Tok(k) => Prev::Tok(k.clone()),
                        _ => Prev::Comment,
                    },
                });
                st.emitted = true;
                true
            } else {
                self.render_node(node, indent, out, col, st)
            };

            // A comma inside a generic argument list (`result<User, str>`)
            // is not an element separator.
            prev_separator = match node {
                Node::Leaf(i) => match &self.items[*i].kind {
                    LeafKind::Tok(TokenKind::Semi) => true,
                    // A whole `@js ... }@` block is one statement.
                    LeafKind::Tok(TokenKind::JsBlock { .. }) => true,
                    LeafKind::Tok(TokenKind::Comma) => st.generics == 0,
                    _ => false,
                },
                Node::Group { .. } => false,
            };
            need_newline = is_line_comment
                || prev_separator
                || (matches!(first, LeafKind::BlockComment) && own_line)
                || matches!(node, Node::Group { close, .. } if matches!(self.items[*close].kind, LeafKind::Tok(TokenKind::RBrace)));
            if skipped_to.is_some() {
                // The verbatim region already ended its last line; the
                // next element starts fresh below it.
                prev_separator = true;
                need_newline = true;
            }
            prev_end_line = Some(self.node_end_line(node));
        }
    }

    /// Renders one node; the caller has positioned the cursor (indent and
    /// any separating space). Returns true if a group rendered multiline.
    fn render_node(
        &self,
        node: &Node,
        indent: usize,
        out: &mut String,
        col: &mut usize,
        st: &mut SpaceState,
    ) -> bool {
        match node {
            Node::Leaf(i) => {
                let leaf = &self.items[*i];
                let text = leaf.text(self.source);
                let text: Cow<'_, str> =
                    if matches!(leaf.kind, LeafKind::Tok(TokenKind::JsBlock { .. })) {
                        Cow::Owned(reindent_js_block(text, indent, self.indent_width))
                    } else if matches!(leaf.kind, LeafKind::LineComment) {
                        Cow::Borrowed(text.strip_suffix('\r').unwrap_or(text))
                    } else {
                        Cow::Borrowed(text)
                    };
                out.push_str(&text);
                *col = out.rsplit('\n').next().unwrap_or("").chars().count();
                bump_state(st, leaf);
                false
            }
            Node::Group {
                open,
                close,
                children,
            } => {
                let flat = {
                    let mut fresh = SpaceState::default();
                    self.flat(node, &mut fresh)
                };
                let fits = !self.contains_comment(node)
                    && !self.originally_multiline(*open, *close)
                    && *col + flat.chars().count() <= WIDTH;
                let open_leaf = &self.items[*open];
                if fits {
                    out.push_str(&self.flat(node, st));
                    *col = out.rsplit('\n').next().unwrap_or("").chars().count();
                    false
                } else if children.is_empty() {
                    if st.emitted && needs_space(st, &open_leaf.kind) {
                        out.push(' ');
                        *col += 1;
                    }
                    out.push_str(open_leaf.text(self.source));
                    bump_state(st, open_leaf);
                    let close_leaf = &self.items[*close];
                    out.push_str(close_leaf.text(self.source));
                    st.prev2 = st.prev.clone();
                    st.prev = Some(match &close_leaf.kind {
                        LeafKind::Tok(k) => Prev::Close(k.clone()),
                        _ => Prev::Comment,
                    });
                    st.emitted = true;
                    *col += 1;
                    false
                } else {
                    if st.emitted && needs_space(st, &open_leaf.kind) {
                        out.push(' ');
                        *col += 1;
                    }
                    out.push_str(open_leaf.text(self.source));
                    bump_state(st, open_leaf);
                    out.push('\n');
                    out.push_str(&" ".repeat(self.indent_width * (indent + 1)));
                    *col = (indent + 1) * self.indent_width;
                    self.render_seq(children, indent + 1, out, col, st);
                    out.push('\n');
                    out.push_str(&" ".repeat(self.indent_width * indent));
                    *col = indent * self.indent_width;
                    let close_leaf = &self.items[*close];
                    out.push_str(close_leaf.text(self.source));
                    *col += close_leaf.text(self.source).chars().count();
                    st.prev2 = st.prev.clone();
                    st.prev = Some(match &close_leaf.kind {
                        LeafKind::Tok(k) => Prev::Close(k.clone()),
                        _ => Prev::Comment,
                    });
                    st.emitted = true;
                    true
                }
            }
        }
    }
}

/// Default indentation width used by [`format_source`]: 4 spaces.
pub const DEFAULT_INDENT_WIDTH: usize = 4;

/// Formats with the default indentation width ([`DEFAULT_INDENT_WIDTH`]).
pub fn format_source(source: &str) -> Result<String> {
    format_source_with_indent(source, DEFAULT_INDENT_WIDTH)
}

/// Formats `source` with `indent_width` spaces per nesting level (clamped
/// to `1..=16`). The language server passes the editor's `tab_size` here.
pub fn format_source_with_indent(source: &str, indent_width: usize) -> Result<String> {
    let indent_width = indent_width.clamp(1, 16);
    let tokens: Vec<crate::token::Token> = Lexer::new(source)
        .tokenize()?
        .into_iter()
        .filter(|t| t.kind != TokenKind::Eof)
        .collect();
    let comments = collect_comments(source, &tokens);

    // Merge code tokens and comments in source order.
    let mut items: Vec<Leaf> = Vec::new();
    let mut ci = 0;
    for tok in &tokens {
        while ci < comments.len() && comments[ci].start < tok.span.start {
            items.push(comments[ci].clone());
            ci += 1;
        }
        items.push(Leaf {
            start: tok.span.start,
            end: tok.span.end,
            line: tok.span.line,
            end_line: line_of(source, tok.span.end),
            kind: LeafKind::Tok(tok.kind.clone()),
            postfix_question: false,
        });
    }
    while ci < comments.len() {
        items.push(comments[ci].clone());
        ci += 1;
    }

    // A `?` is postfix (propagation) when the next token cannot start
    // an expression: `cwd()?;`, `opt? + 1`, `for x in f()? {`. Otherwise
    // it opens a ternary then-branch: `cond ? a : b`.
    fn starts_expression(k: &TokenKind) -> bool {
        matches!(
            k,
            TokenKind::Ident(_)
                | TokenKind::Int(_)
                | TokenKind::Float(_)
                | TokenKind::Str(_)
                | TokenKind::Template(_)
                | TokenKind::True
                | TokenKind::False
                | TokenKind::LParen
                | TokenKind::LBracket
                | TokenKind::Minus
                | TokenKind::Bang
                | TokenKind::Pipe
                | TokenKind::Match
                | TokenKind::If
                | TokenKind::Try
                | TokenKind::Defer
        )
    }
    for i in 0..items.len() {
        if !matches!(items[i].kind, LeafKind::Tok(TokenKind::Question)) {
            continue;
        }
        let next = items[i + 1..].iter().find_map(|l| match &l.kind {
            LeafKind::Tok(k) => Some(k),
            _ => None,
        });
        items[i].postfix_question = match next {
            Some(k) => !starts_expression(k),
            None => true,
        };
    }

    let nodes = build_tree(&items)?;
    let renderer = Renderer {
        source,
        items: &items,
        indent_width,
    };
    let mut out = String::new();
    let mut col = 0usize;
    renderer.render_seq(&nodes, 0, &mut out, &mut col, &mut SpaceState::default());
    if out.is_empty() {
        Ok(String::new())
    } else {
        Ok(out.trim_end_matches('\n').to_string() + "\n")
    }
}

#[cfg(test)]
mod tests {
    use super::{format_source, format_source_with_indent};

    fn fmt(src: &str) -> String {
        format_source(src).expect("must format")
    }

    #[test]
    fn reindents_blocks() {
        let src = "fn f() {\nlet x = 1;\nif true {\nprint(\"{}\", x);\n}\n}\n";
        assert_eq!(
            fmt(src),
            "fn f() {\n    let x = 1;\n    if true {\n        print(\"{}\", x);\n    }\n}\n"
        );
    }

    #[test]
    fn indent_width_is_configurable() {
        let src = "fn f() {\nlet x = 1;\nif true {\nprint(\"{}\", x);\n}\n}\n";
        assert_eq!(
            format_source_with_indent(src, 2).unwrap(),
            "fn f() {\n  let x = 1;\n  if true {\n    print(\"{}\", x);\n  }\n}\n"
        );
        // `@js` bodies follow the same width.
        let src = "@js f() {\na();\n}@\n";
        assert_eq!(
            format_source_with_indent(src, 2).unwrap(),
            "@js f() {\n  a();\n}@\n"
        );
    }

    #[test]
    fn postfix_question_hugs_but_ternary_is_spaced() {
        let src = "let root = cwd() ?;\n\
                   let v = (try read_file(p)) ?;\n\
                   let n = xs.get(0) ? + 1;\n\
                   let label = age >= 18 ? \"adult\" : \"minor\";\n\
                   let x: int = f() ?;\n\
                   let y: int = 1;\n";
        assert_eq!(
            fmt(src),
            "let root = cwd()?;\n\
             let v = (try read_file(p))?;\n\
             let n = xs.get(0)? + 1;\n\
             let label = age >= 18 ? \"adult\" : \"minor\";\n\
             let x: int = f()?;\n\
             let y: int = 1;\n"
        );
    }

    #[test]
    fn nested_generic_types_format_tight() {
        // `tuple` and `task` are generic type names like `vec`: no space
        // before `<` and no space between closing `>`s.
        let src = "let a: vec<tuple <str, str, int> > = [];\n\
                   let b: vec<vec<vec<str>>> = [];\n\
                   let c: option<tuple <str, str> > = null;\n\
                   let d: task<tuple <int, str> > = spawn(|| (1, \"x\"));\n";
        assert_eq!(
            fmt(src),
            "let a: vec<tuple<str, str, int>> = [];\n\
             let b: vec<vec<vec<str>>> = [];\n\
             let c: option<tuple<str, str>> = null;\n\
             let d: task<tuple<int, str>> = spawn(|| (1, \"x\"));\n"
        );
    }

    #[test]
    fn tuples_and_destructuring_format_tight() {
        let src = "let t=(1,2);\nlet (a,b)=(1,\"x\");\nlet (c,(d,e))=t;\nprint(\"{}\",t.0.1);\n";
        assert_eq!(
            fmt(src),
            "let t = (1, 2);\nlet (a, b) = (1, \"x\");\nlet (c, (d, e)) = t;\nprint(\"{}\", t.0.1);\n"
        );
    }

    #[test]
    fn dedents_closing_brace_and_else_lines() {
        let src = "fn f() {\nif true {\na();\n} else if false {\nb();\n} else {\nc();\n}\n}\n";
        assert_eq!(
            fmt(src),
            "fn f() {\n    if true {\n        a();\n    } else if false {\n        b();\n    } else {\n        c();\n    }\n}\n"
        );
    }

    #[test]
    fn comments_and_blank_lines() {
        let src = "// top\n\n\nfn f() {\n// inside\nx();   \n\n\ny();\n}\n";
        assert_eq!(
            fmt(src),
            "// top\n\nfn f() {\n    // inside\n    x();\n\n    y();\n}\n"
        );
    }

    #[test]
    fn skip_format_preserves_declaration_verbatim() {
        // Hand-aligned key table: the whole function (including its
        // 2-space indent and odd spacing) survives untouched, while
        // code around it is formatted normally.
        let src = "let x=1;\n//#[skip_format]\nfn key_sequences(): json {\n  return {\n    \"C-S-a\": { label: \"Activate Tab 1\",  action : defer activate_tab(0) },\n    \"w\":     { label: \"Toggle GPT\",      action : defer toggle_webview() },\n  };\n}\nlet y=2;\n";
        assert_eq!(
            fmt(src),
            "let x = 1;\n//#[skip_format]\nfn key_sequences(): json {\n  return {\n    \"C-S-a\": { label: \"Activate Tab 1\",  action : defer activate_tab(0) },\n    \"w\":     { label: \"Toggle GPT\",      action : defer toggle_webview() },\n  };\n}\nlet y = 2;\n"
        );
    }

    #[test]
    fn skip_format_duplicate_markers_and_statement() {
        // Two markers in a row still target the same declaration, and
        // the directive also works for a single statement in a block.
        let src = "//#[skip_format]\n//#[skip_format]\nfn f() {\nlet   a   =   1;\n        let b = 2;\n}\n";
        assert_eq!(fmt(src), src);

        let src = "fn f() {\n//#[skip_format]\nlet   a   =   1;\nlet b=2;\n}\n";
        assert_eq!(
            fmt(src),
            "fn f() {\n    //#[skip_format]\n    let   a   =   1;\n    let b = 2;\n}\n"
        );
    }

    #[test]
    fn skip_format_dangling_marker_is_harmless() {
        assert_eq!(fmt("let x=1;\n//#[skip_format]\n"), "let x = 1;\n//#[skip_format]\n");
    }

    #[test]
    fn js_block_body_reindents() {
        // Unindented body: shifted one level in, relative indent kept,
        // closing `}@` dedented to the declaration's level.
        let src = "@js toggleLayer(value: bool) {\nconsole.log(value);\nif (value) {\n  foo();\n}\n}@\nlet x = 1;\n";
        assert_eq!(
            fmt(src),
            "@js toggleLayer(value: bool) {\n    console.log(value);\n    if (value) {\n      foo();\n    }\n}@\nlet x = 1;\n"
        );

        // Indented body: normalized to one level (common prefix stripped),
        // blank lines stay blank, and formatting is idempotent.
        let src = "@js f() {\n        a();\n\n          b();\n        }@\n";
        let once = fmt(src);
        assert_eq!(once, "@js f() {\n    a();\n\n      b();\n}@\n");
        assert_eq!(fmt(&once), once);

        // Content on the closing line stays on that line, reindented.
        let src = "@js f() {\na();\nreturn 1; }@\n";
        assert_eq!(fmt(src), "@js f() {\n    a();\n    return 1; }@\n");

        // Single-line blocks are untouched.
        let src = "@js f() { return 1; }@\nlet x = 1;\n";
        assert_eq!(fmt(src), src);
    }

    #[test]
    fn template_contents_are_preserved() {
        // Outer lines re-indent; lines inside the template (indented
        // content, tabbed continuation, closing backtick line) are
        // string content and stay byte-for-byte.
        let src = "fn f() {\nlet s = `\n  indented content\n\tmore {braces}\n`;\nprint(s);\n}\n";
        assert_eq!(
            fmt(src),
            "fn f() {\n    let s = `\n  indented content\n\tmore {braces}\n`;\n    print(s);\n}\n"
        );
    }

    #[test]
    fn brackets_in_strings_and_comments_do_not_count() {
        let src = "fn f() {\nlet s = \"}}}\";\n// }}}\nlet t = `{{{`;\nx();\n}\n";
        assert_eq!(
            fmt(src),
            "fn f() {\n    let s = \"}}}\";\n    // }}}\n    let t = `{{{`;\n    x();\n}\n"
        );
    }

    #[test]
    fn match_arms_indent() {
        let src = "fn f(c: int): int {\nreturn match c {\n0 => 1,\n_ => 2,\n};\n}\n";
        assert_eq!(
            fmt(src),
            "fn f(c: int): int {\n    return match c {\n        0 => 1,\n        _ => 2,\n    };\n}\n"
        );
    }

    #[test]
    fn breaks_long_objects_one_field_per_line() {
        let src = "let d = { label: \"New Document\", action: batchplay({ _obj: \"make\", new: { _obj: \"document\", artboard: false, preset: \"Thumbnail\" } }) };\n";
        // >120 cols total: the outer object breaks; the inner call/object
        // segments are then re-evaluated at their new indent.
        let out = fmt(src);
        assert!(out.contains("{\n"), "expected a break:\n{out}");
        assert!(out.contains("    label:"), "{out}");
        assert_eq!(fmt(&out), out, "must be idempotent");
    }

    #[test]
    fn crlf_is_normalized_and_final_newline_added() {
        assert_eq!(fmt("let x = 1;\r\nlet y = 2;"), "let x = 1;\nlet y = 2;\n");
    }

    #[test]
    fn idempotent() {
        let src = "fn f() {\nlet x = [1,\n2];\nif true {\nprint(\"{}\", x);\n}\n}\n";
        let once = fmt(src);
        assert_eq!(fmt(&once), once);
    }

    #[test]
    fn js_block_body_is_reindented_not_respaced() {
        // Body lines shift one level in; spacing inside a line is raw JS
        // and stays untouched (`return  x+1;`).
        let src = "@js f(x: int) {\nreturn  x+1;\n}@\nlet y=2;";
        assert_eq!(
            fmt(src),
            "@js f(x: int) {\n    return  x+1;\n}@\nlet y = 2;\n"
        );
    }

    #[test]
    fn global_token_spacing() {
        assert_eq!(
            fmt("@global SHOW=false;\nlet x=1;"),
            "@global SHOW = false;\nlet x = 1;\n"
        );
    }

    #[test]
    fn lex_errors_are_errors() {
        assert!(format_source("let s = \"unterminated").is_err());
    }

    #[test]
    fn unbalanced_brackets_are_errors() {
        assert!(format_source("fn f() {\nlet x = 1;\n").is_err());
    }
}
