use ntek::{Engine, ErrorKind};

fn compile_with(engine: &Engine, src: &str) -> Result<(), ntek::Error> {
    engine.compile(src).map(|_| ())
}

fn ok(src: &str) {
    if let Err(e) = compile_with(&Engine::new(), src) {
        panic!("expected `{src}` to type-check, got: {e}");
    }
}

fn type_err(src: &str) -> String {
    match compile_with(&Engine::new(), src) {
        Ok(()) => panic!("expected a type error for: {src}"),
        Err(e) => {
            assert_eq!(e.kind, ErrorKind::Type, "{src}: {e}");
            e.message
        }
    }
}

fn expect(src: &str, needle: &str) {
    let msg = type_err(src);
    assert!(
        msg.contains(needle),
        "for `{src}`\n  expected message containing `{needle}`\n  got `{msg}`"
    );
}

#[test]
fn mismatched_initializers() {
    expect(r#"let a: int = "x";"#, "expected `int`, found `str`");
    expect(
        "let f: float = 1.5; let i: int = f;",
        "expected `int`, found `float`",
    );
    expect("let b: bool = 1;", "expected `bool`, found `int`");
}

#[test]
fn only_int_to_float_is_implicit() {
    ok("let f: float = 3;");
    ok("let v: vec<float> = [1, 2, 3];");
    expect(
        "let a: vec<int> = [1]; let b: vec<float> = a;",
        "expected `vec<float>`",
    );
}

#[test]
fn immutability() {
    expect("const A: int = 1; A = 2;", "immutable");
    expect("for i in 0..3 { i = 5; }", "immutable");
    expect("const v: vec<int> = [1]; v.push(2);", "immutable");
    expect(
        "json P = { a: int }; const p: P = { a: 1 }; p.a = 2;",
        "immutable",
    );
}

#[test]
fn names_and_scopes() {
    expect("print(\"{}\", nope);", "undefined variable");
    // Same-scope redeclaration is Rust-style shadowing, not an error.
    ok("let a: int = 1; let a: int = 2; print(\"{}\", a);");
    ok("let a: int = 1; { let a: int = 2; }");
    expect(
        "fn f() { let inner: int = 1; } print(\"{}\", inner);",
        "undefined variable",
    );
    expect("nope();", "unknown function");
    expect("fn f() { } let x: int = f;", "is a function");
}

#[test]
fn object_literals_follow_their_schema() {
    expect(
        "json P = { a: int, b: int }; let p: P = { a: 1 };",
        "missing field `b`",
    );
    expect(
        "json P = { a: int }; let p: P = { a: 1, z: 2 };",
        "no field `z`",
    );
    expect(
        r#"json P = { a: int }; let p: P = { a: "s" };"#,
        "expected `int`",
    );
    expect(
        "json P = { a: int }; let p: P = { a: 1 }; print(\"{}\", p.zz);",
        "no field `zz`",
    );
    expect(
        "json P = { a: int }; json P = { b: int };",
        "already declared",
    );
    expect("json P = { a: Missing };", "unknown type");
    ok("json A = { b: vec<B> }; json B = { n: int };");
}

#[test]
fn functions() {
    expect(
        r#"fn f(a: int): int { return a; } let x: int = f("s");"#,
        "argument",
    );
    expect(
        "fn f(a: int): int { return a; } let x: int = f(1, 2);",
        "expects",
    );
    expect(
        "fn f(a: int, b: int = 1): int { return a; } let x: int = f();",
        "expects 1 to 2",
    );
    ok("fn f(a: int, b: int = 1): int { return a + b; } let x: int = f(1);");
    expect("fn f() { return 1; }", "cannot return a value");
    expect("fn f(): int { return; }", "expected a return value");
    expect("fn f(): int { if true { return 1; } }", "every path");
    ok("fn f(): int { if true { return 1; } else { return 2; } }");
    expect("fn f() { fn g() { } }", "top level");
    expect("fn print() { }", "conflicts");
    expect("fn f(a: int, a: int) { }", "duplicate parameter");
    expect("fn f(a: void) { }", "void");
    expect("let v: void = 1;", "void");
}

#[test]
fn operators_and_conditions() {
    expect("if 1 { }", "condition must be `bool`");
    expect("while \"x\" { }", "condition must be `bool`");
    expect("let x: int = 1 + \"a\";", "cannot be applied");
    expect("let x: bool = !1;", "cannot be applied");
    expect("let x: int = true ? 1 : \"a\";", "incompatible");
    expect(
        "let i: int = 1; i += 1.5;",
        "cannot store `float` into `int`",
    );
    ok("let f: float = 1.0; f += 1;");
    ok("let s: str = \"a\"; s += \"b\";");
    expect("for i in 0..2.5 { }", "range bounds");
}

#[test]
fn vectors_and_indexing() {
    expect("print(\"{}\", []);", "empty vector");
    ok("let v: vec<int> = [];");
    expect("let v: vec<int> = [1, \"a\"];", "vector element");
    expect(
        "let v: vec<int> = [1]; let x: int = v[\"a\"];",
        "index must be `int`",
    );
    expect("let x: int = 1; let y: int = x[0];", "cannot be indexed");
    expect("let v: vec<int> = [1]; v.push(\"s\");", "push argument");
    ok("let v: vec<int> = [1]; let x = v.pop();");
    expect("let v: vec<int> = [1]; v.nope();", "no method");
}

#[test]
fn print_arguments_are_checked() {
    expect("print(nope);", "undefined variable");
    expect("print(\"{nope}\");", "undefined variable");
    expect("fn f() { } print(f());", "cannot print a `void`");
    expect(
        "fn f() { } print(\"{}\", f());",
        "cannot interpolate a `void`",
    );
    expect("print();", "expects 1");
    ok("print(\"100%\");");
    ok("print(5);");
    ok("let name = \"x\"; print(\"{name} {}\", 1 + 2);");
}
#[test]
fn patterns() {
    expect("let s: str = \"x\"; if let some(v) = s { }", "cannot match");
    expect("let s: str = \"x\"; if let none = s { }", "cannot match");
    ok("let s: str = \"x\"; if let y = s { print(\"{}\", y); }");
}

#[test]
fn host_functions_are_type_checked() {
    let mut engine = Engine::new();
    engine.register_fn("add", |a: i64, b: i64| a + b);

    assert!(compile_with(&engine, "let x: int = add(1, 2);").is_ok());
    for bad in [
        r#"let x: int = add("a", 1);"#,
        "let x: int = add(1);",
        "let x: str = add(1, 2);",
    ] {
        let e = compile_with(&engine, bad).unwrap_err();
        assert_eq!(e.kind, ErrorKind::Type, "{bad}");
    }
    // user code cannot redefine a host function
    let e = compile_with(&engine, "fn add() { }").unwrap_err();
    assert!(e.message.contains("conflicts"));
}

#[test]
fn nothing_runs_when_type_checking_fails() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicI32, Ordering};
    let hits = Arc::new(AtomicI32::new(0));
    let h = Arc::clone(&hits);
    let mut engine = Engine::new();
    engine.register_fn("touch", move || {
        h.fetch_add(1, Ordering::SeqCst);
    });
    let err = engine.run("touch(); let x: int = \"oops\";").unwrap_err();
    assert_eq!(err.kind, ErrorKind::Type);
    assert_eq!(
        hits.load(Ordering::SeqCst),
        0,
        "script must not partially execute"
    );
}

#[test]
fn multiple_errors_are_collected_per_declaration() {
    // Two broken functions + one broken top-level let; the good
    // function in between contributes no error.
    let errs = Engine::new().check_all(
        "fn a(): int { return \"x\"; }\nfn ok(): int { return 1; }\nfn b(): int { return \"y\"; }\nlet c: int = \"z\";\n",
    );
    assert_eq!(errs.len(), 3, "{errs:?}");
    assert!(errs.iter().all(|e| e.kind == ErrorKind::Type));

    // ...while plain compilation still reports only the first.
    let e = Engine::new()
        .compile("fn a(): int { return \"x\"; }\nfn b(): int { return \"y\"; }\n")
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::Type);
}

#[test]
fn signature_and_body_errors_are_both_reported() {
    // Bad param type in one function (signature recovery) plus a bad
    // body in another: exactly one error each, no cascades.
    let errs = Engine::new()
        .check_all("fn a(x: nosuchtype): int { return 1; }\nfn b(): int { return \"s\"; }\n");
    assert_eq!(errs.len(), 2, "{errs:?}");
    assert!(errs[0].message.contains("nosuchtype"), "{:?}", errs[0]);
}

#[test]
fn clean_program_has_no_collected_errors() {
    assert!(
        Engine::new()
            .check_all("fn f(): int { return 1; }\nlet x: int = f();\n")
            .is_empty()
    );
}

#[test]
fn string_index_and_slice_rules() {
    ok(r#"let s: str = "ab"; let c: str = s[0];"#);
    ok("let v: vec<int> = [1, 2]; let w: vec<int> = v[0..1];");
    ok("let j: json = [1]; let p: json = j[0..1];");
    expect(
        r#"let s: str = "ab"; s[0] = "x";"#,
        "cannot assign through a string index",
    );
    expect(
        r#"let s: str = "ab"; s[0] += "x";"#,
        "cannot assign through a string index",
    );
    expect(
        r#"let s: str = "ab"; print("{}", s[0..1]);"#,
        "cannot be sliced",
    );
    expect(
        r#"let t: tuple<int, int> = (1, 2); print("{}", t[0..1]);"#,
        "cannot be sliced",
    );
    expect(
        r#"let s: str = "ab"; print("{}", s["a"]);"#,
        "string index must be `int`",
    );
}
