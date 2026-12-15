//! Language-server logic for ntek. It does no I/O, so it is easy to test:
//! the `ntek-lsp` binary frames JSON-RPC over stdio and feeds every message to
//! [`Server::handle`], which returns the messages to send back.
//!
//! Features
//! - diagnostics: lex, parse and type errors (with ranges)
//! - hover and go-to-definition for top-level `fn` / `json` / `let` / `const`
//! - document symbols (outline)
//! - completion: keywords, types, built-ins, names declared in the file, and
//!   the json / vec methods after a `.`
//!
//! The editor does not know your app's host functions. Declare them through
//! `initializationOptions`:
//! `{"hostFunctions": [{"name": "send", "params": ["str", "json"], "ret": "bool"}]}`

use std::collections::{BTreeMap, HashMap};

use crate::check::resolve_type;
use crate::engine::Engine;
use crate::format::format_source;
use crate::lexer::Lexer;
use crate::parser::Parser;
use crate::token::{Token, TokenKind};
use crate::types::Type;
use crate::value::Value;

const KEYWORDS: &[&str] = &[
    "let", "const", "fn", "return", "if", "else", "for", "in", "while", "json", "true", "false",
    "match", "enum", "import",
];
const CONTEXTUAL: &[&str] = &["some", "ok", "err", "none", "null"];
const TYPES: &[&str] = &[
    "int", "float", "bool", "str", "void", "json", "vec", "option", "result",
];

const BUILTIN_FUNCTIONS: &[(&str, &str)] = &[
    (
        "print",
        "`print(\"text {x} {}\", value)` prints a line. `{x}` / `{user.name}` embed variables, `{}` takes the next argument, `{{` and `}}` are literal braces. `print(value)` prints any single value as is.",
    ),
    (
        "format",
        "`format(\"text {x} {}\", value): str` builds a string like `print` but returns it.",
    ),
    (
        "typeof",
        "`typeof(value)` the type of a value; compare it with `int`, `float`, `bool`, `str`.",
    ),
    (
        "int",
        "`int(number): int` converts a float to an int (truncates).",
    ),
    (
        "float",
        "`float(number): float` converts an int to a float.",
    ),
    ("serialize", "`serialize(value): str` compact JSON text."),
    (
        "serialize_pretty",
        "`serialize_pretty(value): str` indented JSON text.",
    ),
    (
        "json_parse",
        "`json_parse(text): result<json, str>` parses JSON text into a json value.",
    ),
    ("str", "`str(value): str` converts any value to text."),
    ("abs", "`abs(n)` absolute value (int stays int)."),
    ("min", "`min(a, b)` the smaller number."),
    ("max", "`max(a, b)` the larger number."),
    ("floor", "`floor(x): int`"),
    ("ceil", "`ceil(x): int`"),
    ("round", "`round(x): int` halves round away from zero."),
    ("sqrt", "`sqrt(x): float`"),
    ("pow", "`pow(base, exp): float`"),
    (
        "decode",
        "`decode<T>(json): result<T, str>` checks a json value against a type or schema.",
    ),
    (
        "deserialize",
        "`deserialize<T>(text): result<T, str>` parses JSON text into a typed value.",
    ),
];

const METHODS: &[(&str, &str)] = &[
    (
        "len",
        "`len(): int` characters of a str, items of a vec or json array, keys of a json object.",
    ),
    ("is_empty", "`is_empty(): bool`"),
    ("push", "`push(value)` appends to a vec or json array."),
    (
        "pop",
        "`pop(): option<T>` removes and returns the last item.",
    ),
    (
        "insert",
        "`insert(index: int, value)` inserts before `index`.",
    ),
    (
        "remove",
        "`remove(index: int): T` on a vec; `remove(key: str): option<json>` on a json object.",
    ),
    ("reverse", "`reverse()` reverses a vec in place."),
    (
        "sort",
        "`sort()` sorts a vec of numbers or strings in place.",
    ),
    (
        "extend",
        "`extend(other: vec<T>)` appends all items of another vec.",
    ),
    ("clear", "`clear()` removes all items."),
    (
        "contains",
        "`contains(x): bool` for a vec item or a substring.",
    ),
    ("index_of", "`index_of(x): option<int>`"),
    ("first", "`first(): option<T>`"),
    ("last", "`last(): option<T>`"),
    (
        "get",
        "`get(key or index): option<..>` safe lookup that never fails.",
    ),
    (
        "slice",
        "`slice(start: int, end: int)` a sub-vec or substring; indexes are clamped.",
    ),
    ("join", "`join(sep: str): str` joins the items of a vec."),
    (
        "keys",
        "`keys(): vec<str>` the keys of a json object (sorted).",
    ),
    (
        "values",
        "`values(): vec<json>` the values of a json object.",
    ),
    (
        "has",
        "`has(key: str): bool` whether a json object has the key.",
    ),
    ("as_int", "`as_int(): option<int>`"),
    ("as_float", "`as_float(): option<float>` (accepts ints)"),
    ("as_str", "`as_str(): option<str>`"),
    ("as_bool", "`as_bool(): option<bool>`"),
    ("as_vec", "`as_vec(): option<vec<json>>`"),
    ("is_null", "`is_null(): bool`"),
    ("to_upper", "`to_upper(): str`"),
    ("to_lower", "`to_lower(): str`"),
    ("trim", "`trim(): str` removes whitespace at both ends."),
    ("trim_start", "`trim_start(): str`"),
    ("trim_end", "`trim_end(): str`"),
    ("starts_with", "`starts_with(prefix: str): bool`"),
    ("ends_with", "`ends_with(suffix: str): bool`"),
    (
        "find",
        "`find(text: str): option<int>` character index of the first match.",
    ),
    (
        "replace",
        "`replace(from: str, to: str): str` replaces every match.",
    ),
    ("split", "`split(sep: str): vec<str>`"),
    ("chars", "`chars(): vec<str>` one string per character."),
    ("repeat", "`repeat(n: int): str`"),
    ("to_int", "`to_int(): option<int>` parses a str."),
    ("to_float", "`to_float(): option<float>` parses a str."),
];

// ---- JSON helpers ------------------------------------------------------------

fn s(text: &str) -> Value {
    Value::Str(text.to_string())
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
        let kind = match &tokens[idx].kind {
            TokenKind::Fn => 12,
            TokenKind::Enum => 10,
            TokenKind::Let => 13,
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
        });
    }
    out
}

/// Every name introduced anywhere in the file (for completion).
fn scan_names(text: &str) -> BTreeMap<String, i64> {
    let tokens = tokens_of(text);
    let mut map = BTreeMap::new();
    for w in 0..tokens.len() {
        let next = tokens.get(w + 1).map(|t| &t.kind);
        match (&tokens[w].kind, next) {
            (TokenKind::Let, Some(TokenKind::Ident(n))) => {
                map.insert(n.clone(), 6);
            }
            (TokenKind::Const, Some(TokenKind::Ident(n))) => {
                map.insert(n.clone(), 21);
            }
            (TokenKind::Fn, Some(TokenKind::Ident(n))) => {
                map.insert(n.clone(), 3);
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

fn parse_type_str(src: &str) -> Option<Type> {
    let tokens = Lexer::new(src).tokenize().ok()?;
    let te = Parser::new(tokens).parse_type().ok()?;
    resolve_type(&te, &crate::check::TypeInfo::default()).ok()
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

struct HostDecl {
    name: String,
    params: Vec<Type>,
    ret: Type,
}

impl HostDecl {
    fn signature(&self) -> String {
        let params: Vec<String> = self.params.iter().map(|t| t.to_string()).collect();
        format!("fn {}({}): {}", self.name, params.join(", "), self.ret)
    }
}

#[derive(Default)]
pub struct Server {
    docs: HashMap<String, String>,
    host: Vec<HostDecl>,
    shutdown: bool,
    exit: bool,
}

impl Server {
    pub fn new() -> Self {
        Self::default()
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
        let list = get(params, "initializationOptions").and_then(|o| get(o, "hostFunctions"));
        let Some(Value::Vec(items)) = list else {
            return;
        };
        for item in items {
            let Some(name) = get_str(item, "name") else {
                continue;
            };
            let param_types: Vec<Type> = match get(item, "params") {
                Some(Value::Vec(ps)) => ps
                    .iter()
                    .map(|p| match p {
                        Value::Str(t) => parse_type_str(t).unwrap_or(Type::Json),
                        _ => Type::Json,
                    })
                    .collect(),
                _ => Vec::new(),
            };
            let ret = get_str(item, "ret")
                .and_then(parse_type_str)
                .unwrap_or(Type::Void);
            self.host.push(HostDecl {
                name: name.to_string(),
                params: param_types,
                ret,
            });
        }
    }

    fn engine(&self) -> Engine {
        let mut engine = Engine::new();
        for h in &self.host {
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
    pub fn diagnostics_for(&self, uri: &str, text: &str) -> Vec<Value> {
        let engine = self.engine();
        let result = match uri_to_path(uri) {
            Some(path) => engine.compile_at(text, &path),
            None => engine.compile(text),
        };
        match result {
            Ok(_) => Vec::new(),
            Err(e) if e.module.is_some() => {
                // The error is in an imported file: show it on the first line.
                let module = e.module.as_ref().map(|m| m.0.clone()).unwrap_or_default();
                let at = e
                    .span
                    .map(|s| format!(" at {}:{}", s.line, s.col))
                    .unwrap_or_default();
                let end = text.chars().next().map(|c| c.len_utf8()).unwrap_or(0);
                vec![Value::json_object([
                    ("range", range(text, 0, end)),
                    ("severity", i(1)),
                    ("source", s("ntek")),
                    ("code", s(e.kind.label())),
                    (
                        "message",
                        s(&format!("in module `{module}`{at}: {}", e.message)),
                    ),
                ])]
            }
            Err(e) => {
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
                vec![Value::json_object([
                    ("range", range(text, start, end)),
                    ("severity", i(1)),
                    ("source", s("ntek")),
                    ("code", s(e.kind.label())),
                    ("message", s(&e.message)),
                ])]
            }
        }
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
    /// formatter is token-based; see `crate::format`). Unparseable or
    /// already-formatted documents produce no edits.
    fn formatting(&self, params: &Value) -> Value {
        let Some(uri) = get(params, "textDocument").and_then(|d| get_str(d, "uri")) else {
            return Value::Null;
        };
        let Some(text) = self.docs.get(uri) else {
            return Value::Null;
        };
        let Ok(formatted) = format_source(text) else {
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
        let Some((_, text, offset)) = self.locate(params) else {
            return Value::Null;
        };
        let Some((word, start, end)) = word_at(text, offset) else {
            return Value::Null;
        };

        let mut blocks: Vec<String> = Vec::new();
        if let Some(d) = declarations(text).iter().find(|d| d.name == word) {
            blocks.push(code_block(&d.detail));
        } else if let Some(h) = self.host.iter().find(|h| h.name == word) {
            blocks.push(code_block(&h.signature()));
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
        match declarations(text).iter().find(|d| d.name == word) {
            Some(d) => Value::json_object([
                ("uri", s(&uri)),
                ("range", range(text, d.name_start, d.name_end)),
            ]),
            None => Value::Null,
        }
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
        let Some((_, text, offset)) = self.locate(params) else {
            return arr(Vec::new());
        };
        let mut items: Vec<Value> = Vec::new();

        if is_member_context(text, offset) {
            for (name, doc) in METHODS {
                items.push(item(name, 2, doc));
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
                ));
            } else {
                items.push(item(name, 3, doc));
            }
        }
        for h in &self.host {
            items.push(item(&h.name, 3, &h.signature()));
        }
        let builtin_names: Vec<&str> = KEYWORDS
            .iter()
            .chain(CONTEXTUAL)
            .chain(TYPES)
            .copied()
            .chain(BUILTIN_FUNCTIONS.iter().map(|(n, _)| *n))
            .collect();
        for (name, kind) in scan_names(text) {
            if !builtin_names.contains(&name.as_str()) {
                items.push(item(&name, kind, "declared in this file"));
            }
        }
        arr(items)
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

fn snippet(label: &str, kind: i64, detail: &str, insert: &str) -> Value {
    Value::json_object([
        ("label", s(label)),
        ("kind", i(kind)),
        ("detail", s(detail)),
        ("insertText", s(insert)),
        ("insertTextFormat", i(2)),
    ])
}
