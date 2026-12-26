use ntek::Value;
use ntek::json;
use ntek_lsp::{Server, offset_to_position, position_to_offset};

fn msg(text: &str) -> Value {
    json::parse(text).expect("test message must be valid JSON")
}

/// Navigate `a.b.0.c` through objects and arrays.
fn at<'v>(v: &'v Value, path: &str) -> &'v Value {
    let mut cur = v;
    for seg in path.split('.') {
        cur = match cur {
            Value::Object(o) => o
                .fields
                .get(seg)
                .unwrap_or_else(|| panic!("no `{seg}` in {path}")),
            Value::Vec(items) => &items[seg.parse::<usize>().expect("array index")],
            other => panic!("cannot descend into {other:?} at `{seg}`"),
        };
    }
    cur
}

fn text_of(v: &Value) -> &str {
    match v {
        Value::Str(s) => s,
        other => panic!("expected a string, got {other:?}"),
    }
}

fn int_of(v: &Value) -> i64 {
    match v {
        Value::Int(n) => *n,
        other => panic!("expected an int, got {other:?}"),
    }
}

fn open(server: &mut Server, uri: &str, text: &str) -> Vec<Value> {
    let params = Value::json_object([(
        "textDocument",
        Value::json_object([
            ("uri", Value::Str(uri.into())),
            ("languageId", Value::Str("ntek".into())),
            ("version", Value::Int(1)),
            ("text", Value::Str(text.into())),
        ]),
    )]);
    server.handle(&Value::json_object([
        ("jsonrpc", Value::Str("2.0".into())),
        ("method", Value::Str("textDocument/didOpen".into())),
        ("params", params),
    ]))
}

fn request(server: &mut Server, id: i64, method: &str, params: Value) -> Value {
    let out = server.handle(&Value::json_object([
        ("jsonrpc", Value::Str("2.0".into())),
        ("id", Value::Int(id)),
        ("method", Value::Str(method.into())),
        ("params", params),
    ]));
    assert_eq!(out.len(), 1, "{method} must produce exactly one reply");
    out.into_iter().next().unwrap()
}

fn doc_pos(uri: &str, line: i64, character: i64) -> Value {
    Value::json_object([
        (
            "textDocument",
            Value::json_object([("uri", Value::Str(uri.into()))]),
        ),
        (
            "position",
            Value::json_object([
                ("line", Value::Int(line)),
                ("character", Value::Int(character)),
            ]),
        ),
    ])
}

const URI: &str = "file:///test.ntek";

/// First `name[.exe]` on PATH, if any.
fn find_on_path(name: &str) -> Option<std::path::PathBuf> {
    let exe = if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    };
    std::env::var_os("PATH")?
        .to_string_lossy()
        .split(if cfg!(windows) { ';' } else { ':' })
        .map(|dir| std::path::Path::new(dir).join(&exe))
        .find(|candidate| candidate.is_file())
}

#[test]
fn initialize_advertises_capabilities() {
    let mut server = Server::new();
    let reply = request(&mut server, 1, "initialize", msg(r#"{"capabilities":{}}"#));
    assert_eq!(at(&reply, "id"), &Value::Int(1));
    assert_eq!(
        at(&reply, "result.capabilities.hoverProvider"),
        &Value::Bool(true)
    );
    assert_eq!(
        at(&reply, "result.capabilities.documentFormattingProvider"),
        &Value::Bool(true)
    );
    assert_eq!(
        at(&reply, "result.capabilities.textDocumentSync"),
        &Value::Int(1)
    );
    assert_eq!(text_of(at(&reply, "result.serverInfo.name")), "ntek-lsp");
}

#[test]
fn a_type_error_is_reported_with_an_exact_range() {
    let mut server = Server::new();
    let out = open(&mut server, URI, "let a: int = \"x\";\n");
    assert_eq!(out.len(), 1);
    assert_eq!(
        text_of(at(&out[0], "method")),
        "textDocument/publishDiagnostics"
    );
    let d = at(&out[0], "params.diagnostics.0");
    assert_eq!(int_of(at(d, "severity")), 1);
    assert_eq!(text_of(at(d, "source")), "ntek");
    assert!(text_of(at(d, "message")).contains("expected `int`, found `str`"));
    assert_eq!(int_of(at(d, "range.start.line")), 0);
    assert_eq!(int_of(at(d, "range.start.character")), 13);
    assert_eq!(int_of(at(d, "range.end.character")), 16);
}

#[test]
fn parse_and_lex_errors_are_reported_too() {
    let mut server = Server::new();
    let out = open(&mut server, URI, "let = 1;");
    let d = at(&out[0], "params.diagnostics.0");
    assert_eq!(text_of(at(d, "code")), "parse error");
    assert_eq!(int_of(at(d, "range.start.character")), 4);

    let out = open(&mut server, URI, "let s: str = \"abc");
    let d = at(&out[0], "params.diagnostics.0");
    assert_eq!(text_of(at(d, "code")), "lex error");
}

#[test]
fn a_valid_file_has_no_diagnostics_and_edits_refresh_them() {
    let mut server = Server::new();
    let out = open(&mut server, URI, "let a: int = \"x\";");
    assert!(matches!(at(&out[0], "params.diagnostics"), Value::Vec(v) if v.len() == 1));

    let change = msg(
        r#"{"jsonrpc":"2.0","method":"textDocument/didChange","params":{
            "textDocument":{"uri":"file:///test.ntek","version":2},
            "contentChanges":[{"text":"let a: int = 1;"}]}}"#,
    );
    let out = server.handle(&change);
    assert_eq!(out.len(), 1);
    assert!(matches!(at(&out[0], "params.diagnostics"), Value::Vec(v) if v.is_empty()));
}

#[test]
fn closing_a_document_clears_its_diagnostics() {
    let mut server = Server::new();
    open(&mut server, URI, "let a: int = \"x\";");
    let out = server.handle(&msg(
        r#"{"jsonrpc":"2.0","method":"textDocument/didClose","params":{"textDocument":{"uri":"file:///test.ntek"}}}"#,
    ));
    assert!(matches!(at(&out[0], "params.diagnostics"), Value::Vec(v) if v.is_empty()));
}

#[test]
fn host_functions_declared_at_startup_type_check() {
    let src = "let sent: bool = send(\"/x\", {});";

    let mut plain = Server::new();
    let out = open(&mut plain, URI, src);
    let d = at(&out[0], "params.diagnostics.0");
    assert!(text_of(at(d, "message")).contains("unknown function `send`"));

    let mut configured = Server::new();
    request(
        &mut configured,
        1,
        "initialize",
        msg(
            r#"{"initializationOptions":{"hostFunctions":[{"name":"send","params":["str","json"],"ret":"bool"}]}}"#,
        ),
    );
    let out = open(&mut configured, URI, src);
    assert!(matches!(at(&out[0], "params.diagnostics"), Value::Vec(v) if v.is_empty()));

    // and the declared signature is checked
    let out = open(&mut configured, URI, "let sent: bool = send(1, {});");
    assert!(matches!(at(&out[0], "params.diagnostics"), Value::Vec(v) if v.len() == 1));
}

#[test]
fn key_constructors_declared_for_remapme_configs() {
    // Mirrors the hostFunctions declared for QuickRestore's config.ntek
    // (signatures must match remapme_helper's register_key_fns).
    let decls = r#"{"initializationOptions":{"hostFunctions":[
        {"name":"key_mo","params":["int"],"ret":"str"},
        {"name":"key_named","params":["str"],"ret":"str"},
        {"name":"key_chord","params":["json","json"],"ret":"str"},
        {"name":"key_volume","params":["bool"],"ret":"str"}
    ]}}"#;
    let mut server = Server::new();
    request(&mut server, 1, "initialize", msg(decls));
    let out = open(
        &mut server,
        URI,
        "let a: str = key_mo(1); let b: str = key_chord([\"ctrl\"], \"n\"); let c: str = key_volume(true); let d: str = key_named(\"Down\");",
    );
    assert!(
        matches!(at(&out[0], "params.diagnostics"), Value::Vec(v) if v.is_empty()),
        "{out:?}"
    );
    // wrong arg type is still an error
    let out = open(&mut server, URI, "let a: str = key_mo(\"1\");");
    assert!(matches!(at(&out[0], "params.diagnostics"), Value::Vec(v) if v.len() == 1));
}

#[test]
fn hosts_manifest_static_and_command_declarations_apply() {
    let dir = std::env::temp_dir().join(format!("ntek-lsp-hosts-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let uri = format!(
        "file://{}",
        dir.join("main.ntek").to_string_lossy().replace('\\', "/")
    );

    // Static manifest: discovered upward from the opened document.
    std::fs::write(
        dir.join("ntek-lsp.json"),
        r#"{"hostFunctions":[{"name":"send","params":["str","json"],"ret":"bool"}]}"#,
    )
    .unwrap();
    let mut server = Server::new();
    let out = open(&mut server, &uri, "let sent: bool = send(\"/x\", {});");
    assert!(
        matches!(at(&out[0], "params.diagnostics"), Value::Vec(v) if v.is_empty()),
        "{:?}",
        out[0]
    );

    // Command-generated declarations: `ntek dump-hosts` prints the IO set.
    // The ntek binary belongs to the ntek package, not this one: use it from
    // PATH, and skip this half of the test when it is not installed.
    let Some(ntek_bin) = find_on_path("ntek") else {
        let _ = std::fs::remove_dir_all(&dir);
        return;
    };
    std::fs::write(
        dir.join("ntek-lsp.json"),
        format!(
            r#"{{"hostFunctionsCommand":[{:?},"dump-hosts"]}}"#,
            ntek_bin.to_string_lossy()
        ),
    )
    .unwrap();
    let mut server = Server::new();
    let out = open(
        &mut server,
        &uri,
        "fn go(): result<str, str> { return read_file(\"x\"); }",
    );
    assert!(
        matches!(at(&out[0], "params.diagnostics"), Value::Vec(v) if v.is_empty()),
        "{:?}",
        out[0]
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn multiple_diagnostics_are_reported_at_once() {
    let dir = std::env::temp_dir().join(format!("ntek-lsp-multi-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let uri = format!(
        "file://{}",
        dir.join("main.ntek").to_string_lossy().replace('\\', "/")
    );
    let mut server = Server::new();
    let out = open(
        &mut server,
        &uri,
        "fn a(): int { return \"x\"; }\nfn b(): int { return \"y\"; }\n",
    );
    assert!(
        matches!(at(&out[0], "params.diagnostics"), Value::Vec(v) if v.len() == 2),
        "{:?}",
        out[0]
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn standard_io_functions_known_without_any_manifest() {
    // No ntek-lsp.json anywhere in this tree: the standard IO surface is a
    // built-in default, generated from the same registry the CLI uses.
    let dir = std::env::temp_dir().join(format!("ntek-lsp-std-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let uri = format!(
        "file://{}",
        dir.join("main.ntek").to_string_lossy().replace('\\', "/")
    );

    let mut server = Server::new();
    let out = open(
        &mut server,
        &uri,
        "fn go(): result<str, str> { return read_file(\"x\"); }",
    );
    assert!(
        matches!(at(&out[0], "params.diagnostics"), Value::Vec(v) if v.is_empty()),
        "{:?}",
        out[0]
    );

    // Genuinely unknown names still error (the default is not "allow all").
    let mut server = Server::new();
    let out = open(&mut server, &uri, "let x: int = nosuchfn(1);");
    assert!(
        matches!(at(&out[0], "params.diagnostics"), Value::Vec(v) if !v.is_empty()),
        "{:?}",
        out[0]
    );

    let _ = std::fs::remove_dir_all(&dir);
}

const SAMPLE: &str = "json P = { a: int };\nfn add(a: int, b: int = 1): int { return a + b; }\nlet x: int = add(1);\nconst K: int = 2;\n";

#[test]
fn document_symbols_outline_top_level_declarations() {
    let mut server = Server::new();
    open(&mut server, URI, SAMPLE);
    let reply = request(
        &mut server,
        2,
        "textDocument/documentSymbol",
        msg(r#"{"textDocument":{"uri":"file:///test.ntek"}}"#),
    );
    let names: Vec<(&str, i64)> = (0..4)
        .map(|n| {
            let sym = at(&reply, &format!("result.{n}"));
            (text_of(at(sym, "name")), int_of(at(sym, "kind")))
        })
        .collect();
    assert_eq!(names, [("P", 23), ("add", 12), ("x", 13), ("K", 14)]);

    let add = at(&reply, "result.1");
    assert_eq!(
        text_of(at(add, "detail")),
        "fn add(a: int, b: int = 1): int"
    );
    assert_eq!(int_of(at(add, "range.start.line")), 1);
    assert_eq!(int_of(at(add, "selectionRange.start.character")), 3);
}

#[test]
fn go_to_definition_finds_top_level_names() {
    let mut server = Server::new();
    open(&mut server, URI, SAMPLE);
    // `add` in `let x: int = add(1);` (line 2, column 13..16)
    let reply = request(
        &mut server,
        3,
        "textDocument/definition",
        doc_pos(URI, 2, 14),
    );
    assert_eq!(text_of(at(&reply, "result.uri")), URI);
    assert_eq!(int_of(at(&reply, "result.range.start.line")), 1);
    assert_eq!(int_of(at(&reply, "result.range.start.character")), 3);
    assert_eq!(int_of(at(&reply, "result.range.end.character")), 6);

    // nothing to jump to for a keyword
    let reply = request(
        &mut server,
        4,
        "textDocument/definition",
        doc_pos(URI, 2, 1),
    );
    assert_eq!(at(&reply, "result"), &Value::Null);
}

#[test]
fn go_to_definition_finds_locals_and_params() {
    let mut server = Server::new();
    let src = "fn add(a: int, b: int): int { let t: int = a + b; return t; }\nlet f = |x: int| x + 1;\nlet y: int = f(1);\n";
    open(&mut server, URI, src);

    // `a` in `a + b` -> the parameter declaration (char 7)
    let reply = request(
        &mut server,
        10,
        "textDocument/definition",
        doc_pos(URI, 0, src.find("a + b").unwrap() as i64),
    );
    assert_eq!(int_of(at(&reply, "result.range.start.character")), 7);

    // `t` in `return t` -> the `let t` declaration
    let reply = request(
        &mut server,
        11,
        "textDocument/definition",
        doc_pos(URI, 0, (src.find("return t").unwrap() + 7) as i64),
    );
    assert_eq!(
        int_of(at(&reply, "result.range.start.character")),
        (src.find("let t").unwrap() + 4) as i64
    );

    // `x` in the lambda body -> the lambda parameter
    let line1 = src.lines().nth(1).unwrap();
    let reply = request(
        &mut server,
        12,
        "textDocument/definition",
        doc_pos(URI, 1, line1.find("x + 1").unwrap() as i64),
    );
    assert_eq!(
        int_of(at(&reply, "result.range.start.character")),
        (line1.find("|x").unwrap() + 1) as i64
    );

    // `f` in the call -> the top-level `let f` (line 1)
    let reply = request(
        &mut server,
        13,
        "textDocument/definition",
        doc_pos(
            URI,
            2,
            src.lines().nth(2).unwrap().find("f(1)").unwrap() as i64,
        ),
    );
    assert_eq!(int_of(at(&reply, "result.range.start.line")), 1);
}

#[test]
fn go_to_definition_follows_imports() {
    let dir = std::env::temp_dir().join(format!("ntek-lsp-defimport-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("apps")).unwrap();
    std::fs::write(
        dir.join("apps/helper.ntek"),
        "fn twice(x: int): int { return x * 2; }\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("mid.ntek"),
        "import apps::helper;\nfn via(x: int): int { return twice(x); }\n",
    )
    .unwrap();
    let uri = format!(
        "file://{}",
        dir.join("main.ntek").to_string_lossy().replace('\\', "/")
    );

    let mut server = Server::new();
    // Direct transitive jump: main -> mid (which imports apps::helper).
    open(&mut server, &uri, "import mid;\nlet y: int = via(2);\n");
    let reply = request(
        &mut server,
        20,
        "textDocument/definition",
        doc_pos(&uri, 1, 14),
    );
    let target = text_of(at(&reply, "result.uri"));
    assert!(target.ends_with("mid.ntek"), "{target}");
    assert_eq!(int_of(at(&reply, "result.range.start.line")), 1);

    // Direct import of the submodule file.
    open(
        &mut server,
        &uri,
        "import apps::helper;\nlet y: int = twice(2);\n",
    );
    let reply = request(
        &mut server,
        21,
        "textDocument/definition",
        doc_pos(&uri, 1, 14),
    );
    let target = text_of(at(&reply, "result.uri"));
    assert!(target.ends_with("helper.ntek"), "{target}");
    assert_eq!(int_of(at(&reply, "result.range.start.character")), 3);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn js_functions_from_imported_files_are_found() {
    // `import script;` + `@js` declarations in the module: the whole
    // `@js name(...) { ... }@` block is one lexer token, so the
    // declaration scanner has to read the name out of the signature.
    let dir = std::env::temp_dir().join(format!("ntek-lsp-jsimport-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("script.ntek"),
        "@js blur_me() {\n  console.log(1);\n}@\n\n@js split_text() {\n  console.log(2);\n}@\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("photoshop.ntek"),
        "import script;\n\nfn photoshop(): json {\n  return { B: { action: eval_script(blur_me()) } };\n}\n",
    )
    .unwrap();
    let uri = format!(
        "file:///{}",
        dir.join("photoshop.ntek")
            .to_string_lossy()
            .replace('\\', "/")
    );
    let script_uri = format!(
        "file:///{}",
        dir.join("script.ntek").to_string_lossy().replace('\\', "/")
    );
    let mut server = Server::new();
    open(
        &mut server,
        &uri,
        &std::fs::read_to_string(dir.join("photoshop.ntek")).unwrap(),
    );

    // Cursor on the `blur_me` call (line 3) -> the name in script.ntek's
    // `@js` signature (line 0, right after `@js `).
    let line3 = "  return { B: { action: eval_script(blur_me()) } };";
    let col = line3.find("blur_me").unwrap() as i64 + 2;
    let reply = request(
        &mut server,
        30,
        "textDocument/definition",
        doc_pos(&uri, 3, col),
    );
    assert_eq!(text_of(at(&reply, "result.uri")), script_uri);
    assert_eq!(int_of(at(&reply, "result.range.start.line")), 0);
    assert_eq!(int_of(at(&reply, "result.range.start.character")), 4);

    // Hover shows the @js signature.
    let reply = request(&mut server, 31, "textDocument/hover", doc_pos(&uri, 3, col));
    let md = text_of(at(&reply, "result.contents.value"));
    assert!(md.contains("@js blur_me()"), "{md}");

    // Document symbols of the module list both @js functions.
    open(
        &mut server,
        &script_uri,
        &std::fs::read_to_string(dir.join("script.ntek")).unwrap(),
    );
    let reply = request(
        &mut server,
        32,
        "textDocument/documentSymbol",
        Value::json_object([(
            "textDocument",
            Value::json_object([("uri", Value::Str(script_uri.clone()))]),
        )]),
    );
    let names: Vec<&str> = at(&reply, "result")
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d.get("name").and_then(|v| v.as_str()).unwrap())
        .collect();
    assert_eq!(names, vec!["blur_me", "split_text"]);

    // Completion offers the imported @js names.
    let reply = request(
        &mut server,
        33,
        "textDocument/completion",
        doc_pos(&uri, 3, 44),
    );
    let labels: Vec<&str> = at(&reply, "result")
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i.get("label").and_then(|v| v.as_str()).unwrap())
        .collect();
    assert!(labels.contains(&"blur_me"), "{labels:?}");
    assert!(labels.contains(&"split_text"), "{labels:?}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn hover_shows_signatures_and_builtin_docs() {
    let mut server = Server::new();
    open(&mut server, URI, &format!("{SAMPLE}print(\"hi\");\n"));

    let reply = request(&mut server, 5, "textDocument/hover", doc_pos(URI, 2, 14));
    let md = text_of(at(&reply, "result.contents.value"));
    assert!(md.contains("fn add(a: int, b: int = 1): int"), "{md}");

    let reply = request(&mut server, 6, "textDocument/hover", doc_pos(URI, 4, 2));
    let md = text_of(at(&reply, "result.contents.value"));
    assert!(md.contains("prints a line"), "{md}");

    let reply = request(&mut server, 7, "textDocument/hover", doc_pos(URI, 0, 0));
    assert_eq!(at(&reply, "result"), &Value::Null);
}

#[test]
fn go_to_definition_finds_enum_variants_and_schema_fields() {
    let mut server = Server::new();
    let src = "enum Color { Red, Green, Blue }\njson Person = { name: str, age: int };\nfn f(p: Person): str { return p.name; }\nlet c: Color = Color::Blue;\n";
    open(&mut server, URI, src);

    // Blue variant use (line 3) -> variant declaration (line 0)
    let line3 = src.lines().nth(3).unwrap();
    let reply = request(
        &mut server,
        50,
        "textDocument/definition",
        doc_pos(URI, 3, line3.rfind("Blue").unwrap() as i64 + 1),
    );
    assert_eq!(int_of(at(&reply, "result.range.start.line")), 0);
    assert_eq!(
        int_of(at(&reply, "result.range.start.character")),
        (src.lines().nth(0).unwrap().find("Blue").unwrap()) as i64
    );

    // name field use (line 2) -> field declaration (line 1)
    let line2 = src.lines().nth(2).unwrap();
    let reply = request(
        &mut server,
        51,
        "textDocument/definition",
        doc_pos(URI, 2, line2.rfind("name").unwrap() as i64 + 1),
    );
    assert_eq!(int_of(at(&reply, "result.range.start.line")), 1);
    assert_eq!(
        int_of(at(&reply, "result.range.start.character")),
        (src.lines().nth(1).unwrap().find("name").unwrap()) as i64
    );
}

#[test]
fn go_to_definition_finds_imported_enum_variants() {
    let dir = std::env::temp_dir().join(format!("ntek-lsp-defvariant-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("shapes.ntek"), "enum Color { Red, Green, Blue }\n").unwrap();
    let uri = format!(
        "file://{}",
        dir.join("main.ntek").to_string_lossy().replace('\\', "/")
    );
    let main_src = "import shapes;\nlet c: Color = Color::Blue;\n";
    let mut server = Server::new();
    open(&mut server, &uri, main_src);
    let col = main_src.lines().nth(1).unwrap().rfind("Blue").unwrap() as i64 + 1;
    let reply = request(
        &mut server,
        52,
        "textDocument/definition",
        doc_pos(&uri, 1, col),
    );
    let target = text_of(at(&reply, "result.uri"));
    assert!(target.ends_with("shapes.ntek"), "{target}");
    assert_eq!(int_of(at(&reply, "result.range.start.line")), 0);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn hover_shows_local_and_parameter_details() {
    let mut server = Server::new();
    let src = "fn add(count: int): int { let total: int = count + 1; return total; }\n";
    open(&mut server, URI, src);

    // Hover on the parameter *use* -> its declaration text.
    let reply = request(
        &mut server,
        60,
        "textDocument/hover",
        doc_pos(URI, 0, src.find("count + 1").unwrap() as i64 + 1),
    );
    let md = text_of(at(&reply, "result.contents.value"));
    assert!(md.contains("count: int"), "{md}");

    // Hover on the local *use* -> its `let` declaration text.
    let reply = request(
        &mut server,
        61,
        "textDocument/hover",
        doc_pos(URI, 0, src.find("return total").unwrap() as i64 + 8),
    );
    let md = text_of(at(&reply, "result.contents.value"));
    assert!(md.contains("let total: int"), "{md}");
}

#[test]
fn hover_shows_host_function_docs() {
    // A host declaration with a `doc` field (as generated by
    // `qr --dump-hosts`) shows signature + documentation on hover.
    let dir = std::env::temp_dir().join(format!("ntek-lsp-hostdoc-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("ntek-lsp.json"),
        r#"{"hostFunctions":[{"name":"key_mo","params":["int"],"ret":"str","doc":"Momentary layer: layer n active while held."}]}"#,
    )
    .unwrap();
    let uri = format!(
        "file://{}",
        dir.join("main.ntek").to_string_lossy().replace('\\', "/")
    );
    let src = "let x: str = key_mo(1);\n";
    let mut server = Server::new();
    open(&mut server, &uri, src);
    let reply = request(
        &mut server,
        70,
        "textDocument/hover",
        doc_pos(&uri, 0, src.find("key_mo").unwrap() as i64 + 1),
    );
    let md = text_of(at(&reply, "result.contents.value"));
    assert!(md.contains("fn key_mo(int): str"), "{md}");
    assert!(md.contains("Momentary layer"), "{md}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn hover_follows_imports() {
    // Hover on a wrapper defined in an imported module (like the
    // generated key.ntek's mo()/layer()) shows its declaration.
    let dir = std::env::temp_dir().join(format!("ntek-lsp-hoverimp-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("helper.ntek"),
        "fn greet(name: str): str { return name; }\n",
    )
    .unwrap();
    let uri = format!(
        "file://{}",
        dir.join("main.ntek").to_string_lossy().replace('\\', "/")
    );
    let src = "import helper;\nlet g: str = greet(\"x\");\n";
    let mut server = Server::new();
    open(&mut server, &uri, src);
    let col = src.lines().nth(1).unwrap().find("greet").unwrap() as i64 + 1;
    let reply = request(&mut server, 71, "textDocument/hover", doc_pos(&uri, 1, col));
    let md = text_of(at(&reply, "result.contents.value"));
    assert!(md.contains("fn greet(name: str): str"), "{md}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn doc_comments_show_on_hover_and_completion() {
    let mut server = Server::new();
    let src = "/// Doubles a number.\n/// Second line of docs.\nfn twice(x: int): int { return x * 2; }\n\n/// Detached (blank line below).\n\nfn other(): int { return 1; }\n/** Block docs here. */\nfn blocked(): int { return 2; }\nlet y: int = twice(2);\n";
    open(&mut server, URI, src);

    // Hover on the use of `twice` (line 9): signature + both doc lines.
    let col = src.lines().nth(9).unwrap().find("twice").unwrap() as i64 + 1;
    let reply = request(&mut server, 80, "textDocument/hover", doc_pos(URI, 9, col));
    let md = text_of(at(&reply, "result.contents.value"));
    assert!(md.contains("fn twice(x: int): int"), "{md}");
    assert!(md.contains("Doubles a number."), "{md}");
    assert!(md.contains("Second line of docs."), "{md}");

    // Hover on `blocked`: the /** */ form attaches too.
    let col = src.find("blocked()").unwrap();
    let line = src[..col].matches('\n').count() as i64;
    let _ = line;
    // (use the call-less declaration name directly)
    let decl_line = src.lines().position(|l| l.contains("fn blocked")).unwrap() as i64;
    let reply = request(
        &mut server,
        81,
        "textDocument/hover",
        doc_pos(URI, decl_line, 4),
    );
    let md = text_of(at(&reply, "result.contents.value"));
    assert!(md.contains("Block docs here."), "{md}");

    // Completion: signature in `detail`, doc in `documentation`.
    let reply = request(
        &mut server,
        82,
        "textDocument/completion",
        doc_pos(URI, 9, 0),
    );
    let items = match at(&reply, "result") {
        Value::Vec(v) => v.clone(),
        other => panic!("{other:?}"),
    };
    let twice = items
        .iter()
        .find(|i| i.get("label").and_then(|v| v.as_str()) == Some("twice"))
        .expect("twice must be offered");
    assert!(
        text_of(at(twice, "detail")).contains("fn twice(x: int): int"),
        "{twice:?}"
    );
    let doc = text_of(at(twice, "documentation.value"));
    assert!(doc.contains("Doubles a number."), "{doc}");

    // `other`'s comment is separated by a blank line: no documentation.
    let other_item = items
        .iter()
        .find(|i| i.get("label").and_then(|v| v.as_str()) == Some("other"))
        .expect("other must be offered");
    assert!(other_item.get("documentation").is_none(), "{other_item:?}");
}

#[test]
fn doc_comments_follow_imports_in_hover_and_completion() {
    let dir = std::env::temp_dir().join(format!("ntek-lsp-docimp-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("helper.ntek"),
        "/// Greets by name.\nfn greet(name: str): str { return name; }\n",
    )
    .unwrap();
    let uri = format!(
        "file://{}",
        dir.join("main.ntek").to_string_lossy().replace('\\', "/")
    );
    let src = "import helper;\nlet g: str = greet(\"x\");\n";
    let mut server = Server::new();
    open(&mut server, &uri, src);

    let col = src.lines().nth(1).unwrap().find("greet").unwrap() as i64 + 1;
    let reply = request(&mut server, 83, "textDocument/hover", doc_pos(&uri, 1, col));
    let md = text_of(at(&reply, "result.contents.value"));
    assert!(md.contains("fn greet(name: str): str"), "{md}");
    assert!(md.contains("Greets by name."), "{md}");

    let reply = request(
        &mut server,
        84,
        "textDocument/completion",
        doc_pos(&uri, 1, 0),
    );
    let items = match at(&reply, "result") {
        Value::Vec(v) => v.clone(),
        other => panic!("{other:?}"),
    };
    let greet = items
        .iter()
        .find(|i| i.get("label").and_then(|v| v.as_str()) == Some("greet"))
        .expect("greet must be offered");
    let detail = text_of(at(greet, "detail"));
    assert!(detail.contains("fn greet(name: str): str"), "{detail}");
    assert!(detail.contains("imported from `helper`"), "{detail}");
    let doc = text_of(at(greet, "documentation.value"));
    assert!(doc.contains("Greets by name."), "{doc}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn unbalanced_js_bodies_are_reported() {
    let mut server = Server::new();
    // The function already closed before `}@`, so the body holds an
    // extra `}` (the exact bug that broke create_solid).
    let src = "@js f(){\n  foo();\n  }\n}@\nlet x = 1;\n";
    let out = open(&mut server, URI, src);
    let d = at(&out[0], "params.diagnostics.0");
    assert_eq!(text_of(at(d, "code")), "js error");
    let message = text_of(at(d, "message")).to_lowercase();
    assert!(message.contains("unexpected"), "{message}");
    assert!(int_of(at(d, "range.start.line")) >= 2);

    // An unclosed opener is reported too.
    let out = open(&mut server, URI, "@js e(){ if (x) { y(); }@\n");
    assert!(matches!(at(&out[0], "params.diagnostics"), Value::Vec(v) if !v.is_empty()));

    // The full oxc parse catches non-bracket syntax errors.
    let out = open(&mut server, URI, "@js g(){ let x = ; }@\n");
    assert!(
        matches!(at(&out[0], "params.diagnostics"), Value::Vec(v) if !v.is_empty()),
        "oxc must report the missing initializer"
    );

    // Braces inside strings, comments, template literals and regex
    // literals do not count.
    let ok_src = concat!(
        "@js a(){ let s = \"}\"; }@\n",
        "@js b(){ // }\n}@\n",
        "@js c(){ let t = `x${ {a: 1} }y`; }@\n",
        "@js d(){ let r = /[{}]/; }@\n",
    );
    let out = open(&mut server, URI, ok_src);
    assert!(
        matches!(at(&out[0], "params.diagnostics"), Value::Vec(v) if v.is_empty()),
        "{:?}",
        at(&out[0], "params.diagnostics")
    );
}

#[test]
fn formatting_reindents_the_document() {
    let mut server = Server::new();
    open(
        &mut server,
        URI,
        "fn f() {\nlet x = 1;\n  if true {\nprint(\"{}\", x);\n}\n}\n",
    );

    let reply = request(
        &mut server,
        21,
        "textDocument/formatting",
        doc_pos(URI, 0, 0),
    );
    let edit = at(&reply, "result.0");
    assert_eq!(int_of(at(edit, "range.start.line")), 0);
    assert_eq!(int_of(at(edit, "range.start.character")), 0);
    assert_eq!(
        text_of(at(edit, "newText")),
        "fn f() {\n    let x = 1;\n    if true {\n        print(\"{}\", x);\n    }\n}\n"
    );

    // already formatted: no edits
    open(&mut server, URI, "fn f() {\n    let x = 1;\n}\n");
    let reply = request(
        &mut server,
        22,
        "textDocument/formatting",
        doc_pos(URI, 0, 0),
    );
    assert!(matches!(at(&reply, "result"), Value::Vec(v) if v.is_empty()));

    // unparseable documents get no formatting result instead of an error
    open(&mut server, URI, "let s = \"unterminated\n");
    let reply = request(
        &mut server,
        23,
        "textDocument/formatting",
        doc_pos(URI, 0, 0),
    );
    assert_eq!(at(&reply, "result"), &Value::Null);
}

#[test]
fn formatting_honors_tab_size() {
    let mut server = Server::new();
    open(&mut server, URI, "fn f() {\nlet x = 1;\n}\n");
    let params = Value::json_object([
        (
            "textDocument",
            Value::json_object([("uri", Value::Str(URI.into()))]),
        ),
        (
            "options",
            Value::json_object([
                ("tabSize", Value::Int(2)),
                ("insertSpaces", Value::Bool(true)),
            ]),
        ),
    ]);
    let reply = request(&mut server, 31, "textDocument/formatting", params);
    let edit = at(&reply, "result.0");
    assert_eq!(text_of(at(edit, "newText")), "fn f() {\n  let x = 1;\n}\n");
}

#[test]
fn destructured_let_names_complete_and_resolve() {
    let mut server = Server::new();
    open(
        &mut server,
        URI,
        "let (a, b) = (1, \"x\");\nlet (c, (d, e)) = (2, (3, 4));\nprint(\"{}\", a);\n",
    );

    // Completion offers every name bound by the patterns.
    let reply = request(
        &mut server,
        40,
        "textDocument/completion",
        doc_pos(URI, 2, 0),
    );
    let labels: Vec<String> = match at(&reply, "result") {
        Value::Vec(items) => items
            .iter()
            .map(|i| text_of(at(i, "label")).to_string())
            .collect(),
        other => panic!("{other:?}"),
    };
    for want in ["a", "b", "c", "d", "e"] {
        assert!(labels.contains(&want.to_string()), "missing `{want}`");
    }

    // Go-to-definition on the `a` in the print (line 2, col 12) jumps
    // to its binding on line 0.
    let reply = request(
        &mut server,
        41,
        "textDocument/definition",
        doc_pos(URI, 2, 12),
    );
    assert_eq!(int_of(at(&reply, "result.range.start.line")), 0);
    assert_eq!(int_of(at(&reply, "result.range.start.character")), 5);
}

#[test]
fn completion_offers_names_keywords_and_methods() {
    let mut server = Server::new();
    open(
        &mut server,
        URI,
        "let counter: int = 1;\nfn go() { }\nlet d: json = {};\nd.",
    );
    let labels = |reply: &Value| -> Vec<String> {
        match at(reply, "result") {
            Value::Vec(items) => items
                .iter()
                .map(|i| text_of(at(i, "label")).to_string())
                .collect(),
            other => panic!("{other:?}"),
        }
    };

    // after the dot: methods only
    let reply = request(
        &mut server,
        8,
        "textDocument/completion",
        doc_pos(URI, 3, 2),
    );
    let after_dot = labels(&reply);
    assert!(after_dot.contains(&"as_int".to_string()));
    assert!(after_dot.contains(&"keys".to_string()));
    assert!(!after_dot.contains(&"let".to_string()));

    // elsewhere: keywords, built-ins and the names declared in the file
    let reply = request(
        &mut server,
        9,
        "textDocument/completion",
        doc_pos(URI, 1, 0),
    );
    let names = labels(&reply);
    for want in [
        "let",
        "fn",
        "print",
        "serialize",
        "int",
        "counter",
        "go",
        "d",
        "deserialize",
    ] {
        assert!(names.contains(&want.to_string()), "missing `{want}`");
    }
}

#[test]
fn positions_use_utf16_columns() {
    let text = "a😀b";
    assert_eq!(offset_to_position(text, 5), (0, 3));
    assert_eq!(position_to_offset(text, 0, 3), 5);

    let text = "x\ny";
    assert_eq!(offset_to_position(text, 2), (1, 0));
    assert_eq!(position_to_offset(text, 1, 1), 3);
    // out of range clamps instead of panicking
    assert_eq!(position_to_offset(text, 9, 9), text.len());
    assert_eq!(position_to_offset(text, 0, 99), 1);
}

#[test]
fn shutdown_and_exit_codes() {
    let mut clean = Server::new();
    request(&mut clean, 1, "shutdown", Value::Null);
    assert_eq!(clean.exit_code(), None);
    clean.handle(&msg(r#"{"jsonrpc":"2.0","method":"exit"}"#));
    assert_eq!(clean.exit_code(), Some(0));

    let mut abrupt = Server::new();
    abrupt.handle(&msg(r#"{"jsonrpc":"2.0","method":"exit"}"#));
    assert_eq!(abrupt.exit_code(), Some(1));
}

#[test]
fn unknown_requests_get_an_error_and_unknown_notifications_are_ignored() {
    let mut server = Server::new();
    let reply = request(&mut server, 9, "workspace/whatever", Value::Null);
    assert_eq!(int_of(at(&reply, "error.code")), -32601);

    let out = server.handle(&msg(
        r#"{"jsonrpc":"2.0","method":"$/setTrace","params":{}}"#,
    ));
    assert!(out.is_empty());
}

#[test]
fn the_server_survives_garbage() {
    let mut server = Server::new();
    // requests about documents that were never opened
    for method in [
        "textDocument/hover",
        "textDocument/completion",
        "textDocument/definition",
    ] {
        let reply = request(&mut server, 1, method, doc_pos("file:///nope", 5, 5));
        assert!(matches!(at(&reply, "result"), Value::Null | Value::Vec(_)));
    }
    // a position far outside the document
    open(&mut server, URI, "let a: int = 1;");
    let reply = request(&mut server, 2, "textDocument/hover", doc_pos(URI, 99, 99));
    assert_eq!(at(&reply, "result"), &Value::Null);
    // malformed params
    let reply = request(&mut server, 3, "textDocument/hover", Value::Null);
    assert_eq!(at(&reply, "result"), &Value::Null);
}

#[test]
fn imports_are_resolved_relative_to_the_open_file() {
    let dir = std::env::temp_dir().join(format!("ntek-lsp-import-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("helper.ntek"),
        "fn twice(x: int): int { return x * 2; }\n",
    )
    .unwrap();
    let uri = format!(
        "file://{}",
        dir.join("main.ntek").to_string_lossy().replace('\\', "/")
    );

    let mut server = Server::new();
    let out = open(
        &mut server,
        &uri,
        "import helper;\nlet x: int = helper::twice(2);\n",
    );
    assert!(
        matches!(at(&out[0], "params.diagnostics"), Value::Vec(v) if v.is_empty()),
        "{:?}",
        out[0]
    );

    let out = open(&mut server, &uri, "import ghost;\n");
    let d = at(&out[0], "params.diagnostics.0");
    assert!(text_of(at(d, "message")).contains("cannot import `ghost`"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn extra_manifest_dirs_are_a_fallback() {
    let dir = std::env::temp_dir().join(format!("ntek-lsp-extra-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    // The manifest lives in a sibling dir, so the ancestor walk of the
    // document cannot find it: only `extraManifestDirs` can.
    let manifest_dir_path = dir.join("manifests");
    std::fs::create_dir_all(&manifest_dir_path).unwrap();
    std::fs::write(
        manifest_dir_path.join("ntek-lsp.json"),
        r#"{"hostFunctions":[{"name":"hosty","params":["str"],"ret":"bool"}]}"#,
    )
    .unwrap();
    // A document with no manifest above it.
    let doc_dir = dir.join("scripts");
    std::fs::create_dir_all(&doc_dir).unwrap();
    let uri = format!(
        "file://{}",
        doc_dir
            .join("main.ntek")
            .to_string_lossy()
            .replace('\\', "/")
    );
    let manifest_dir = manifest_dir_path.to_string_lossy().replace('\\', "/");

    let mut server = Server::new();
    request(
        &mut server,
        1,
        "initialize",
        msg(&format!(
            r#"{{"initializationOptions":{{"extraManifestDirs":["{manifest_dir}"]}}}}"#
        )),
    );
    let out = open(&mut server, &uri, r#"let ok: bool = hosty("a");"#);
    assert!(
        matches!(at(&out[0], "params.diagnostics"), Value::Vec(v) if v.is_empty()),
        "{out:?}"
    );
    // ...and the declared signature is enforced.
    let out = open(&mut server, &uri, "let bad: bool = hosty(1);");
    assert!(matches!(at(&out[0], "params.diagnostics"), Value::Vec(v) if v.len() == 1));

    // Without the option the function is unknown.
    let mut plain = Server::new();
    let out = open(&mut plain, &uri, r#"let ok: bool = hosty("a");"#);
    let d = at(&out[0], "params.diagnostics.0");
    assert!(text_of(at(d, "message")).contains("unknown function"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn app_manifest_applies_only_under_its_root() {
    let base = std::env::temp_dir().join(format!("ntek-hosts-{}", std::process::id()));
    let (hosts, scripts) = (base.join("hosts"), base.join("gallery"));
    std::fs::create_dir_all(&scripts).unwrap();

    let mut app = ntek::Engine::new();
    app.set_app_name("gallery_app").register_host_type("Window");
    app.declare_host_fn(
        "open_window",
        Vec::new(),
        ntek::types::Type::Host("Window".into()),
    );
    app.write_app_manifest(&hosts, &scripts.join("config.ntek"))
        .unwrap();

    let mut server = Server::new();
    let options = Value::json_object([(
        "initializationOptions",
        Value::json_object([(
            "hostsDir",
            Value::Str(hosts.to_string_lossy().to_string().into()),
        )]),
    )]);
    request(&mut server, 1, "initialize", options);

    let uri = |dir: &std::path::Path| {
        let path = dir.join("config.ntek").to_string_lossy().replace('\\', "/");
        format!("file:///{}", path.trim_start_matches('/'))
    };
    let src = "let w: Window = open_window();";

    let out = open(&mut server, &uri(&scripts), src);
    assert!(matches!(at(&out[0], "params.diagnostics"), Value::Vec(v) if v.is_empty()));

    let out = open(&mut server, &uri(&base.join("other")), src);
    assert!(matches!(at(&out[0], "params.diagnostics"), Value::Vec(v) if !v.is_empty()));

    std::fs::remove_dir_all(&base).ok();
}
