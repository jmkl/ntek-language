mod common;

use common::{lines, run};
use ntek::{Engine, ErrorKind};

#[test]
fn print_uses_rust_style_placeholders() {
    let out = lines(
        r#"
        let name = "Ann";
        let n = 5;
        print("hello {name}");
        print("{} + {} = {}", 1, 2, 1 + 2);
        print("{name} is {n} years old");
        print("{{braces}} and {n}");
        print("100%");
        print("{}", [1, 2]);
        print("tab\there {}", 1);
        "#,
    );
    assert_eq!(
        out,
        [
            "hello Ann",
            "1 + 2 = 3",
            "Ann is 5 years old",
            "{braces} and 5",
            "100%",
            "[1, 2]",
            "tab\there 1",
        ]
    );
}

#[test]
fn placeholder_specs_pad_align_and_truncate() {
    let out = lines(
        r#"
        let s = "ab";
        print("[{:>5}]", s);
        print("[{:<5}]", s);
        print("[{:^5}]", s);
        print("[{:05}]", 42);
        print("[{:+}]", 5);
        print("[{:+}]", -5);
        print("[{:.2}]", 3.14159);
        print("[{:.3}]", "hello");
        print("[{:6}|{:6}]", "ab", 42);
        let user = { name: "ntek" };
        print("[{:>8}]", user.name);
        print("[{:*^8}]", "hi");
        print(format("{:^7}", "x"));
        "#,
    );
    assert_eq!(
        out,
        [
            "[   ab]",
            "[ab   ]",
            "[ ab  ]",
            "[00042]",
            "[+5]",
            "[-5]",
            "[3.14]",
            "[hel]",
            "[ab    |    42]",
            "[    ntek]",
            "[***hi***]",
            "   x   ",
        ]
    );
}

#[test]
fn placeholder_spec_errors() {
    // Precision is for floats and strings only.
    let e = run(r#"print("{:.2}", 42);"#).unwrap_err();
    assert_eq!(e.kind, ErrorKind::Runtime);
    assert!(
        e.message.contains("precision applies to floats and strings"),
        "{e}"
    );
    // Sign is for numbers only.
    let e = run(r#"print("{:+}", "s");"#).unwrap_err();
    assert!(e.message.contains("sign applies to numbers"), "{e}");
    // Bad spec syntax is a parse error.
    let e = run(r#"print("{:x}", 1);"#).unwrap_err();
    assert_eq!(e.kind, ErrorKind::Parse);
    assert!(e.message.contains("bad format spec"), "{e}");
    // Padding is bounded.
    let e = run(r#"print("{:999999999}", 1);"#).unwrap_err();
    assert_eq!(e.kind, ErrorKind::Parse);
    assert!(e.message.contains("too large"), "{e}");
    // Text at least as wide as the spec is never touched.
    let out = lines(r#"print("[{:>2}]", "toolong");"#);
    assert_eq!(out, ["[toolong]"]);
}

#[test]
fn placeholders_can_name_variables_and_field_paths() {
    let out = lines(
        r#"
        let user = { name: "Zed", address: { city: "Oslo" } };
        print("{user.name} lives in {user.address.city}");
        json P = { n: str };
        let p: P = { n: "typed" };
        print("{p.n}");
        print("{} and {user.name}", 1 + 1);
        "#,
    );
    assert_eq!(out, ["Zed lives in Oslo", "typed", "2 and Zed"]);
}

#[test]
fn format_builds_a_string() {
    let out = lines(
        r#"
        let value = "hello";
        let s = format("{value} world");
        print(s);
        let msg = format("{} and {}", 1, "two");
        print(msg);
        print(format("{}", 3).len());
        "#,
    );
    assert_eq!(out, ["hello world", "1 and two", "1"]);
}

#[test]
fn backtick_strings_work_as_multi_line_format_strings() {
    let out = lines(
        r####"let d = 10;
let js = format(`
const x = 10 + ${d};
console.log(x)
`);
print(js);"####,
    );
    assert_eq!(out, ["\nconst x = 10 + 10;\nconsole.log(x)\n"]);
}

#[test]
fn building_a_json_payload() {
    let out = lines(
        r####"
        let id = 7;
        let name = "Ann \"the\" Great";
        let body = `{"id": ${id}, "name": ${serialize(name)}}`;
        print(body);
        if let ok(d) = json_parse(body) {
            print("{} {}", d.id, d.name);
        }
        "####,
    );
    assert_eq!(
        out,
        [
            r#"{"id": 7, "name": "Ann \"the\" Great"}"#,
            r#"7 Ann "the" Great"#,
        ]
    );
}

#[test]
fn printing_a_value_prints_it_as_is() {
    let out = lines(
        r#"
        let s = "100% {not a placeholder}";
        print(s);
        print(5);
        print(true);
        print([1, 2]);
        print(2.5);
        "#,
    );
    assert_eq!(
        out,
        ["100% {not a placeholder}", "5", "true", "[1, 2]", "2.5"]
    );
}

#[test]
fn arguments_are_evaluated_once_in_order() {
    let out = lines(
        r#"
        let v = [1, 2, 3];
        print("{} {} {}", v.pop(), v.pop(), v.len());
        "#,
    );
    assert_eq!(out, ["some(3) some(2) 1"]);
}

#[test]
fn format_errors_point_into_the_literal() {
    let src = "print(\"ab {nope}\");";
    let e = Engine::new().compile(src).unwrap_err();
    assert_eq!(e.kind, ErrorKind::Type);
    let span = e.span.expect("span");
    assert_eq!(&src[span.start..span.end], "{nope}");

    let src = "print(\"ab {} {}\", 1);";
    let e = Engine::new().compile(src).unwrap_err();
    assert_eq!(e.kind, ErrorKind::Parse);
    let span = e.span.expect("span");
    assert_eq!(&src[span.start..span.end], "{}");
}

#[test]
fn the_output_is_limited_like_everything_else() {
    let err = run(r#"let s = "x".repeat(20000000); print("{s}{s}");"#).unwrap_err();
    assert_eq!(err.kind, ntek::ErrorKind::Runtime);
    assert!(err.message.contains("longer"), "{err}");
}
