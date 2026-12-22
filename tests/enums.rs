mod common;

use common::{lines, run_with};
use ntek::{Engine, ErrorKind};

#[test]
fn enums_and_match_statements() {
    let out = lines(
        r#"
        enum Test { Hello }
        enum Color { Red, Green, Blue }

        let t = Test::Hello;
        match t {
            Hello => { print("hello"); }
            _ => {}
        }

        let c = Color::Green;
        match c {
            Red => print("red"),
            Color::Green => { print("green"); }
            Blue => {}
        }
        match c {
            Color::Red | Color::Blue => print("not green"),
            _ => print("green again"),
        }
        "#,
    );
    assert_eq!(out, ["hello", "green", "green again"]);
}

#[test]
fn match_as_an_expression() {
    let out = lines(
        r#"
        enum Color { Red, Green, Blue }
        fn name(c: Color): str {
            return match c {
                Color::Red => "r",
                Color::Green => "g",
                Color::Blue => "b",
            };
        }
        fn describe(n: int): str {
            return match n {
                0 => "zero",
                1 | 2 | 3 => "small",
                x => format("big {x}"),
            };
        }
        print("{} {} {}", name(Color::Red), name(Color::Blue), name(Color::Green));
        print("{} {} {}", describe(0), describe(2), describe(10));
        let f: float = match 1 { 1 => 1, _ => 2.5 };
        print("{f}");
        // `{` after `=>` is a block, so an object arm needs parentheses.
        let obj = match true { true => ({ ok: 1 }), false => ({ ok: 0 }) };
        print("{obj.ok}");
        "#,
    );
    assert_eq!(out, ["r b g", "zero small big 10", "1.0", "1"]);
}

#[test]
fn matching_strings_bools_options_and_results() {
    let out = lines(
        r#"
        fn kind(s: str): int { return match s { "a" => 1, "b" => 2, _ => 0 }; }
        print("{} {} {}", kind("a"), kind("b"), kind("z"));

        let flag = true;
        print("{}", match flag { true => "yes", false => "no" });

        match "42".to_int() {
            some(0) => print("zero"),
            some(n) => print("n={n}"),
            none => print("nan"),
        }
        match "x".to_int() {
            some(n) => print("n={n}"),
            none => print("nan"),
        }
        match deserialize<int>("5") {
            ok(n) => print("ok {n}"),
            err(m) => print("bad {m}"),
        }
        match deserialize<int>("true") {
            ok(n) => print("ok {n}"),
            err(m) => print("bad {m}"),
        }
        "#,
    );
    assert_eq!(
        out,
        [
            "1 2 0",
            "yes",
            "n=42",
            "nan",
            "ok 5",
            "bad $: expected int, found bool",
        ]
    );
}

#[test]
fn return_inside_a_match_arm() {
    let out = lines(
        r#"
        enum Color { Red, Green }
        fn f(c: Color): int {
            match c {
                Color::Red => { return 1; }
                _ => {}
            }
            return 0;
        }
        print("{} {}", f(Color::Red), f(Color::Green));
        "#,
    );
    assert_eq!(out, ["1 0"]);
}

#[test]
fn enum_values_compare_print_and_iterate() {
    let out = lines(
        r#"
        enum Color { Red, Green, Blue }
        print("{}", Color::Red == Color::Red);
        print("{}", Color::Red == Color::Blue);
        let cs = [Color::Red, Color::Blue];
        for c in cs { print("{c}"); }
        let favourite: Color = Color::Green;
        print("{favourite}");
        "#,
    );
    assert_eq!(out, ["true", "false", "Red", "Blue", "Green"]);
}

#[test]
fn enums_are_json_strings() {
    let out = lines(
        r#"
        enum Color { Red, Green, Blue }
        json Pixel = { color: Color, x: int };

        print("{}", serialize(Color::Green));
        print("{}", serialize({ c: Color::Red, list: [Color::Blue] }));

        if let ok(p) = deserialize<Pixel>(`{"color":"Red","x":1}`) {
            print("{} {}", p.color == Color::Red, p.x);
            print("{}", serialize(p));
        }
        print("{}", decode<Color>("Blue"));
        print("{}", decode<Color>("Pink"));
        print("{}", decode<Color>(3));
        "#,
    );
    assert_eq!(
        out,
        [
            "\"Green\"",
            r#"{"c":"Red","list":["Blue"]}"#,
            "true 1",
            r#"{"color":"Red","x":1}"#,
            "ok(Blue)",
            "err($: `Pink` is not a variant of `Color` (expected one of: Red, Green, Blue))",
            "err($: expected a string naming a variant of `Color`, found int)",
        ]
    );
}

#[test]
fn a_binding_that_shadows_a_variant_of_another_enum_is_a_variable() {
    let out = lines(
        r#"
        enum A { Red, Blue }
        enum B { Green }
        let x = B::Green;
        match x { Red => print("binding {Red}") }
        "#,
    );
    assert_eq!(out, ["binding Green"]);
}

fn type_err(src: &str) -> String {
    let e = Engine::new().compile(src).expect_err("expected an error");
    assert_eq!(e.kind, ErrorKind::Type, "{src}: {e}");
    e.message
}

#[test]
fn match_and_enum_type_errors() {
    let enums = "enum Color { Red, Green, Blue }\nlet c = Color::Red;\n";
    for (body, needle) in [
        (
            "match c { Color::Red => {} }",
            "missing `Color::Green`, `Color::Blue`",
        ),
        ("match c { Red => {} Green => {} }", "missing `Color::Blue`"),
        ("match 5 { 1 => {} }", "catch-all"),
        ("match true { true => {} }", "missing false"),
        ("match \"5\".to_int() { some(n) => {} }", "missing `none`"),
        ("match \"5\".to_int() { none => {} }", "missing `some(_)`"),
        (
            "match \"5\".to_int() { none => {} some(1) => {} }",
            "missing `some(_)`",
        ),
        (
            "match c { Color::Pink => {} _ => {} }",
            "has no variant `Pink`",
        ),
        ("match c { Other::Red => {} _ => {} }", "cannot match"),
        ("match c { 1 => {} _ => {} }", "cannot match"),
        ("match 1 { \"a\" => {} _ => {} }", "cannot match"),
        ("match 1 { some(x) => {} _ => {} }", "cannot match"),
        ("match 1 { x | 2 => {} _ => {} }", "cannot bind"),
        ("let x = match 1 { 1 => \"a\", _ => 2 };", "incompatible"),
        (
            "let x = match 1 { 1 => print(\"a\"), _ => print(\"b\") };",
            "must produce a value",
        ),
        ("let c2 = Color::Pink;", "has no variant `Pink`"),
        ("let c2 = Nope::Red;", "unknown enum `Nope`"),
        ("let c2: Color = 5;", "expected `Color`, found `int`"),
        ("fn f() { } match f() { _ => {} }", "void"),
    ] {
        let msg = type_err(&format!("{enums}{body}"));
        assert!(
            msg.contains(needle),
            "{body}\n  wanted `{needle}`\n  got    `{msg}`"
        );
    }
}

#[test]
fn enum_declarations_are_checked() {
    assert!(type_err("enum A { X } enum A { Y }").contains("already declared"));
    assert!(type_err("enum A { X } json A = { n: int };").contains("already declared"));
    assert!(type_err("enum int { X }").contains("reserved"));
    assert!(type_err("fn f() { enum E { X } }").contains("top level"));
    assert!(type_err("json P = { c: Missing };").contains("unknown type"));
    // enums can be used before they are declared, like functions
    assert!(
        Engine::new()
            .compile("let c = Color::Red; enum Color { Red }")
            .is_ok()
    );
}

#[test]
fn matching_a_json_value_needs_a_catch_all() {
    let out = lines(
        r#"
        let d = { kind: "a", n: 2 };
        match d.n { 2 => print("two"), _ => print("other") }
        match d.kind { "a" => print("is a"), _ => print("not a") }
        "#,
    );
    assert_eq!(out, ["two", "is a"]);
}

#[test]
fn match_works_with_host_values() {
    let out = run_with(
        r#"
        match find(1) { some(v) => print("found {v}"), none => print("nothing") }
        match find(0) { some(v) => print("found {v}"), none => print("nothing") }
        "#,
        |e| {
            e.register_fn("find", |x: i64| if x > 0 { Some(x * 10) } else { None });
        },
    )
    .unwrap()
    .1;
    assert_eq!(out, ["found 10", "nothing"]);
}
