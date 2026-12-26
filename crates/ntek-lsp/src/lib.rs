//! Language-server logic for ntek, kept testable in-process: the
//! `ntek-lsp` binary frames JSON-RPC over stdio and feeds every message to
//! [`Server::handle`], which returns the messages to send back. (Diagnostics
//! resolve imports on disk, and `ntek-lsp.json` manifests may run a configured
//! declaration command.)
//!
//! Features
//! - diagnostics: lex, parse and type errors (with ranges)
//! - hover, and go-to-definition for locals/params, top-level
//!   `fn` / `json` / `let` / `const`, and names from imported modules
//! - doc comments (`///` lines or `/** ... */` blocks directly above a
//!   declaration) shown on hover and as completion `documentation`,
//!   alongside the declared signature
//! - document symbols (outline)
//! - completion: keywords, types, built-ins, names declared in the file
//!   (with signatures), imported names, and the json / vec methods
//!   after a `.`
//!
//! The standard IO host functions are always known (generated from the
//! same registry the `ntek` CLI registers). The editor does not know your
//! app's _other_ host functions: declare them in a
//! `ntek-lsp.json` manifest (searched upward from the opened file) and/or
//! through `initializationOptions`, in either case as
//! `{"hostFunctions": [{"name": "send", "params": ["str", "json"], "ret": "bool"}]}`.
//! A manifest may also carry `"hostFunctionsCommand": ["argv", ...]`: the
//! LSP runs it once per session and merges the declarations it prints
//! (a JSON array, or `{"hostFunctions": [...]}`) — hosts generate these
//! from their real registries (`Engine::host_signatures`), so editor
//! signatures cannot drift from runtime ones.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use ntek::ast::{
    ArmBody, Block, ElseBranch, Expr, ExprKind, IfCond, IfStmt, LambdaBody, MatchArm, ObjectField,
    Pat, PatKind, Pattern, Stmt, StmtKind, TemplatePiece,
};
use ntek::builtin_docs::{BUILTIN_FUNCTIONS, METHODS};
use ntek::check::resolve_type;
use ntek::engine::Engine;
use ntek::format::format_source_with_indent;
use ntek::host_io::{IoOptions, register_io_fns};
use ntek::lexer::Lexer;
use ntek::parser::Parser;
use ntek::token::{Token, TokenKind};
use ntek::types::Type;
use ntek::value::Value;

const KEYWORDS: &[&str] = &[
    "let", "const", "fn", "return", "try", "if", "else", "for", "in", "while", "json", "true",
    "false", "match", "enum", "import", "defer",
];
const CONTEXTUAL: &[&str] = &["some", "ok", "err", "none", "null"];
const TYPES: &[&str] = &[
    "int", "float", "bool", "str", "void", "json", "vec", "option", "result", "fn", "tuple", "js",
];

// ---- JSON helpers ------------------------------------------------------------

fn s(text: &str) -> Value {
    Value::Str(text.into())
}

fn i(n: i64) -> Value {
    Value::Int(n)
}

fn arr(items: Vec<Value>) -> Value {
    Value::Vec(items)
}

fn get<'v>(v: &'v Value, key: &str) -> Option<&'v Value> {
    match v {
        Value::Object(o) => o.fields.get(key),
        _ => None,
    }
}

fn get_str<'v>(v: &'v Value, key: &str) -> Option<&'v str> {
    match get(v, key)? {
        Value::Str(text) => Some(text.as_str()),
        _ => None,
    }
}

fn get_int(v: &Value, key: &str) -> Option<i64> {
    match get(v, key)? {
        Value::Int(n) => Some(*n),
        _ => None,
    }
}

fn response(id: &Value, result: Value) -> Value {
    Value::json_object([
        ("jsonrpc", s("2.0")),
        ("id", id.clone()),
        ("result", result),
    ])
}

fn error_response(id: &Value, code: i64, message: &str) -> Value {
    Value::json_object([
        ("jsonrpc", s("2.0")),
        ("id", id.clone()),
        (
            "error",
            Value::json_object([("code", i(code)), ("message", s(message))]),
        ),
    ])
}

fn notification(method: &str, params: Value) -> Value {
    Value::json_object([
        ("jsonrpc", s("2.0")),
        ("method", s(method)),
        ("params", params),
    ])
}

// ---- positions ------------------------------------------------------------------

/// Byte offset -> (line, UTF-16 column), as LSP expects.
pub fn offset_to_position(text: &str, offset: usize) -> (u32, u32) {
    let offset = offset.min(text.len());
    let mut line = 0u32;
    let mut col = 0u32;
    for (idx, ch) in text.char_indices() {
        if idx >= offset {
            break;
        }
        if ch == '\n' {
            line += 1;
            col = 0;
        } else {
            col += ch.len_utf16() as u32;
        }
    }
    (line, col)
}

/// (line, UTF-16 column) -> byte offset (clamped to the line / document).
pub fn position_to_offset(text: &str, line: u32, col: u32) -> usize {
    let mut offset = 0usize;
    for (n, l) in text.split('\n').enumerate() {
        if n as u32 == line {
            let mut units = 0u32;
            for (idx, ch) in l.char_indices() {
                if units >= col {
                    return offset + idx;
                }
                units += ch.len_utf16() as u32;
            }
            return offset + l.len();
        }
        offset += l.len() + 1;
    }
    text.len()
}

fn position(line: u32, col: u32) -> Value {
    Value::json_object([("line", i(line as i64)), ("character", i(col as i64))])
}

fn range(text: &str, start: usize, end: usize) -> Value {
    let (sl, sc) = offset_to_position(text, start);
    let (el, ec) = offset_to_position(text, end);
    Value::json_object([("start", position(sl, sc)), ("end", position(el, ec))])
}

// ---- text analysis (token based, so it works on files with errors) --------------------

fn tokens_of(text: &str) -> Vec<Token> {
    Lexer::new(text).tokenize().unwrap_or_default()
}

fn matching_brace(tokens: &[Token], open: usize) -> Option<usize> {
    let mut depth = 0i32;
    for (k, t) in tokens.iter().enumerate().skip(open) {
        match &t.kind {
            TokenKind::LBrace => depth += 1,
            TokenKind::RBrace => {
                depth -= 1;
                if depth == 0 {
                    return Some(k);
                }
            }
            _ => {}
        }
    }
    None
}

struct Decl {
    name: String,
    /// LSP SymbolKind: 12 function, 13 variable, 14 constant, 23 struct.
    kind: i64,
    name_start: usize,
    name_end: usize,
    start: usize,
    end: usize,
    detail: String,
    /// Doc comment (`/// ...` lines or a `/** ... */` block) immediately
    /// preceding the declaration, if any.
    doc: Option<String>,
}

/// The doc comment immediately preceding offset `start`: consecutive
/// `///` lines on the lines directly above (four or more slashes is a
/// plain comment, Rust-style), or a `/** ... */` block whose end is
/// separated from `start` only by whitespace. Anything else breaks
/// the attachment.
fn doc_comment_before(text: &str, start: usize) -> Option<String> {
    let start = start.min(text.len());
    let prefix = &text[..start];
    // Complete lines only: the final split segment is the partial line
    // the declaration itself sits on.
    let mut lines: Vec<&str> = prefix.split('\n').collect();
    lines.pop();
    let mut doc_lines: Vec<String> = Vec::new();
    for line in lines.iter().rev() {
        let trimmed = line.trim();
        let Some(rest) = trimmed.strip_prefix("///") else {
            break;
        };
        if rest.starts_with('/') {
            break; // `////` and beyond: an ordinary comment
        }
        doc_lines.push(rest.strip_prefix(' ').unwrap_or(rest).to_string());
    }
    if !doc_lines.is_empty() {
        doc_lines.reverse();
        while matches!(doc_lines.last(), Some(l) if l.trim().is_empty()) {
            doc_lines.pop();
        }
        let doc = doc_lines.join("\n").trim().to_string();
        if !doc.is_empty() {
            return Some(doc);
        }
    }
    // Block form: `/** text */` immediately before the declaration.
    let trimmed = prefix.trim_end();
    let inner = trimmed.strip_suffix("*/")?;
    let open = inner.rfind("/**")?;
    let body = &inner[open + 3..];
    let doc = body
        .lines()
        .map(|l| {
            let l = l.trim();
            let l = l.strip_prefix('*').unwrap_or(l).trim_start();
            l.strip_prefix(' ').unwrap_or(l)
        })
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string();
    if doc.is_empty() { None } else { Some(doc) }
}

/// Top-level declarations, found by scanning tokens at brace depth 0.
fn declarations(text: &str) -> Vec<Decl> {
    let tokens = tokens_of(text);
    let mut out = Vec::new();
    let mut depth = 0i32;
    for idx in 0..tokens.len() {
        match &tokens[idx].kind {
            TokenKind::LBrace => depth += 1,
            TokenKind::RBrace => depth -= 1,
            _ => {}
        }
        if depth != 0 {
            continue;
        }
        // `@js name(...) { ... }@` is captured by the lexer as one token;
        // the name lives in the signature text, not in a following token.
        if let TokenKind::JsBlock { signature, .. } = &tokens[idx].kind {
            if let Some((name, name_start, name_end)) =
                js_name_in(signature, tokens[idx].span.start + "@js".len())
            {
                out.push(Decl {
                    name,
                    kind: 12,
                    name_start,
                    name_end,
                    start: tokens[idx].span.start,
                    end: tokens[idx].span.end,
                    detail: format!("@js {} {{ ... }}@", signature.trim()),
                    doc: doc_comment_before(text, tokens[idx].span.start),
                });
            }
            continue;
        }
        let kind = match &tokens[idx].kind {
            TokenKind::Fn => 12,
            TokenKind::Enum => 10,
            TokenKind::Let | TokenKind::AtGlobal => 13,
            TokenKind::Const => 14,
            TokenKind::Json
                if matches!(tokens.get(idx + 2).map(|t| &t.kind), Some(TokenKind::Eq)) =>
            {
                23
            }
            _ => continue,
        };
        let Some(name_tok) = tokens.get(idx + 1) else {
            continue;
        };
        let TokenKind::Ident(name) = &name_tok.kind else {
            continue;
        };

        let start = tokens[idx].span.start;
        let name_end = name_tok.span.end;
        let find =
            |from: usize, want: &TokenKind| (from..tokens.len()).find(|&j| &tokens[j].kind == want);

        let (end, detail_end) = match kind {
            12 => match find(idx, &TokenKind::LBrace) {
                Some(j) => {
                    let close = matching_brace(&tokens, j).map(|k| tokens[k].span.end);
                    (close.unwrap_or(tokens[j].span.end), tokens[j].span.start)
                }
                None => (name_end, name_end),
            },
            10 => match find(idx, &TokenKind::LBrace) {
                Some(j) => {
                    let close = matching_brace(&tokens, j).map(|k| tokens[k].span.end);
                    let end = close.unwrap_or(tokens[j].span.end);
                    (end, end)
                }
                None => (name_end, name_end),
            },
            23 => match find(idx, &TokenKind::Semi) {
                Some(j) => (tokens[j].span.end, tokens[j].span.end),
                None => (name_end, name_end),
            },
            _ => {
                let detail_end = find(idx, &TokenKind::Eq)
                    .map(|j| tokens[j].span.start)
                    .unwrap_or(name_end);
                let end = find(idx, &TokenKind::Semi)
                    .map(|j| tokens[j].span.end)
                    .unwrap_or(name_end);
                (end, detail_end)
            }
        };
        out.push(Decl {
            name: name.clone(),
            kind,
            name_start: name_tok.span.start,
            name_end,
            start,
            end,
            detail: text[start..detail_end.max(start)].trim().to_string(),
            doc: doc_comment_before(text, start),
        });
    }
    out
}

/// The name of a `@js` declaration and its absolute span in the source,
/// from the signature text captured by the lexer (`sig_start` is the
/// offset just past `@js`). `None` for a malformed signature.
fn js_name_in(signature: &str, sig_start: usize) -> Option<(String, usize, usize)> {
    let bytes = signature.as_bytes();
    let mut i = 0;
    while i < bytes.len() && (bytes[i] as char).is_ascii_whitespace() {
        i += 1;
    }
    let start = i;
    while i < bytes.len() && ((bytes[i] as char).is_ascii_alphanumeric() || bytes[i] == b'_') {
        i += 1;
    }
    if i == start {
        return None;
    }
    Some((
        signature[start..i].to_string(),
        sig_start + start,
        sig_start + i,
    ))
}

/// One diagnostic per `@js` block whose body has unbalanced brackets.
/// The body is raw JavaScript the ntek parser never looks inside; a
/// cheap JS-aware scanner (strings, comments, template literals and
/// regex literals are skipped) catches the common mistake of writing the
/// function's own closing `}` before the block's `}@`.
fn js_balance_diagnostics(text: &str) -> Vec<Value> {
    let mut out = Vec::new();
    for t in tokens_of(text) {
        let TokenKind::JsBlock { signature, body } = &t.kind else {
            continue;
        };
        // The body starts after `@js` + signature + the opening `{`.
        let body_start = t.span.start + "@js".len() + signature.len() + 1;
        for (offset, message) in js_syntax_errors(body).into_iter().take(20) {
            let abs = (body_start + offset).min(text.len());
            let end = text[abs..]
                .chars()
                .next()
                .map(|c| abs + c.len_utf8())
                .unwrap_or(abs);
            out.push(Value::json_object([
                ("range", range(text, abs, end)),
                ("severity", i(1)),
                ("source", s("ntek")),
                ("code", s("js error")),
                ("message", s(&message)),
            ]));
        }
    }
    out
}

/// Every syntax error oxc reports for a JS body, as (byte offset, message).
fn js_syntax_errors(body: &str) -> Vec<(usize, String)> {
    use oxc_allocator::Allocator;
    use oxc_parser::Parser;
    use oxc_span::SourceType;
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, body, SourceType::mjs()).parse();
    parsed
        .diagnostics
        .iter()
        .map(|e| {
            let offset = e
                .labels
                .first()
                .map(|label| label.offset() as usize)
                .unwrap_or(0);
            (offset, e.message.to_string())
        })
        .collect()
}

/// Every name introduced anywhere in the file (for completion).
fn scan_names(text: &str) -> BTreeMap<String, i64> {
    let tokens = tokens_of(text);
    let mut map = BTreeMap::new();
    for w in 0..tokens.len() {
        let next = tokens.get(w + 1).map(|t| &t.kind);
        match (&tokens[w].kind, next) {
            (TokenKind::Let | TokenKind::AtGlobal, Some(TokenKind::Ident(n))) => {
                map.insert(n.clone(), 6);
            }
            (TokenKind::Const, Some(TokenKind::Ident(n))) => {
                map.insert(n.clone(), 21);
            }
            // `let (a, (b, c)) = ...;` — the names live inside the
            // pattern's parentheses, at any nesting depth.
            (TokenKind::Let | TokenKind::Const, Some(TokenKind::LParen)) => {
                let kind = if matches!(tokens[w].kind, TokenKind::Let) {
                    6
                } else {
                    21
                };
                let mut j = w + 2;
                let mut depth = 1i32;
                while depth > 0 {
                    match tokens.get(j).map(|t| &t.kind) {
                        None => break, // unterminated pattern while typing
                        Some(TokenKind::LParen) => {
                            depth += 1;
                            j += 1;
                        }
                        Some(TokenKind::RParen) => {
                            depth -= 1;
                            j += 1;
                        }
                        Some(TokenKind::Ident(n)) if n != "_" => {
                            map.insert(n.clone(), kind);
                            j += 1;
                        }
                        _ => j += 1,
                    }
                }
            }
            (TokenKind::Fn, Some(TokenKind::Ident(n))) => {
                map.insert(n.clone(), 3);
            }
            (TokenKind::JsBlock { signature, .. }, _) => {
                if let Some((name, _, _)) = js_name_in(signature, tokens[w].span.start + 3) {
                    map.insert(name, 3);
                }
            }
            (TokenKind::Enum, Some(TokenKind::Ident(n))) => {
                map.insert(n.clone(), 13);
            }
            (TokenKind::Json, Some(TokenKind::Ident(n)))
                if matches!(tokens.get(w + 2).map(|t| &t.kind), Some(TokenKind::Eq)) =>
            {
                map.insert(n.clone(), 22);
            }
            (TokenKind::For, Some(TokenKind::Ident(n))) => {
                map.insert(n.clone(), 6);
                if let (Some(TokenKind::Comma), Some(TokenKind::Ident(m))) = (
                    tokens.get(w + 2).map(|t| &t.kind),
                    tokens.get(w + 3).map(|t| &t.kind),
                ) {
                    map.insert(m.clone(), 6);
                }
            }
            _ => {}
        }
    }
    map
}

fn word_at(text: &str, offset: usize) -> Option<(String, usize, usize)> {
    let offset = offset.min(text.len());
    let is_word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let mut start = offset;
    for (idx, c) in text[..offset].char_indices().rev() {
        if is_word(c) {
            start = idx;
        } else {
            break;
        }
    }
    let mut end = offset;
    for (idx, c) in text[offset..].char_indices() {
        if is_word(c) {
            end = offset + idx + c.len_utf8();
        } else {
            break;
        }
    }
    if start == end {
        None
    } else {
        Some((text[start..end].to_string(), start, end))
    }
}

/// `value.|` or `value.partial|` (but not a `..` range).
fn is_member_context(text: &str, offset: usize) -> bool {
    let before = &text[..offset.min(text.len())];
    let trimmed = before.trim_end_matches(|c: char| c.is_ascii_alphanumeric() || c == '_');
    trimmed.ends_with('.') && !trimmed.ends_with("..")
}

/// `file:///home/me/a.ntek` -> `/home/me/a.ntek`; `file:///C:/a.ntek` -> `C:/a.ntek`.
fn uri_to_path(uri: &str) -> Option<std::path::PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let mut bytes: Vec<u8> = Vec::with_capacity(rest.len());
    let raw = rest.as_bytes();
    let mut k = 0;
    while k < raw.len() {
        if raw[k] == b'%' && k + 2 < raw.len() {
            let hex = std::str::from_utf8(&raw[k + 1..k + 3])
                .ok()
                .and_then(|h| u8::from_str_radix(h, 16).ok());
            if let Some(v) = hex {
                bytes.push(v);
                k += 3;
                continue;
            }
        }
        bytes.push(raw[k]);
        k += 1;
    }
    let mut path = String::from_utf8(bytes).ok()?;
    // `/C:/dir/file` (Windows): drop the leading slash before the drive letter
    let b = path.as_bytes();
    if b.len() >= 3 && b[0] == b'/' && b[2] == b':' && b[1].is_ascii_alphabetic() {
        path.remove(0);
    }
    Some(std::path::PathBuf::from(path))
}

fn parse_type_str(src: &str, info: &ntek::check::TypeInfo) -> Option<Type> {
    let tokens = Lexer::new(src).tokenize().ok()?;
    let te = Parser::new(tokens).parse_type().ok()?;
    resolve_type(&te, info).ok()
}

fn builtin_doc(name: &str) -> Option<&'static str> {
    BUILTIN_FUNCTIONS
        .iter()
        .chain(METHODS.iter())
        .find(|(n, _)| *n == name)
        .map(|(_, doc)| *doc)
}

fn code_block(text: &str) -> String {
    format!("```ntek\n{text}\n```")
}

// ---- the server -----------------------------------------------------------------------

#[derive(Clone)]
struct HostDecl {
    name: String,
    params: Vec<Type>,
    ret: Type,
    doc: Option<String>,
}

impl HostDecl {
    fn signature(&self) -> String {
        let params: Vec<String> = self.params.iter().map(|t| t.to_string()).collect();
        format!("fn {}({}): {}", self.name, params.join(", "), self.ret)
    }
}

/// The host functions and types one document can see.
struct Surface {
    types: BTreeSet<String>,
    host: BTreeMap<String, HostDecl>,
}

fn parse_decl(item: &Value, info: &ntek::check::TypeInfo) -> Option<HostDecl> {
    let name = get_str(item, "name")?;
    let params: Vec<Type> = match get(item, "params") {
        Some(Value::Vec(ps)) => ps
            .iter()
            .map(|p| match p {
                Value::Str(t) => parse_type_str(t, info).unwrap_or(Type::Json),
                _ => Type::Json,
            })
            .collect(),
        _ => Vec::new(),
    };
    let ret = get_str(item, "ret")
        .and_then(|t| parse_type_str(t, info))
        .unwrap_or(Type::Void);
    Some(HostDecl {
        name: name.to_string(),
        params,
        ret,
        doc: get_str(item, "doc").map(|d| d.to_string()),
    })
}

/// A path in a form that can be prefix-matched against manifest roots.
fn comparable(path: &str) -> String {
    let path = path.replace('\\', "/");
    let path = path.trim_end_matches('/');
    if cfg!(windows) {
        path.to_lowercase()
    } else {
        path.to_string()
    }
}

/// The app manifests (written by `Engine::set_app_name` hosts) whose roots
/// contain `script`; the most specific root wins. These files are data
/// only: `hostFunctionsCommand` is never honoured here.
fn app_manifests(hosts_dir: &Path, script: &Path) -> Vec<Value> {
    let script = comparable(&script.to_string_lossy());
    let Ok(entries) = std::fs::read_dir(hosts_dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries.filter_map(|e| e.ok().map(|e| e.path())).collect();
    files.sort();
    let mut best = 0;
    let mut found = Vec::new();
    for file in files {
        if file.extension().is_none_or(|x| x != "json") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&file) else {
            continue;
        };
        let Ok(manifest) = Value::from_json(&text) else {
            continue;
        };
        let Some(Value::Vec(roots)) = get(&manifest, "roots") else {
            continue;
        };
        let depth = roots
            .iter()
            .filter_map(|r| match r {
                Value::Str(r) => Some(comparable(r)),
                _ => None,
            })
            .filter(|r| {
                script
                    .strip_prefix(r.as_str())
                    .is_some_and(|rest| rest.starts_with('/'))
            })
            .map(|r| r.len() + 1)
            .max()
            .unwrap_or(0);
        if depth == 0 || depth < best {
            continue;
        }
        if depth > best {
            found.clear();
            best = depth;
        }
        found.push(manifest);
    }
    found
}

#[derive(Default)]
pub struct Server {
    /// Where apps publish their manifests (`<global module dir>/hosts`).
    hosts_dir: Option<PathBuf>,
    docs: HashMap<String, String>,
    host: Vec<HostDecl>,
    /// argv keys of host-declaration commands already run this session.
    ran_host_commands: Vec<String>,
    /// `ntek-lsp.json` manifests already applied this session.
    applied_manifests: Vec<PathBuf>,
    /// Extra directories to look for a manifest in when none is found up
    /// the document's directory tree (`initializationOptions.extraManifestDirs`).
    extra_manifest_dirs: Vec<PathBuf>,
    shutdown: bool,
    exit: bool,
}

/// The standard IO host surface — the same registrations the `ntek` CLI
/// makes, generated from the live registry so it cannot drift. These are
/// known everywhere; host-specific functions (QR's `batchplay`, `key_*`,
/// ...) layer on top via initialization options or a `ntek-lsp.json` manifest,
/// and later declarations win name collisions.
fn standard_host_decls() -> Vec<HostDecl> {
    let mut engine = Engine::new();
    register_io_fns(
        &mut engine,
        IoOptions {
            allow_exit: true,
            allow_exec: true,
            ..Default::default()
        },
    );
    ntek::host_term::register_terminal_fns(&mut engine);
    engine
        .host_signatures()
        .into_iter()
        .map(|hf| HostDecl {
            name: hf.name,
            params: hf.params,
            ret: hf.ret,
            doc: hf.doc,
        })
        .collect()
}

impl Server {
    pub fn new() -> Self {
        Self {
            host: standard_host_decls(),
            hosts_dir: ntek::engine::global_module_dir().map(|d| d.join("hosts")),
            ..Self::default()
        }
    }

    /// `Some(code)` once the client sent `exit` (0 after a clean `shutdown`).
    pub fn exit_code(&self) -> Option<i32> {
        if self.exit {
            Some(if self.shutdown { 0 } else { 1 })
        } else {
            None
        }
    }

    /// Handle one incoming message; returns the messages to send back.
    pub fn handle(&mut self, msg: &Value) -> Vec<Value> {
        let Some(method) = get_str(msg, "method") else {
            return Vec::new(); // a response from the client: nothing to do
        };
        let id = get(msg, "id");
        let params = get(msg, "params").cloned().unwrap_or(Value::Null);

        match (method, id) {
            ("initialize", Some(id)) => {
                self.configure(&params);
                vec![response(id, initialize_result())]
            }
            ("shutdown", Some(id)) => {
                self.shutdown = true;
                vec![response(id, Value::Null)]
            }
            ("exit", _) => {
                self.exit = true;
                Vec::new()
            }
            ("textDocument/didOpen", None) => {
                let doc = get(&params, "textDocument");
                let uri = doc.and_then(|d| get_str(d, "uri"));
                let text = doc.and_then(|d| get_str(d, "text"));
                match (uri, text) {
                    (Some(uri), Some(text)) => {
                        self.docs.insert(uri.to_string(), text.to_string());
                        self.discover_manifest(uri);
                        vec![self.publish(uri)]
                    }
                    _ => Vec::new(),
                }
            }
            ("textDocument/didChange", None) => {
                let uri = get(&params, "textDocument").and_then(|d| get_str(d, "uri"));
                let last = match get(&params, "contentChanges") {
                    Some(Value::Vec(changes)) => changes.last(),
                    _ => None,
                };
                match (uri, last.and_then(|c| get_str(c, "text"))) {
                    (Some(uri), Some(text)) => {
                        self.docs.insert(uri.to_string(), text.to_string());
                        vec![self.publish(uri)]
                    }
                    _ => Vec::new(),
                }
            }
            ("textDocument/didClose", None) => {
                let uri = get(&params, "textDocument").and_then(|d| get_str(d, "uri"));
                match uri {
                    Some(uri) => {
                        self.docs.remove(uri);
                        vec![notification(
                            "textDocument/publishDiagnostics",
                            Value::json_object([("uri", s(uri)), ("diagnostics", arr(Vec::new()))]),
                        )]
                    }
                    None => Vec::new(),
                }
            }
            ("textDocument/formatting", Some(id)) => vec![response(id, self.formatting(&params))],
            ("textDocument/hover", Some(id)) => vec![response(id, self.hover(&params))],
            ("textDocument/completion", Some(id)) => vec![response(id, self.completion(&params))],
            ("textDocument/definition", Some(id)) => vec![response(id, self.definition(&params))],
            ("textDocument/documentSymbol", Some(id)) => {
                vec![response(id, self.document_symbols(&params))]
            }
            (_, Some(id)) => vec![error_response(
                id,
                -32601,
                &format!("method not found: {method}"),
            )],
            _ => Vec::new(), // unknown notification
        }
    }

    fn configure(&mut self, params: &Value) {
        if let Some(opts) = get(params, "initializationOptions") {
            self.apply_host_decls(opts);
            if let Some(dir) = get_str(opts, "hostsDir") {
                self.hosts_dir = Some(PathBuf::from(dir));
            }
            // Fallback manifest locations for documents with no
            // `ntek-lsp.json` above them (e.g. a host's global config dir).
            if let Some(Value::Vec(dirs)) = get(opts, "extraManifestDirs") {
                for d in dirs {
                    if let Value::Str(s) = d {
                        self.extra_manifest_dirs.push(PathBuf::from(s.to_string()));
                    }
                }
            }
        }
    }

    fn push_host_decl(&mut self, item: &Value) {
        if let Some(decl) = parse_decl(item, &ntek::check::TypeInfo::default()) {
            self.host.push(decl);
        }
    }

    /// Apply `hostFunctions` declarations and an optional
    /// `hostFunctionsCommand` from a JSON object (initialization options
    /// or a `ntek-lsp.json` manifest). The command is run once per session
    /// (cached by argv); its stdout must be a declarations array or
    /// `{"hostFunctions": [...]}`. Command declarations are pushed last,
    /// so they win name collisions in the engine registry.
    fn apply_host_decls(&mut self, obj: &Value) {
        if let Some(Value::Vec(items)) = get(obj, "hostFunctions") {
            for item in items {
                self.push_host_decl(item);
            }
        }
        if let Some(Value::Vec(parts)) = get(obj, "hostFunctionsCommand") {
            let argv: Vec<String> = parts
                .iter()
                .filter_map(|p| match p {
                    Value::Str(s) => Some(s.to_string()),
                    _ => None,
                })
                .collect();
            if argv.len() == parts.len() && !argv.is_empty() {
                self.run_host_command(&argv);
            }
        }
    }

    fn run_host_command(&mut self, argv: &[String]) {
        let key = argv.join("\u{1f}");
        if self.ran_host_commands.contains(&key) {
            return;
        }
        self.ran_host_commands.push(key);
        let Ok(output) = std::process::Command::new(&argv[0])
            .args(&argv[1..])
            .output()
        else {
            return;
        };
        if !output.status.success() {
            return;
        }
        let Ok(text) = String::from_utf8(output.stdout) else {
            return;
        };
        let Ok(value) = Value::from_json(&text) else {
            return;
        };
        let items = match &value {
            Value::Vec(items) => items.clone(),
            v => match get(v, "hostFunctions") {
                Some(Value::Vec(items)) => items.clone(),
                _ => Vec::new(),
            },
        };
        for item in &items {
            self.push_host_decl(item);
        }
    }

    /// Find `ntek-lsp.json` walking up from the document's directory and
    /// apply it (once per manifest path per session). When none is found,
    /// fall back to the configured `extraManifestDirs`.
    fn discover_manifest(&mut self, uri: &str) {
        if let Some(path) = uri_to_path(uri) {
            if let Some(mut dir) = path.parent().map(|p| p.to_path_buf()) {
                for _ in 0..16 {
                    if self.try_manifest(dir.join("ntek-lsp.json")) {
                        return;
                    }
                    let Some(parent) = dir.parent() else {
                        break;
                    };
                    dir = parent.to_path_buf();
                }
            }
        }
        let dirs = self.extra_manifest_dirs.clone();
        for dir in dirs {
            if self.try_manifest(dir.join("ntek-lsp.json")) {
                return;
            }
        }
    }

    /// Apply the manifest at `candidate` if it exists (once per session).
    /// Returns whether a manifest was applied from there.
    fn try_manifest(&mut self, candidate: PathBuf) -> bool {
        if self.applied_manifests.contains(&candidate) {
            return true;
        }
        let text = self
            .docs
            .get(&uri_of(&candidate))
            .cloned()
            .or_else(|| std::fs::read_to_string(&candidate).ok());
        let Some(text) = text else {
            return false;
        };
        self.applied_manifests.push(candidate);
        if let Ok(value) = Value::from_json(&text) {
            self.apply_host_decls(&value);
        }
        true
    }

    /// Standard and manually declared functions, overlaid with the app's
    /// generated manifest. Read from disk on every request, so a rewritten
    /// manifest (including removed functions) applies without a restart.
    fn surface(&self, uri: &str) -> Surface {
        let manifests = match (&self.hosts_dir, uri_to_path(uri)) {
            (Some(dir), Some(script)) => app_manifests(dir, &script),
            _ => Vec::new(),
        };
        let mut types = BTreeSet::new();
        for manifest in &manifests {
            if let Some(Value::Vec(items)) = get(manifest, "types") {
                for item in items {
                    if let Value::Str(name) = item {
                        if ntek::host::is_valid_host_type_name(name) {
                            types.insert(name.to_string());
                        }
                    }
                }
            }
        }
        let mut info = ntek::check::TypeInfo::default();
        info.host_types = types.iter().cloned().collect();
        let mut host: BTreeMap<String, HostDecl> = self
            .host
            .iter()
            .map(|h| (h.name.clone(), h.clone()))
            .collect();
        for manifest in &manifests {
            if let Some(Value::Vec(items)) = get(manifest, "hostFunctions") {
                for decl in items.iter().filter_map(|item| parse_decl(item, &info)) {
                    host.insert(decl.name.clone(), decl);
                }
            }
        }
        Surface { types, host }
    }

    fn engine(&self, uri: &str) -> Engine {
        let surface = self.surface(uri);
        let mut engine = Engine::new();
        for name in &surface.types {
            engine.register_host_type(name);
        }
        for h in surface.host.values() {
            engine.declare_host_fn(&h.name, h.params.clone(), h.ret.clone());
        }
        engine
    }

    // ---- diagnostics ---------------------------------------------------------------

    fn publish(&self, uri: &str) -> Value {
        let diagnostics = match self.docs.get(uri) {
            Some(text) => self.diagnostics_for(uri, text),
            None => Vec::new(),
        };
        notification(
            "textDocument/publishDiagnostics",
            Value::json_object([("uri", s(uri)), ("diagnostics", arr(diagnostics))]),
        )
    }

    pub fn diagnostics(&self, text: &str) -> Vec<Value> {
        self.diagnostics_for("", text)
    }

    /// Diagnostics for a document; `import` is resolved next to the file.
    /// One diagnostic per collected error (checker recovers between
    /// declarations, so independent mistakes all show at once).
    pub fn diagnostics_for(&self, uri: &str, text: &str) -> Vec<Value> {
        let engine = self.engine(uri);
        let errors = match uri_to_path(uri) {
            Some(path) => engine.check_at(text, &path),
            None => engine.check_all(text),
        };
        let mut out: Vec<Value> = errors
            .iter()
            .map(|e| Self::one_diagnostic(e, text))
            .collect();
        // `@js` bodies are opaque to the ntek parser: check their
        // brackets/strings/comments here (see `js_balance_diagnostics`).
        out.extend(js_balance_diagnostics(text));
        out
    }

    fn one_diagnostic(e: &ntek::error::Error, text: &str) -> Value {
        if e.module.is_some() {
            // The error is in an imported file: show it on the first line.
            let module = e.module.as_ref().map(|m| m.0.clone()).unwrap_or_default();
            let at = e
                .span
                .map(|s| format!(" at {}:{}", s.line, s.col))
                .unwrap_or_default();
            let end = text.chars().next().map(|c| c.len_utf8()).unwrap_or(0);
            return Value::json_object([
                ("range", range(text, 0, end)),
                ("severity", i(1)),
                ("source", s("ntek")),
                ("code", s(e.kind.label())),
                (
                    "message",
                    s(&format!("in module `{module}`{at}: {}", e.message)),
                ),
            ]);
        }
        let (start, end) = match e.span {
            Some(sp) => {
                let start = sp.start.min(text.len());
                let mut end = sp.end.max(start).min(text.len());
                if end == start {
                    // zero-width (e.g. end of file): highlight one character
                    end = text[start..]
                        .chars()
                        .next()
                        .map(|c| start + c.len_utf8())
                        .unwrap_or(start);
                }
                (start, end)
            }
            None => (0, 0),
        };
        Value::json_object([
            ("range", range(text, start, end)),
            ("severity", i(1)),
            ("source", s("ntek")),
            ("code", s(e.kind.label())),
            ("message", s(&e.message)),
        ])
    }

    // ---- requests ----------------------------------------------------------------------

    fn locate(&self, params: &Value) -> Option<(String, &String, usize)> {
        let uri = get(params, "textDocument").and_then(|t| get_str(t, "uri"))?;
        let pos = get(params, "position")?;
        let line = get_int(pos, "line")?;
        let col = get_int(pos, "character")?;
        let text = self.docs.get(uri)?;
        let offset = position_to_offset(text, line.max(0) as u32, col.max(0) as u32);
        Some((uri.to_string(), text, offset))
    }

    /// Full-document formatting as a single whole-document edit (the
    /// formatter is token-based; see `ntek::format`). The editor's
    /// `FormattingOptions.tabSize` is honored; unparseable or
    /// already-formatted documents produce no edits.
    fn formatting(&self, params: &Value) -> Value {
        let Some(uri) = get(params, "textDocument").and_then(|d| get_str(d, "uri")) else {
            return Value::Null;
        };
        let Some(text) = self.docs.get(uri) else {
            return Value::Null;
        };
        let tab_size = get(params, "options")
            .and_then(|o| get_int(o, "tabSize"))
            .and_then(|n| usize::try_from(n).ok())
            .unwrap_or(ntek::format::DEFAULT_INDENT_WIDTH);
        let Ok(formatted) = format_source_with_indent(text, tab_size) else {
            return Value::Null;
        };
        if formatted == *text {
            return arr(Vec::new());
        }
        let (end_line, end_char) = offset_to_position(text, text.len());
        let pos = |line: u32, character: u32| {
            Value::json_object([("line", i(line as i64)), ("character", i(character as i64))])
        };
        arr(vec![Value::json_object([
            (
                "range",
                Value::json_object([("start", pos(0, 0)), ("end", pos(end_line, end_char))]),
            ),
            ("newText", s(&formatted)),
        ])])
    }

    fn hover(&self, params: &Value) -> Value {
        let Some((uri, text, offset)) = self.locate(params) else {
            return Value::Null;
        };
        let Some((word, start, end)) = word_at(text, offset) else {
            return Value::Null;
        };

        let mut blocks: Vec<String> = Vec::new();
        let (local_detail, local_doc) = local_hover(text, offset);
        if let Some(detail) = local_detail {
            blocks.push(code_block(&detail));
            if let Some(doc) = local_doc {
                blocks.push(doc);
            }
        } else if let Some(d) = declarations(text).iter().find(|d| d.name == word) {
            blocks.push(code_block(&d.detail));
            if let Some(doc) = &d.doc {
                blocks.push(doc.clone());
            }
        } else if let Some(h) = self.surface(&uri).host.get(&*word) {
            blocks.push(code_block(&h.signature()));
            if let Some(doc) = &h.doc {
                blocks.push(doc.clone());
            }
        } else if let Some(path) = uri_to_path(&uri) {
            let mut visited = Vec::new();
            if let Some((detail, doc)) = self.hover_in_imports(&path, text, &word, &mut visited) {
                blocks.push(code_block(&detail));
                if let Some(doc) = doc {
                    blocks.push(doc);
                }
            }
        }
        if let Some(doc) = builtin_doc(&word) {
            blocks.push(doc.to_string());
        }
        if blocks.is_empty() {
            return Value::Null;
        }
        Value::json_object([
            (
                "contents",
                Value::json_object([("kind", s("markdown")), ("value", s(&blocks.join("\n\n")))]),
            ),
            ("range", range(text, start, end)),
        ])
    }

    fn definition(&self, params: &Value) -> Value {
        let Some((uri, text, offset)) = self.locate(params) else {
            return Value::Null;
        };
        let Some((word, _, _)) = word_at(text, offset) else {
            return Value::Null;
        };
        // 1) Scoped resolution in this file (params, locals, pattern and
        //    lambda bindings, top-level names) via the AST.
        if let Some((start, end)) = local_definition(text, offset) {
            return Value::json_object([("uri", s(&uri)), ("range", range(text, start, end))]);
        }
        // 1b) Enum variants (`Color::Red`) and schema fields (`p.name`)
        //     declared in this file.
        if let Some((start, end)) = member_definition(text, offset) {
            return Value::json_object([("uri", s(&uri)), ("range", range(text, start, end))]);
        }
        // 2) Same-file top-level declarations (also the fallback when the
        //    document does not parse).
        if let Some(d) = declarations(text).iter().find(|d| d.name == word) {
            return Value::json_object([
                ("uri", s(&uri)),
                ("range", range(text, d.name_start, d.name_end)),
            ]);
        }
        // 3) Imported modules (transitively), resolved relative to this
        //    file — the same way `compile_at` loads them.
        if let Some(path) = uri_to_path(&uri) {
            let mut visited = Vec::new();
            let member = member_target_at(text, offset);
            if let Some((file_uri, file_text, start, end)) =
                self.definition_in_imports(&path, text, &word, &mut visited, &member)
            {
                return Value::json_object([
                    ("uri", s(&file_uri)),
                    ("range", range(&file_text, start, end)),
                ]);
            }
        }
        Value::Null
    }

    fn definition_in_imports(
        &self,
        from_file: &Path,
        from_text: &str,
        word: &str,
        visited: &mut Vec<PathBuf>,
        member: &Option<MemberTarget>,
    ) -> Option<(String, String, usize, usize)> {
        for module in imports_of(from_text) {
            for path in module_candidates(from_file, &module) {
                if visited.contains(&path) {
                    continue;
                }
                visited.push(path.clone());
                let uri = uri_of(&path);
                let Some(text) = self
                    .docs
                    .get(&uri)
                    .cloned()
                    .or_else(|| std::fs::read_to_string(&path).ok())
                else {
                    continue;
                };
                if let Some(d) = declarations(&text).iter().find(|d| d.name == word) {
                    return Some((uri, text, d.name_start, d.name_end));
                }
                if let Some((start, end)) = match member {
                    Some(MemberTarget::Variant(en, var)) => {
                        find_enum_variant(&tokens_of(&text), en, var)
                    }
                    Some(MemberTarget::Field(ty, field)) => {
                        find_schema_field(&tokens_of(&text), ty, field)
                    }
                    None => None,
                } {
                    return Some((uri, text, start, end));
                }
                if let Some(found) = self.definition_in_imports(&path, &text, word, visited, member)
                {
                    return Some(found);
                }
            }
        }
        None
    }

    /// Hover detail for a top-level name defined in an imported
    /// module (transitively), mirroring `definition_in_imports`.
    fn hover_in_imports(
        &self,
        from_file: &Path,
        from_text: &str,
        word: &str,
        visited: &mut Vec<PathBuf>,
    ) -> Option<(String, Option<String>)> {
        for module in imports_of(from_text) {
            for path in module_candidates(from_file, &module) {
                if visited.contains(&path) {
                    continue;
                }
                visited.push(path.clone());
                let uri = uri_of(&path);
                let Some(text) = self
                    .docs
                    .get(&uri)
                    .cloned()
                    .or_else(|| std::fs::read_to_string(&path).ok())
                else {
                    continue;
                };
                if let Some(d) = declarations(&text).iter().find(|d| d.name == word) {
                    return Some((d.detail.clone(), d.doc.clone()));
                }
                if let Some(found) = self.hover_in_imports(&path, &text, word, visited) {
                    return Some(found);
                }
            }
        }
        None
    }

    fn document_symbols(&self, params: &Value) -> Value {
        let uri = get(params, "textDocument").and_then(|t| get_str(t, "uri"));
        let Some(text) = uri.and_then(|u| self.docs.get(u)) else {
            return arr(Vec::new());
        };
        let symbols: Vec<Value> = declarations(text)
            .iter()
            .map(|d| {
                Value::json_object([
                    ("name", s(&d.name)),
                    ("detail", s(&d.detail)),
                    ("kind", i(d.kind)),
                    ("range", range(text, d.start, d.end.max(d.name_end))),
                    ("selectionRange", range(text, d.name_start, d.name_end)),
                ])
            })
            .collect();
        arr(symbols)
    }

    fn completion(&self, params: &Value) -> Value {
        let Some((uri, text, offset)) = self.locate(params) else {
            return arr(Vec::new());
        };
        let mut items: Vec<Value> = Vec::new();

        if is_member_context(text, offset) {
            for (name, doc) in METHODS {
                items.push(item_with_doc(name, 2, doc, Some(doc)));
            }
            return arr(items);
        }

        for kw in KEYWORDS {
            items.push(item(kw, 14, "keyword"));
        }
        for kw in CONTEXTUAL {
            items.push(item(kw, 14, "keyword"));
        }
        for ty in TYPES {
            items.push(item(ty, 25, "type"));
        }
        for (name, doc) in BUILTIN_FUNCTIONS {
            if *name == "decode" || *name == "deserialize" {
                items.push(snippet(
                    name,
                    3,
                    doc,
                    &format!("{name}<${{1:Type}}>(${{2}})"),
                    Some(doc),
                ));
            } else {
                items.push(item_with_doc(name, 3, doc, Some(doc)));
            }
        }
        for h in self.surface(&uri).host.values() {
            items.push(item_with_doc(&h.name, 3, &h.signature(), h.doc.as_deref()));
        }
        let builtin_names: Vec<&str> = KEYWORDS
            .iter()
            .chain(CONTEXTUAL)
            .chain(TYPES)
            .copied()
            .chain(BUILTIN_FUNCTIONS.iter().map(|(n, _)| *n))
            .collect();
        let mut offered: Vec<String> = builtin_names.iter().map(|s| s.to_string()).collect();
        // Top-level declarations of this file, for signature + doc
        // details on completion items (locals keep the generic detail).
        let own_decls: HashMap<String, (String, Option<String>)> = declarations(text)
            .into_iter()
            .map(|d| (d.name, (d.detail, d.doc)))
            .collect();
        for (name, kind) in scan_names(text) {
            if !offered.contains(&name) {
                match own_decls.get(&name) {
                    Some((detail, doc)) => {
                        items.push(item_with_doc(&name, kind, detail, doc.as_deref()));
                    }
                    None => items.push(item(&name, kind, "declared in this file")),
                }
                offered.push(name);
            }
        }
        // Top-level names from imported modules (transitively — the same
        // modules go-to-definition walks), so `import script;` makes
        // `blur_me` & friends completable here.
        for (name, kind, module, detail, doc) in self.imported_decls(&uri, text) {
            if !offered.contains(&name) {
                let detail = if detail.trim().is_empty() {
                    format!("imported from `{module}`")
                } else {
                    format!("{detail} (imported from `{module}`)")
                };
                let doc = match &doc {
                    Some(d) => format!("{d}\n\nImported from `{module}`."),
                    None => format!("Imported from `{module}`."),
                };
                items.push(item_with_doc(&name, kind, &detail, Some(&doc)));
                offered.push(name);
            }
        }
        arr(items)
    }

    /// Every top-level declaration reachable through `import`s from the
    /// document at `uri`, as (name, completion kind, module, signature,
    /// doc comment) tuples in resolution order, duplicates removed.
    fn imported_decls(
        &self,
        uri: &str,
        text: &str,
    ) -> Vec<(String, i64, String, String, Option<String>)> {
        let mut out: Vec<(String, i64, String, String, Option<String>)> = Vec::new();
        let Some(path) = uri_to_path(uri) else {
            return out;
        };
        let mut visited = Vec::new();
        self.imported_decls_into(&path, text, &mut visited, &mut out);
        out
    }

    fn imported_decls_into(
        &self,
        from_file: &Path,
        from_text: &str,
        visited: &mut Vec<PathBuf>,
        out: &mut Vec<(String, i64, String, String, Option<String>)>,
    ) {
        for module in imports_of(from_text) {
            for path in module_candidates(from_file, &module) {
                if visited.contains(&path) {
                    continue;
                }
                visited.push(path.clone());
                let uri = uri_of(&path);
                let Some(text) = self
                    .docs
                    .get(&uri)
                    .cloned()
                    .or_else(|| std::fs::read_to_string(&path).ok())
                else {
                    continue;
                };
                for d in declarations(&text) {
                    // SymbolKind -> CompletionItemKind.
                    let kind = match d.kind {
                        12 => 3,  // function
                        13 => 6,  // variable
                        14 => 21, // constant
                        23 => 22, // struct
                        10 => 13, // enum
                        other => other,
                    };
                    if !out.iter().any(|(n, _, _, _, _)| *n == d.name) {
                        out.push((d.name, kind, module.clone(), d.detail, d.doc));
                    }
                }
                self.imported_decls_into(&path, &text, visited, out);
            }
        }
    }
}

/// Resolve the identifier at `offset` to a same-file declaration span
/// (name start/end) via the AST: parameters, locals, pattern bindings,
/// lambda parameters, and top-level names (seeded from `declarations`).
fn local_definition(text: &str, offset: usize) -> Option<(usize, usize)> {
    run_search(text, offset).found
}

/// Hover detail for a local/parameter binding at `offset` (its
/// declaration text, e.g. `count: int` or `let total: int`), plus the
/// doc comment attached to that declaration, if any.
fn local_hover(text: &str, offset: usize) -> (Option<String>, Option<String>) {
    let search = run_search(text, offset);
    (search.hover, search.hover_doc)
}

/// What a `Type::Variant` / `value.field` cursor is pointing at.
enum MemberTarget {
    /// (enum type name, variant name)
    Variant(String, String),
    /// (schema type name, field name)
    Field(String, String),
}

/// The member name under `offset` in context: the variant of
/// `Color::Red`, or the field of `p.name` where `p`'s declared type
/// is a schema name (from a `let` annotation or a parameter).
fn member_target_at(text: &str, offset: usize) -> Option<MemberTarget> {
    let tokens = tokens_of(text);
    let idx = tokens
        .iter()
        .position(|t| t.span.start <= offset && offset < t.span.end)?;
    let TokenKind::Ident(member) = &tokens[idx].kind else {
        return None;
    };
    if idx >= 2 && matches!(tokens[idx - 1].kind, TokenKind::ColonColon) {
        if let TokenKind::Ident(ty) = &tokens[idx - 2].kind {
            return Some(MemberTarget::Variant(ty.clone(), member.clone()));
        }
    }
    if idx >= 2 && matches!(tokens[idx - 1].kind, TokenKind::Dot) {
        if let TokenKind::Ident(target) = &tokens[idx - 2].kind {
            if let Some(ty) = declared_type_of(&tokens, target) {
                return Some(MemberTarget::Field(ty, member.clone()));
            }
        }
    }
    None
}

/// The plain type name a variable/parameter was annotated with,
/// found lexically (`let x: Person`, `fn f(p: Person)`, `|p: Person|`).
fn declared_type_of(tokens: &[Token], var: &str) -> Option<String> {
    for w in 0..tokens.len() {
        if matches!(tokens[w].kind, TokenKind::Let | TokenKind::Const)
            && matches!(tokens.get(w + 1).map(|t| &t.kind), Some(TokenKind::Ident(n)) if n == var)
            && matches!(tokens.get(w + 2).map(|t| &t.kind), Some(TokenKind::Colon))
        {
            if let Some(TokenKind::Ident(ty)) = tokens.get(w + 3).map(|t| &t.kind) {
                return Some(ty.clone());
            }
        }
    }
    for w in 1..tokens.len() {
        if matches!(&tokens[w].kind, TokenKind::Ident(n) if n == var)
            && matches!(
                tokens[w - 1].kind,
                TokenKind::LParen | TokenKind::Comma | TokenKind::Pipe
            )
            && matches!(tokens.get(w + 1).map(|t| &t.kind), Some(TokenKind::Colon))
        {
            if let Some(TokenKind::Ident(ty)) = tokens.get(w + 2).map(|t| &t.kind) {
                return Some(ty.clone());
            }
        }
    }
    None
}

fn find_enum_variant(tokens: &[Token], enum_name: &str, variant: &str) -> Option<(usize, usize)> {
    for i in 0..tokens.len() {
        if matches!(tokens[i].kind, TokenKind::Enum)
            && matches!(tokens.get(i + 1).map(|t| &t.kind), Some(TokenKind::Ident(n)) if n == enum_name)
        {
            let open =
                (i + 2..tokens.len()).find(|&j| matches!(tokens[j].kind, TokenKind::LBrace))?;
            let close = matching_brace(tokens, open)?;
            let mut depth = 0i32;
            for t in &tokens[open..=close] {
                match &t.kind {
                    TokenKind::LBrace => depth += 1,
                    TokenKind::RBrace => depth -= 1,
                    TokenKind::Ident(n) if depth == 1 && n == variant => {
                        return Some((t.span.start, t.span.end));
                    }
                    _ => {}
                }
            }
            return None;
        }
    }
    None
}

fn find_schema_field(tokens: &[Token], type_name: &str, field: &str) -> Option<(usize, usize)> {
    for i in 0..tokens.len() {
        if matches!(tokens[i].kind, TokenKind::Json)
            && matches!(tokens.get(i + 1).map(|t| &t.kind), Some(TokenKind::Ident(n)) if n == type_name)
            && matches!(tokens.get(i + 2).map(|t| &t.kind), Some(TokenKind::Eq))
        {
            let open =
                (i + 3..tokens.len()).find(|&j| matches!(tokens[j].kind, TokenKind::LBrace))?;
            let close = matching_brace(tokens, open)?;
            let mut depth = 0i32;
            for j in open..=close {
                match &tokens[j].kind {
                    TokenKind::LBrace => depth += 1,
                    TokenKind::RBrace => depth -= 1,
                    TokenKind::Ident(n)
                        if depth == 1
                            && n == field
                            && matches!(
                                tokens.get(j + 1).map(|t| &t.kind),
                                Some(TokenKind::Colon)
                            ) =>
                    {
                        return Some((tokens[j].span.start, tokens[j].span.end));
                    }
                    _ => {}
                }
            }
            return None;
        }
    }
    None
}

/// Same-file definition for an enum variant or schema field under
/// `offset` (see [`member_target_at`]).
fn member_definition(text: &str, offset: usize) -> Option<(usize, usize)> {
    let target = member_target_at(text, offset)?;
    let tokens = tokens_of(text);
    match &target {
        MemberTarget::Variant(en, var) => find_enum_variant(&tokens, en, var),
        MemberTarget::Field(ty, field) => find_schema_field(&tokens, ty, field),
    }
}

fn run_search(text: &str, offset: usize) -> DefSearch<'_> {
    // `tokens_of` yields an empty vec on lex errors; the parser requires
    // an `Eof`-terminated stream, so bail out to the textual fallbacks.
    let tokens = tokens_of(text);
    if !matches!(tokens.last().map(|t| &t.kind), Some(TokenKind::Eof)) {
        return DefSearch {
            text,
            target: offset,
            scopes: vec![HashMap::new()],
            found: None,
            hover: None,
            hover_doc: None,
        };
    }
    let Ok(program) = Parser::new(tokens).parse_program() else {
        return DefSearch {
            text,
            target: offset,
            scopes: vec![HashMap::new()],
            found: None,
            hover: None,
            hover_doc: None,
        };
    };
    let root: HashMap<String, (usize, usize, String, Option<String>)> = declarations(text)
        .iter()
        .map(|d| {
            (
                d.name.clone(),
                (d.name_start, d.name_end, d.detail.clone(), d.doc.clone()),
            )
        })
        .collect();
    let mut search = DefSearch {
        text,
        target: offset,
        scopes: vec![root],
        found: None,
        hover: None,
        hover_doc: None,
    };
    search.visit_stmts(&program.items);
    search
}

struct DefSearch<'a> {
    text: &'a str,
    target: usize,
    /// Scopes mapping names to (name span, hover detail, doc comment).
    scopes: Vec<HashMap<String, (usize, usize, String, Option<String>)>>,
    found: Option<(usize, usize)>,
    hover: Option<String>,
    hover_doc: Option<String>,
}

impl DefSearch<'_> {
    fn contains(&self, start: usize, end: usize) -> bool {
        start <= self.target && self.target < end
    }

    fn lookup(&self, name: &str) -> Option<(usize, usize, String, Option<String>)> {
        self.scopes.iter().rev().find_map(|s| s.get(name).cloned())
    }

    fn bind(&mut self, name: &str, span: (usize, usize), detail: String) {
        self.bind_doc(name, span, detail, None);
    }

    fn bind_doc(&mut self, name: &str, span: (usize, usize), detail: String, doc: Option<String>) {
        if let Some(scope) = self.scopes.last_mut() {
            scope.insert(name.to_string(), (span.0, span.1, detail, doc));
        }
    }

    fn param_detail(&self, name_start: usize, ty_end: usize) -> String {
        self.text
            .get(name_start..ty_end)
            .unwrap_or_default()
            .trim()
            .to_string()
    }

    fn visit_stmts(&mut self, stmts: &[Stmt]) {
        for stmt in stmts {
            if self.found.is_some() {
                return;
            }
            self.visit_stmt(stmt);
        }
    }

    fn visit_block(&mut self, block: &Block) {
        self.scopes.push(HashMap::new());
        self.visit_stmts(&block.stmts);
        self.scopes.pop();
    }

    fn visit_stmt(&mut self, stmt: &Stmt) {
        match &stmt.kind {
            StmtKind::Var(v) => {
                self.visit_expr(&v.init);
                let names = v.names();
                let detail_end =
                    v.ty.as_ref()
                        .map(|t| t.span.end)
                        .unwrap_or(names[0].span.end);
                let detail = self
                    .text
                    .get(stmt.span.start..detail_end)
                    .unwrap_or_default()
                    .trim()
                    .to_string();
                let doc = doc_comment_before(self.text, stmt.span.start);
                if self.found.is_none() {
                    for name in &names {
                        if self.contains(name.span.start, name.span.end) {
                            self.found = Some((name.span.start, name.span.end));
                            self.hover = Some(detail.clone());
                            self.hover_doc = doc.clone();
                            return;
                        }
                    }
                }
                for name in names {
                    if name.name != "_" {
                        self.bind_doc(
                            &name.name,
                            (name.span.start, name.span.end),
                            detail.clone(),
                            doc.clone(),
                        );
                    }
                }
            }
            StmtKind::Fn(f) => {
                if self.contains(f.name.span.start, f.name.span.end) {
                    self.found = Some((f.name.span.start, f.name.span.end));
                    if let Some((_, _, detail, doc)) = self.lookup(&f.name.name) {
                        self.hover = Some(detail);
                        self.hover_doc = doc;
                    }
                    return;
                }
                self.scopes.push(HashMap::new());
                for p in &f.params {
                    let detail = self.param_detail(p.name.span.start, p.ty.span.end);
                    if self.contains(p.name.span.start, p.name.span.end) {
                        self.found = Some((p.name.span.start, p.name.span.end));
                        self.hover = Some(detail);
                        return;
                    }
                    self.bind(&p.name.name, (p.name.span.start, p.name.span.end), detail);
                }
                self.visit_block(&f.body);
                self.scopes.pop();
            }
            StmtKind::Return(Some(e)) => self.visit_expr(e),
            StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => {}
            StmtKind::If(i) => self.visit_if(i),
            StmtKind::While { cond, body } => {
                self.visit_expr(cond);
                self.visit_block(body);
            }
            StmtKind::For { var, range, body } => {
                self.visit_expr(&range.start);
                self.visit_expr(&range.end);
                self.scopes.push(HashMap::new());
                if self.contains(var.span.start, var.span.end) {
                    self.found = Some((var.span.start, var.span.end));
                    self.hover = Some(var.name.clone());
                    return;
                }
                self.bind(&var.name, (var.span.start, var.span.end), var.name.clone());
                self.visit_block(body);
                self.scopes.pop();
            }
            StmtKind::ForEach { vars, iter, body } => {
                self.visit_expr(iter);
                self.scopes.push(HashMap::new());
                for var in vars {
                    if self.contains(var.span.start, var.span.end) {
                        self.found = Some((var.span.start, var.span.end));
                        self.hover = Some(var.name.clone());
                        return;
                    }
                    self.bind(&var.name, (var.span.start, var.span.end), var.name.clone());
                }
                self.visit_block(body);
                self.scopes.pop();
            }
            StmtKind::Match { scrutinee, arms } => {
                self.visit_expr(scrutinee);
                self.visit_arms(arms);
            }
            StmtKind::Block(b) => self.visit_block(b),
            StmtKind::Expr(e) | StmtKind::TailExpr(e) => self.visit_expr(e),
            StmtKind::Js(j) => {
                let detail = format!("@js {}(..)", j.name.name);
                let doc = doc_comment_before(self.text, stmt.span.start);
                if self.contains(j.name.span.start, j.name.span.end) {
                    self.found = Some((j.name.span.start, j.name.span.end));
                    self.hover = Some(detail);
                    self.hover_doc = doc;
                    return;
                }
                self.scopes.push(HashMap::new());
                for p in &j.params {
                    let pdetail = self.param_detail(p.name.span.start, p.ty.span.end);
                    if self.contains(p.name.span.start, p.name.span.end) {
                        self.found = Some((p.name.span.start, p.name.span.end));
                        self.hover = Some(pdetail);
                        return;
                    }
                    self.bind(&p.name.name, (p.name.span.start, p.name.span.end), pdetail);
                }
                self.scopes.pop();
                self.bind_doc(
                    &j.name.name,
                    (j.name.span.start, j.name.span.end),
                    detail,
                    doc,
                );
            }
            StmtKind::Object(_)
            | StmtKind::Enum(_)
            | StmtKind::Import(_)
            | StmtKind::ImportSelective { .. } => {}
        }
    }

    fn visit_if(&mut self, i: &IfStmt) {
        match &i.cond {
            IfCond::Expr(c) => {
                self.visit_expr(c);
                self.visit_block(&i.then_block);
            }
            IfCond::Let { pattern, value } => {
                self.visit_expr(value);
                self.scopes.push(HashMap::new());
                self.collect_if_pattern(pattern);
                self.visit_block(&i.then_block);
                self.scopes.pop();
            }
        }
        match &i.else_branch {
            Some(boxed) => match &**boxed {
                ElseBranch::Block(b) => self.visit_block(b),
                ElseBranch::If(inner) => self.visit_if(inner),
            },
            None => {}
        }
    }

    fn visit_arms(&mut self, arms: &[MatchArm]) {
        for arm in arms {
            if self.found.is_some() {
                return;
            }
            self.scopes.push(HashMap::new());
            self.collect_pattern(&arm.pattern);
            match &arm.body {
                ArmBody::Block(b) => self.visit_block(b),
                ArmBody::Expr(e) => self.visit_expr(e),
            }
            self.scopes.pop();
        }
    }

    /// Bindings from an `if let` pattern (`Pattern`, distinct from
    /// match-arm `Pat`): every variant carries at most one identifier.
    fn collect_if_pattern(&mut self, pat: &Pattern) {
        let id = match pat {
            Pattern::Binding(id) | Pattern::Some(id) | Pattern::Ok(id) | Pattern::Err(id) => id,
            Pattern::None => return,
        };
        if self.found.is_none() && self.contains(id.span.start, id.span.end) {
            self.found = Some((id.span.start, id.span.end));
            self.hover = Some(id.name.clone());
        }
        self.bind(&id.name, (id.span.start, id.span.end), id.name.clone());
    }

    fn collect_pattern(&mut self, pat: &Pat) {
        match &pat.kind {
            PatKind::Ident(name) => {
                if self.found.is_none() && self.contains(pat.span.start, pat.span.end) {
                    self.found = Some((pat.span.start, pat.span.end));
                    self.hover = Some(name.clone());
                }
                self.bind(name, (pat.span.start, pat.span.end), name.clone());
            }
            PatKind::Some(inner) | PatKind::Ok(inner) | PatKind::Err(inner) => {
                self.collect_pattern(inner)
            }
            PatKind::Or(alts) => {
                for alt in alts {
                    self.collect_pattern(alt);
                }
            }
            _ => {}
        }
    }

    fn visit_expr(&mut self, e: &Expr) {
        if self.found.is_some() {
            return;
        }
        match &e.kind {
            ExprKind::Ident(name) => {
                if self.contains(e.span.start, e.span.end) {
                    if let Some((start, end, detail, doc)) = self.lookup(name) {
                        self.found = Some((start, end));
                        self.hover = Some(detail);
                        self.hover_doc = doc;
                    }
                }
            }
            ExprKind::Lambda { params, body } => {
                for p in params {
                    if self.contains(p.name.span.start, p.name.span.end) {
                        self.found = Some((p.name.span.start, p.name.span.end));
                        let ty_end = p.ty.as_ref().map(|t| t.span.end).unwrap_or(p.name.span.end);
                        self.hover = Some(self.param_detail(p.name.span.start, ty_end));
                        return;
                    }
                }
                self.scopes.push(HashMap::new());
                for p in params {
                    let ty_end = p.ty.as_ref().map(|t| t.span.end).unwrap_or(p.name.span.end);
                    let detail = self.param_detail(p.name.span.start, ty_end);
                    self.bind(&p.name.name, (p.name.span.start, p.name.span.end), detail);
                }
                match body {
                    LambdaBody::Expr(inner) => self.visit_expr(inner),
                    LambdaBody::Block(b) => self.visit_block(b),
                }
                self.scopes.pop();
            }
            // Labels are not variable references; visit only the value.
            ExprKind::NamedArg { expr, .. } => self.visit_expr(expr),
            ExprKind::Call { callee, args } => {
                self.visit_expr(callee);
                for a in args {
                    self.visit_expr(a);
                }
            }
            // Field names are not variable references.
            ExprKind::Field { target, .. } => self.visit_expr(target),
            ExprKind::Index { target, index } => {
                self.visit_expr(target);
                self.visit_expr(index);
            }
            ExprKind::Binary { lhs, rhs, .. } => {
                self.visit_expr(lhs);
                self.visit_expr(rhs);
            }
            ExprKind::Unary { expr, .. } => self.visit_expr(expr),
            ExprKind::Ternary {
                cond,
                then,
                otherwise,
            } => {
                self.visit_expr(cond);
                self.visit_expr(then);
                self.visit_expr(otherwise);
            }
            ExprKind::Assign { target, value, .. } => {
                self.visit_expr(target);
                self.visit_expr(value);
            }
            ExprKind::Array(items) | ExprKind::Tuple(items) => {
                for item in items {
                    self.visit_expr(item);
                }
            }
            ExprKind::Object(fields) => {
                for f in fields {
                    match f {
                        ObjectField::Field { value, .. } => self.visit_expr(value),
                        ObjectField::Spread(base) => self.visit_expr(base),
                    }
                }
            }
            ExprKind::Template(pieces) => {
                for piece in pieces {
                    if let TemplatePiece::Expr(inner) = piece {
                        self.visit_expr(inner);
                    }
                }
            }
            ExprKind::Match { scrutinee, arms } => {
                self.visit_expr(scrutinee);
                self.visit_arms(arms);
            }
            ExprKind::If(i) => self.visit_if(i),
            ExprKind::Decode { arg, .. } => self.visit_expr(arg),
            ExprKind::Question(inner) => self.visit_expr(inner),
            _ => {}
        }
    }
}

/// Import module names (`a`, `a::b`, …) in source order, token-scanned
/// so it also works on unparseable documents.
fn imports_of(text: &str) -> Vec<String> {
    let tokens = tokens_of(text);
    let mut out = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        if tokens[i].kind != TokenKind::Import {
            i += 1;
            continue;
        }
        i += 1;
        let mut name = String::new();
        loop {
            match tokens.get(i).map(|t| &t.kind) {
                Some(TokenKind::Ident(n)) => {
                    if !name.is_empty() {
                        name.push_str("::");
                    }
                    name.push_str(n);
                    i += 1;
                }
                Some(TokenKind::ColonColon) => i += 1,
                _ => break,
            }
        }
        if !name.is_empty() {
            out.push(name);
        }
    }
    out
}

fn module_path(from_file: &Path, module: &str) -> PathBuf {
    let mut p = from_file.parent().unwrap_or(Path::new("")).to_path_buf();
    for part in module.split("::") {
        p.push(part);
    }
    p.set_extension("ntek");
    p
}

/// Where an import may live, in resolution order: next to the importing
/// file first, then the per-user global module directory (mirrors the
/// engine's disk loader).
fn module_candidates(from_file: &Path, module: &str) -> Vec<PathBuf> {
    let mut out = vec![module_path(from_file, module)];
    if let Some(global) = ntek::engine::global_module_dir() {
        let mut p = global;
        for part in module.split("::") {
            p.push(part);
        }
        p.set_extension("ntek");
        if !out.contains(&p) {
            out.push(p);
        }
    }
    out
}

fn uri_of(path: &Path) -> String {
    let s = path.to_string_lossy().replace('\\', "/");
    if s.starts_with('/') {
        format!("file://{s}")
    } else {
        format!("file:///{s}")
    }
}

fn initialize_result() -> Value {
    Value::json_object([
        (
            "capabilities",
            Value::json_object([
                ("textDocumentSync", i(1)), // full document sync
                ("hoverProvider", Value::Bool(true)),
                ("definitionProvider", Value::Bool(true)),
                ("documentFormattingProvider", Value::Bool(true)),
                ("documentSymbolProvider", Value::Bool(true)),
                (
                    "completionProvider",
                    Value::json_object([("triggerCharacters", arr(vec![s(".")]))]),
                ),
            ]),
        ),
        (
            "serverInfo",
            Value::json_object([
                ("name", s("ntek-lsp")),
                ("version", s(env!("CARGO_PKG_VERSION"))),
            ]),
        ),
    ])
}

fn item(label: &str, kind: i64, detail: &str) -> Value {
    Value::json_object([
        ("label", s(label)),
        ("kind", i(kind)),
        ("detail", s(detail)),
    ])
}

/// A completion item with an LSP `documentation` field (markdown), so
/// editors render the doc text in the completion side-pane.
fn item_with_doc(label: &str, kind: i64, detail: &str, doc: Option<&str>) -> Value {
    let mut pairs: Vec<(String, Value)> = vec![
        ("label".to_string(), s(label)),
        ("kind".to_string(), i(kind)),
        ("detail".to_string(), s(detail)),
    ];
    if let Some(doc) = doc.map(str::trim).filter(|d| !d.is_empty()) {
        pairs.push((
            "documentation".to_string(),
            Value::json_object([("kind", s("markdown")), ("value", s(doc))]),
        ));
    }
    Value::json_object(pairs)
}

fn snippet(label: &str, kind: i64, detail: &str, insert: &str, doc: Option<&str>) -> Value {
    let mut pairs: Vec<(String, Value)> = vec![
        ("label".to_string(), s(label)),
        ("kind".to_string(), i(kind)),
        ("detail".to_string(), s(detail)),
        ("insertText".to_string(), s(insert)),
        ("insertTextFormat".to_string(), i(2)),
    ];
    if let Some(doc) = doc.map(str::trim).filter(|d| !d.is_empty()) {
        pairs.push((
            "documentation".to_string(),
            Value::json_object([("kind", s("markdown")), ("value", s(doc))]),
        ));
    }
    Value::json_object(pairs)
}

#[cfg(test)]
mod tests {
    use super::Server;

    fn temp_config_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "ntek-lsp-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn file_uri(path: &std::path::Path) -> String {
        format!("file:///{}", path.to_string_lossy().replace('\\', "/"))
    }

    #[test]
    fn selective_and_qualified_imports_have_no_diagnostics() {
        let dir = temp_config_dir("selective");
        std::fs::write(
            dir.join("color.ntek"),
            "const c: json = { red: 1 };\nfn shade(): str { return \"dark\"; }\n",
        )
        .unwrap();
        let main = dir.join("main.ntek");
        let text = "import color;\nimport color::{c};\nprint(color::c);\nprint(c);\nprint(color::shade());\n";
        std::fs::write(&main, text).unwrap();
        let server = Server::new();
        let diags = server.diagnostics_for(&file_uri(&main), text);
        assert!(diags.is_empty(), "{diags:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn qualified_type_and_enum_imports_have_no_diagnostics() {
        let dir = temp_config_dir("qtypes");
        std::fs::write(
            dir.join("shapes.ntek"),
            "json Point = { x: int, y: int };\nenum Op { Add, Sub }\n",
        )
        .unwrap();
        let main = dir.join("main.ntek");
        let text = "import shapes;\nlet p: shapes::Point = { x: 1, y: 2 };\nlet o = shapes::Op::Add;\nmatch o { shapes::Op::Add => print(\"{}\", p.x), shapes::Op::Sub => print(\"sub\") }\n";
        std::fs::write(&main, text).unwrap();
        let server = Server::new();
        let diags = server.diagnostics_for(&file_uri(&main), text);
        assert!(diags.is_empty(), "{diags:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn implicit_return_has_no_diagnostics() {
        let server = Server::new();
        let text = "fn f(): int { 1 + 2 }\nfn g(flag: bool): result<bool, str> { if flag { return ok(true); } ok(false) }\n";
        let diags = server.diagnostics_for("file:///nowhere/main.ntek", text);
        assert!(diags.is_empty(), "{diags:?}");
    }
}
