mod common;

use common::lines;
use ntek::{Engine, ErrorKind};

const SCHEMAS: &str = r#"
    json Address = { city: str, zip: option<str> };
    json User = {
        name: str,
        age: int,
        score: float,
        tags: vec<str>,
        address: Address,
        nick: option<str>
    };
"#;

fn with_schemas(body: &str) -> String {
    format!("{SCHEMAS}\n{body}")
}

#[test]
fn deserialize_into_a_typed_object_and_serialize_it_back() {
    let out = lines(&with_schemas(
        r#"
        let text: str = `{"name":"Ann","age":30,"score":9,"tags":["a","b"],"address":{"city":"X"},"extra":true}`;
        if let ok(u) = deserialize<User>(text) {
            print("{} {} {}", u.name, u.age, u.score);
            print("{}", u.tags);
            print("{} {}", u.address.city, u.address.zip);
            print("{}", u.nick);
            print("{}", serialize(u));
        } else {
            print("failed");
        }
        "#,
    ));
    assert_eq!(
        out,
        [
            "Ann 30 9.0",
            r#"["a", "b"]"#,
            "X none",
            "none",
            r#"{"address":{"city":"X","zip":null},"age":30,"name":"Ann","nick":null,"score":9.0,"tags":["a","b"]}"#,
        ]
    );
}

#[test]
fn present_option_fields_decode_to_some() {
    let out = lines(&with_schemas(
        r#"
        let text: str = `{"name":"A","age":1,"score":1.5,"tags":[],"address":{"city":"c","zip":"123"},"nick":"Al"}`;
        if let ok(u) = deserialize<User>(text) {
            print("{} {}", u.nick, u.address.zip);
        }
        "#,
    ));
    assert_eq!(out, ["some(Al) some(123)"]);
}

#[test]
fn decode_errors_say_where_the_problem_is() {
    let out = lines(&with_schemas(
        r#"
        let cases: vec<str> = [
            `{"name":"Ann"}`,
            `{"name":1,"age":1,"score":1,"tags":[],"address":{"city":"x"}}`,
            `{"name":"A","age":1,"score":1,"tags":[1],"address":{"city":"x"}}`,
            `{"name":"A","age":1,"score":1,"tags":[],"address":{}}`,
            `{"name":"A","age":1.5,"score":1,"tags":[],"address":{"city":"x"}}`,
            `[1]`,
            `{`
        ];
        for text in cases {
            if let err(m) = deserialize<User>(text) { print("{}", m); }
        }
        "#,
    ));
    assert_eq!(out.len(), 7);
    assert_eq!(out[0], "$: missing field `age`");
    assert_eq!(out[1], "$.name: expected str, found int");
    assert_eq!(out[2], "$.tags[0]: expected str, found int");
    assert_eq!(out[3], "$.address: missing field `city`");
    assert_eq!(out[4], "$.age: expected int, found float");
    assert_eq!(out[5], "$: expected object `User`, found array");
    assert!(out[6].starts_with("invalid JSON"), "{}", out[6]);
}

#[test]
fn decode_converts_an_existing_json_value() {
    let out = lines(
        r#"
        json Item = { n: int };
        json Box = { id: int, items: vec<Item> };
        let d: json = { id: 7, items: [{ n: 1 }, { n: 2 }] };

        if let ok(b) = decode<Box>(d) {
            print("{} {}", b.id, b.items.len());
            print("{}", b.items[1].n);
        }
        if let ok(items) = decode<vec<Item>>(d.items) { print("{}", items.len()); }
        print("{}", decode<int>(d.id));
        print("{}", decode<str>(d.id));
        print("{}", decode<option<int>>(null));
        print("{}", decode<float>(d.id));
        "#,
    );
    assert_eq!(
        out,
        [
            "7 2",
            "2",
            "2",
            "ok(7)",
            "err($: expected str, found int)",
            "ok(none)",
            "ok(7.0)",
        ]
    );
}

#[test]
fn typed_values_serialize_and_round_trip() {
    let out = lines(&with_schemas(
        r#"
        let u: User = {
            name: "Bo", age: 3, score: 0.5, tags: ["x"],
            address: { city: "Y", zip: null }, nick: null
        };
        let text: str = serialize(u);
        print("{}", text);
        if let ok(back) = deserialize<User>(text) {
            print("{}", serialize(back) == text);
        }
        "#,
    ));
    assert_eq!(out.len(), 2);
    assert_eq!(out[1], "true");
}

#[test]
fn serialize_pretty_indents() {
    let out = lines(
        r#"
        let d: json = { a: [1, 2], b: { c: null }, e: [], f: {} };
        print("{}", serialize_pretty(d));
        print("{}", serialize_pretty(5));
        "#,
    );
    assert_eq!(
        out[0],
        "{\n  \"a\": [\n    1,\n    2\n  ],\n  \"b\": {\n    \"c\": null\n  },\n  \"e\": [],\n  \"f\": {}\n}"
    );
    assert_eq!(out[1], "5");
}

#[test]
fn printing_containers_shows_json() {
    let out = lines(
        r#"
        json P = { n: int, label: str };
        let p: P = { n: 1, label: "one" };
        let v: vec<P> = [p];
        print("{}", p);
        print("{}", v);
        "#,
    );
    assert_eq!(
        out,
        [
            r#"{"label": "one", "n": 1}"#,
            r#"[{"label": "one", "n": 1}]"#
        ]
    );
}

#[test]
fn decode_type_errors() {
    let engine = Engine::new();
    for (src, needle) in [
        ("decode<Nope>(1);", "unknown type"),
        ("deserialize<int>(5);", "expected `str`"),
        ("decode<result<int, str>>(1);", "cannot be decoded"),
        ("decode<void>(1);", "void"),
        (
            "let x: int = deserialize<int>(\"1\");",
            "expected `int`, found `result<int, str>`",
        ),
        ("fn decode() { }", "conflicts"),
        ("fn serialize() { }", "conflicts"),
        ("serialize();", "expects 1"),
    ] {
        let e = engine.compile(src).unwrap_err();
        assert_eq!(e.kind, ErrorKind::Type, "{src}: {e}");
        assert!(
            e.message.contains(needle),
            "{src}\n  wanted `{needle}`\n  got    `{}`",
            e.message
        );
    }
    assert!(
        engine
            .compile("let r: result<int, str> = deserialize<int>(\"5\");")
            .is_ok()
    );
}

#[test]
fn null_and_plain_values_fit_option_slots() {
    let out = lines(
        r#"
        let a: option<int> = null;
        let o: option<str> = "x";
        let f: option<float> = 2;
        let d: json = { x: null };
        print("{} {} {} {}", a, o, f, d.x);
        if let none = a { print("a is none"); }
        if let some(s) = o { print("o is {}", s); }

        fn pick(v: option<str> = null): str {
            if let some(s) = v { return s; }
            return "default";
        }
        print("{} {} {}", pick(), pick(null), pick("given"));
        "#,
    );
    assert_eq!(
        out,
        [
            "none some(x) some(2.0) null",
            "a is none",
            "o is x",
            "default default given"
        ]
    );
}

#[test]
fn option_fields_in_object_literals() {
    let out = lines(&with_schemas(
        r#"
        let u: User = {
            name: "Bo", age: 3, score: 1, tags: [],
            address: { city: "Y", zip: "9" }, nick: "Al"
        };
        print("{}", serialize(u));
        "#,
    ));
    assert_eq!(
        out,
        [
            r#"{"address":{"city":"Y","zip":"9"},"age":3,"name":"Bo","nick":"Al","score":1.0,"tags":[]}"#
        ]
    );
}
