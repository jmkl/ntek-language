mod common;

use std::collections::{BTreeMap, HashMap};

use common::{lines, run, run_with};
use ntek::json;
use ntek::{Engine, ErrorKind, Value};

// ---- Rust-side parse / stringify ----------------------------------------------

#[test]
fn parse_and_stringify_round_trip() {
    let text = r#"{"a":[1,2.5,-3],"b":{"c":null,"d":true},"e":"hi \"there\"\n"}"#;
    let v = json::parse(text).unwrap();
    assert_eq!(v.to_json().unwrap(), text);
}

#[test]
fn numbers_become_int_or_float() {
    assert_eq!(json::parse("42").unwrap(), Value::Int(42));
    assert_eq!(json::parse("-0").unwrap(), Value::Int(0));
    assert_eq!(json::parse("2.5").unwrap(), Value::Float(2.5));
    assert_eq!(json::parse("1e3").unwrap(), Value::Float(1000.0));
    // too big for i64 falls back to float
    assert!(matches!(
        json::parse("123456789012345678901234567890").unwrap(),
        Value::Float(_)
    ));
}

#[test]
fn unicode_escapes() {
    assert_eq!(json::parse(r#""\u00e9""#).unwrap(), Value::Str("é".into()));
    assert_eq!(
        json::parse(r#""\ud83d\ude00""#).unwrap(),
        Value::Str("😀".into())
    );
    assert!(json::parse(r#""\ud83d""#).is_err());
}

#[test]
fn malformed_json_is_an_error_not_a_panic() {
    for bad in [
        "",
        "{",
        "[1,",
        "{\"a\"}",
        "{\"a\":1,}",
        "[1 2]",
        "tru",
        "01",
        "1.",
        "\"abc",
        "{'a':1}",
        "[1] x",
        "nul",
        "-",
        "\"\\x\"",
    ] {
        let err = json::parse(bad).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Runtime, "input: {bad:?}");
        assert!(err.message.contains("invalid JSON"), "{bad:?}: {err}");
    }
}

#[test]
fn deeply_nested_input_is_rejected() {
    let deep = format!("{}{}", "[".repeat(10_000), "]".repeat(10_000));
    assert!(json::parse(&deep).is_err());
}

#[test]
fn unrepresentable_values_do_not_stringify() {
    assert!(Value::Void.to_json().is_err());
    assert!(Value::Float(f64::NAN).to_json().is_err());
    assert_eq!(Value::Option(None).to_json().unwrap(), "null");
}

#[test]
fn building_objects_from_rust() {
    let v = Value::json_object([("x", Value::Int(1)), ("y", Value::Str("z".into()))]);
    assert_eq!(v.to_json().unwrap(), r#"{"x":1,"y":"z"}"#);
}

// ---- the json type inside scripts ---------------------------------------------------

#[test]
fn literals_and_access() {
    let out = lines(
        r#"
        let d: json = {
            "name": "Ann",
            age: 30,
            tags: ["a", 1, true],
            address: { city: "X", zip: null }
        };
        print("{}", d.name);
        print("{}", d["age"]);
        print("{}", d.address.city);
        print("{}", d.tags[1]);
        print("{}", d.address.zip == null);
        print("{}", d.age == 30);
        print("{}", d.age == 31);
        "#,
    );
    assert_eq!(out, ["Ann", "30", "X", "1", "true", "true", "false"]);
}

#[test]
fn building_and_mutating() {
    let out = lines(
        r#"
        let d: json = {};
        d.a = 1;
        d["b"] = "two";
        d.list = [1, 2];
        d.list.push(3);
        d["list"][0] = 10;
        print("{}", serialize(d));
        "#,
    );
    assert_eq!(out, [r#"{"a":1,"b":"two","list":[10,2,3]}"#]);
}

#[test]
fn methods() {
    let out = lines(
        r#"
        let d: json = { a: 1, b: "x", c: null, e: [1, 2, 3], f: 2.5 };
        print("{}", d.len());
        print("{}", d.keys());
        print("{} {}", d.has("a"), d.has("zzz"));
        print("{} {}", d.a.as_int(), d.b.as_int());
        print("{} {}", d.a.as_float(), d.f.as_float());
        print("{}", d.b.as_str());
        print("{} {}", d.c.is_null(), d.a.is_null());
        print("{}", d.e.len());
        print("{}", d.e.get(1));
        if let some(n) = d.get("a") { print("got {}", n); }
        if let none = d.get("zzz") { print("missing"); }
        print("{}", d.remove("a"));
        print("{} {}", d.has("a"), d.len());
        "#,
    );
    assert_eq!(
        out,
        [
            "5",
            r#"["a", "b", "c", "e", "f"]"#,
            "true false",
            "some(1) none",
            "some(1.0) some(2.5)",
            "some(x)",
            "true false",
            "3",
            "some(2)",
            "got 1",
            "missing",
            "some(1)",
            "false 4",
        ]
    );
}

#[test]
fn iterating_keys_by_index() {
    let out = lines(
        r#"
        let d: json = { x: 1, y: 2, z: 3 };
        let keys: vec<str> = d.keys();
        let sum: int = 0;
        for i in 0..keys.len() {
            if let some(n) = d[keys[i]].as_int() { sum += n; }
        }
        print("{}", sum);
        "#,
    );
    assert_eq!(out, ["6"]);
}

#[test]
fn parse_and_stringify_in_scripts() {
    let out = lines(
        r#"
        let text: str = `{"name":"Ann","nums":[1,2.5,-3],"ok":true,"none":null,"s":"a\"b\n"}`;
        if let ok(d) = json_parse(text) {
            print("{}", d.name);
            print("{}", d.nums[2]);
            print("{}", serialize(d));
        } else {
            print("bad");
        }
        if let err(m) = json_parse("{") { print("parse failed"); }
        if let err(m) = json_parse("[1] x") { print("parse failed again"); }
        print("{}", serialize({ a: [1, 2.0], b: null }));
        "#,
    );
    assert_eq!(
        out,
        [
            "Ann",
            "-3",
            r#"{"name":"Ann","none":null,"nums":[1,2.5,-3],"ok":true,"s":"a\"b\n"}"#,
            "parse failed",
            "parse failed again",
            r#"{"a":[1,2.0],"b":null}"#,
        ]
    );
}

#[test]
fn typed_objects_can_be_stored_in_json() {
    let out = lines(
        r#"
        json P = { n: int, label: str };
        let p: P = { n: 1, label: "one" };
        let d: json = { item: p, list: [p, p] };
        print("{}", d.item.n);
        print("{}", serialize(d));
        "#,
    );
    assert_eq!(
        out,
        [
            "1",
            r#"{"item":{"label":"one","n":1},"list":[{"label":"one","n":1},{"label":"one","n":1}]}"#
        ]
    );
}

#[test]
fn json_runtime_errors() {
    let cases = [
        ("let d: json = { a: 1 }; print(\"{}\", d.zzz);", "no field"),
        (
            "let d: json = { a: 1 }; print(\"{}\", d[\"zzz\"]);",
            "no field",
        ),
        ("let d: json = [1, 2]; print(\"{}\", d[5]);", "out of range"),
        (
            "let d: json = 5; print(\"{}\", d.x);",
            "cannot access field",
        ),
        ("let d: json = { a: 1 }; d.a.b = 2;", "cannot access field"),
        ("let d: json = {}; d.x.y = 1;", "no field"),
        ("let d: json = 5; d.push(1);", "cannot call `push`"),
        ("let d: json = 5; print(\"{}\", d.keys());", "not available"),
    ];
    for (src, needle) in cases {
        let err = run(src).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Runtime, "{src}");
        assert!(err.message.contains(needle), "{src}: {err}");
    }
}

// ---- type checking ---------------------------------------------------------------------

fn type_err(src: &str) -> String {
    let e = Engine::new()
        .compile(src)
        .expect_err("expected a type error");
    assert_eq!(e.kind, ErrorKind::Type, "{src}: {e}");
    e.message
}

#[test]
fn json_is_still_statically_typed_at_the_edges() {
    let cases = [
        (
            "let d: json = {}; let n: int = d.a;",
            "expected `int`, found `json`",
        ),
        (
            "let d: json = {}; let n: int = d.a + 1;",
            "cannot be applied",
        ),
        ("let d: json = {}; d.has(1);", "expected `str`"),
        ("let d: json = {}; d.nope();", "no method"),
        ("let d: json = {}; d.keys(1);", "expects 0"),
        ("let d: json = {}; let x: int = d[true];", "`int` or `str`"),
        ("const d: json = {}; d.x = 1;", "immutable"),
        ("const d: json = []; d.push(1);", "immutable"),
        ("const d: json = {}; d.remove(\"a\");", "immutable"),
        ("let s: str = \"x\"; print(\"{}\", s.keys());", "no method"),
        ("json_parse(1);", "expected `str`"),
        ("fn f() { } serialize(f());", "expected `json`"),
        ("let x: int = null;", "expected `int`, found `json`"),
    ];
    for (src, needle) in cases {
        let msg = type_err(src);
        assert!(
            msg.contains(needle),
            "{src}\n  wanted `{needle}`\n  got    `{msg}`"
        );
    }
}

#[test]
fn json_arrays_may_mix_types_but_typed_vectors_may_not() {
    assert!(
        Engine::new()
            .compile("let d: json = [1, \"a\", true, [null], {}];")
            .is_ok()
    );
    assert!(
        Engine::new()
            .compile("let d: json = { xs: [1, \"a\"] };")
            .is_ok()
    );
    assert!(Engine::new().compile("let d: json = [];").is_ok());
    assert!(
        Engine::new()
            .compile("let v: vec<int> = [1, \"a\"];")
            .is_err()
    );
}

// ---- host boundary ------------------------------------------------------------------------

#[test]
fn host_functions_can_take_and_return_maps() {
    let out = run_with(
        r#"
        let d: json = { a: 1, b: 2, c: 39 };
        print("{}", total(d));
        let made: json = make();
        print("{} {}", made.x, made.y);
        "#,
        |e| {
            e.register_fn("total", |m: HashMap<String, i64>| m.values().sum::<i64>());
            e.register_fn("make", || {
                let mut m = BTreeMap::new();
                m.insert("x".to_string(), 5_i64);
                m.insert("y".to_string(), 6_i64);
                m
            });
        },
    )
    .unwrap()
    .1;
    assert_eq!(out, ["42", "5 6"]);
}

#[test]
fn host_functions_can_take_a_whole_json_value() {
    let out = run_with(r#"print("{}", describe({ k: [1, 2] }));"#, |e| {
        e.register_fn("describe", |v: Value| v.to_json().unwrap_or_default());
    })
    .unwrap()
    .1;
    assert_eq!(out, [r#"{"k":[1,2]}"#]);
}
