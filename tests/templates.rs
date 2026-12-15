//! Templates in ntek: backtick strings are multi-line template strings
//! (there is no `"""` syntax) and interpolate `${expr}` (JS-style)
//! directly, wherever a string expression is allowed. Braces are
//! otherwise literal text — embedded JS/JSON needs no escaping — and no
//! escapes are processed; a literal `${` cannot be written directly
//! (`$${x}` is a literal `$` followed by the value of x). Separately,
//! `print`/`format` string literals (`"..."`) use Rust-style `{}` /
//! `{name}` placeholders (not `%`); see `tests/format.rs`. A backtick
//! template cannot contain another backtick template inside an
//! interpolation.

mod common;

use common::{lines, run};
use ntek::{Engine, ErrorKind};

#[test]
fn the_basic_example() {
    let out = lines(
        r####"
        let value: str = "hello";
        let literal: str = `hello ${value}`;
        print("{}", literal);
        "####,
    );
    assert_eq!(out, ["hello hello"]);
}

#[test]
fn any_expression_can_be_embedded() {
    // Arbitrary expressions go in as `{}` arguments; `{name}` / `{a.b}`
    // embed a variable or field path directly.
    let out = lines(
        r####"
        let n: int = 5;
        let f: float = 2;
        let b: bool = true;
        print("sum = {}, big = {}", 1 + 2, n > 3 ? "yes" : "no");
        print("{} {} {}", n, f, b);
        print("{}", {a: 7}.a);

        json User = { name: str };
        let u: User = { name: "Zed" };
        print("hi {u.name}!");
        "####,
    );
    assert_eq!(out, ["sum = 3, big = yes", "5 2.0 true", "7", "hi Zed!"]);
}

#[test]
fn backtick_assignment_interpolates() {
    // The motivating case: build a multi-line string with a value spliced in.
    let out = lines(
        r####"let data = 12;
let result = `
console.log(${data})
`;
print(result);
print(`sum=${1 + 2} big=${data > 3 ? "yes" : "no"} obj=${ {a: 7}.a } quoted=${serialize("x")}`);
print(`literal braces {not interp} and dollar $${data} and $5`);"####,
    );
    assert_eq!(
        out,
        [
            "\nconsole.log(12)\n",
            "sum=3 big=yes obj=7 quoted=\"x\"",
            "literal braces {not interp} and dollar $12 and $5",
        ]
    );
}

#[test]
fn containers_embed_as_json() {
    let out = lines(
        r####"
        let d: json = { a: [1, "x"], b: null };
        let v: vec<str> = ["a", "b"];
        print("data={} list={}", d, v);
        "####,
    );
    assert_eq!(out, [r#"data={"a": [1, "x"], "b": null} list=["a", "b"]"#]);
}

#[test]
fn building_a_json_payload_with_doubled_braces() {
    let out = lines(
        r####"
        let id: int = 7;
        let name: str = "Ann \"the\" Great";
        let body: str = `{"id": ${id}, "name": ${serialize(name)}}`;
        print("{}", body);
        if let ok(d) = json_parse(body) {
            print("{} {}", d.id, d.name);
        } else {
            print("invalid");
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
fn text_is_verbatim() {
    // Backtick strings are raw: no escapes, quotes and newlines stay as-is.
    let out = lines(
        r####"
        print(`line1
line2 \n stays`);
        print(`she said "hi" `);
        print(`{"k": 1}`);
        let e: str = ``;
        print("[{}]", e);
        "####,
    );
    assert_eq!(
        out,
        [
            "line1\nline2 \\n stays",
            "she said \"hi\" ",
            "{\"k\": 1}",
            "[]"
        ]
    );
}

#[test]
fn a_lone_template_passed_to_print_has_no_placeholders() {
    // The string built by `format` is a plain value: `print` does not
    // re-scan it, so a `%` (or any text) inside it is printed as-is.
    let out = lines(
        r####"
        let n: int = 5;
        print(format(`100% of ${n}`));
        print("{} -> {}", format(`a${n}`), n);
        print("100%");
        "####,
    );
    assert_eq!(out, ["100% of 5", "a5 -> 5", "100%"]);
}

#[test]
fn templates_are_strings() {
    let out = lines(
        r####"
        fn greet(name: str): str { return `Hello, ${name}!`; }
        let s: str = greet("Ann") + " " + format("{}", 1 + 1);
        print("{}", s);
        "####,
    );
    assert_eq!(out, ["Hello, Ann! 2"]);
}

#[test]
fn template_errors() {
    // lexing: unterminated backtick string
    let err = run("let s: str = `abc;").unwrap_err();
    assert_eq!(err.kind, ErrorKind::Lex);
    // parsing: an unsupported placeholder is not a variable/path/`{}`
    let err = run("print(\"{1 +}\");").unwrap_err();
    assert_eq!(err.kind, ErrorKind::Parse);
    // parsing: malformed/interrupted interpolations in backtick templates
    for src in [
        "let s: str = `abc ${x`;",
        "let s: str = `abc ${}`;",
        "let s: str = `abc ${1 +}`;",
        "let s: str = `abc ${1 2}`;",
    ] {
        let err = run(src).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Parse, "{src}");
    }
    // lone braces/dollars are ordinary text now
    assert!(run("let s: str = `abc {x} } $ $$` ; print(s);").is_ok());

    // type checking
    let engine = Engine::new();
    for (src, needle) in [
        ("let s: str = `${nope}`;", "undefined variable"),
        (
            "fn f() { } let s: str = `${f()}`;",
            "cannot interpolate a `void`",
        ),
        (
            "fn f() { } print(\"{}\", f());",
            "cannot interpolate a `void`",
        ),
        ("let n: int = `x`;", "expected `int`, found `str`"),
    ] {
        let e = engine.compile(src).unwrap_err();
        assert_eq!(e.kind, ErrorKind::Type, "{src}");
        assert!(e.message.contains(needle), "{src}: {e}");
    }
}

#[test]
fn error_positions_point_inside_the_interpolation() {
    let src = "let s: str = format(\"abc {nope} def\");";
    let e = Engine::new().compile(src).unwrap_err();
    let span = e.span.expect("span");
    assert_eq!(&src[span.start..span.end], "{nope}");
    assert_eq!(span.line, 1);

    // in a backtick template the span is the expression itself, even on
    // a later line of a multi-line template
    let src = "let s: str = `abc\ndef ${nope} ghi`;";
    let e = Engine::new().compile(src).unwrap_err();
    let span = e.span.expect("span");
    assert_eq!(&src[span.start..span.end], "nope");
    assert_eq!(span.line, 2);
}

#[test]
fn multiline_template_for_embedding_code() {
    let out = lines(
        r####"let d: int = 10;
let js: str = `
const x = 10 + ${d};
console.log(x)
`;
print(js);"####,
    );
    // the newline after the opening backtick is kept (unlike a
    // heredoc-style template), and the final one before the closing
    // backtick is kept too
    assert_eq!(out, ["\nconst x = 10 + 10;\nconsole.log(x)\n"]);
}

#[test]
fn printing_a_string_variable_does_not_treat_percent_as_a_placeholder() {
    let out = lines(
        r####"
        let s: str = `x % 2 == 0 ? "even" : "odd" `;
        print(s);
        print("literals still use %: {}", 1);
        "####,
    );
    assert_eq!(
        out,
        [r#"x % 2 == 0 ? "even" : "odd" "#, "literals still use %: 1"]
    );
}

#[test]
fn windows_line_endings_are_normalised_inside_templates() {
    let src = "let s: str = `\r\na\r\nb\r\n`;\nlet t: str = `x\r\ny`;\nprint(s);\nprint(t);";
    let out = lines(src);
    assert_eq!(out, ["\na\nb\n", "x\ny"]);
}
