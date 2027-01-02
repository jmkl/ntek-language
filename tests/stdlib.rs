mod common;

use common::{Outcome, lines, run, run_with};
use ntek::{Engine, ErrorKind, Limits};

#[test]
fn string_methods() {
    let out = lines(
        r####"
        let s = "  Hello, World  ";
        print("[{}]", s.trim());
        print("{} {}", s.trim().len(), s.len());
        print("{} {}", "abc".to_upper(), "ABC".to_lower());
        print("{} {} {}", "hello".contains("ell"), "hello".starts_with("he"), "hello".ends_with("lo"));
        print("{} {}", "hello".find("l"), "hello".find("z"));
        print("{}", "a-b-c".replace("-", "+"));
        print("{}", "a,b,,c".split(","));
        print("{}", "héllo".slice(1, 3));
        print("{}", "ab".repeat(3));
        print("{}", "héllo".chars());
        print("{} {} {}", "42".to_int(), "x".to_int(), " 7 ".to_int());
        print("{} {}", "2.5".to_float(), "nope".to_float());
        print("{} {} {}", "héllo".len(), "".is_empty(), "a".is_empty());
        print("[{}] [{}]", "  x ".trim_start(), "  x ".trim_end());
        print("{} {}", "abc".slice(-5, 2), "abc".slice(2, 1));
        "####,
    );
    assert_eq!(
        out,
        [
            "[Hello, World]",
            "12 16",
            "ABC abc",
            "true true true",
            "some(2) none",
            "a+b+c",
            r#"["a", "b", "", "c"]"#,
            "él",
            "ababab",
            r#"["h", "é", "l", "l", "o"]"#,
            "some(42) none some(7)",
            "some(2.5) none",
            "5 true false",
            "[x ] [  x]",
            "ab ",
        ]
    );
}

#[test]
fn char_classification_methods() {
    let out = lines(
        r####"
        print("{} {} {} {}", '5'.is_digit(), 'a'.is_alphabet(), '7'.is_alnum(), ' '.is_whitespace());
        print("{} {}", 'A'.is_upper(), 'a'.is_lower());
        print("{} {} {} {}", "".is_digit(), "ab".is_digit(), "55".is_digit(), "٣".is_digit());
        print("{} {}", 'é'.is_alphabet(), '²'.is_alnum());
        let word: str = "Gr0up 7";
        let letters: int = 0;
        let digits: int = 0;
        let spaces: int = 0;
        for i in 0..word.len() {
            let c: str = word[i];
            if c.is_alphabet() { letters += 1; }
            if c.is_digit() { digits += 1; }
            if c.is_whitespace() { spaces += 1; }
        }
        print("{} {} {}", letters, digits, spaces);
        "####,
    );
    assert_eq!(
        out,
        [
            "true true true true",
            "true true",
            "false false false false",
            "true true",
            "4 2 1",
        ]
    );
}

#[test]
fn vec_methods() {
    let out = lines(
        r####"
        let v = [3, 1, 2];
        v.push(5);
        print("{} {}", v.pop(), v);
        v.sort();
        print("{}", v);
        v.reverse();
        print("{}", v);
        v.insert(1, 9);
        print("{}", v);
        print("{}", v.remove(0));
        print("{}", v);
        print("{} {}", v.contains(2), v.contains(7));
        print("{} {}", v.index_of(2), v.index_of(7));
        print("{} {}", v.first(), v.last());
        print("{} {}", v.get(1), v.get(10));
        print("{}", v.slice(1, 99));
        print("{}", v.is_empty());

        let words = ["b", "a", "c"];
        words.sort();
        print("{}", words.join("-"));

        let n = [1, 2];
        n.extend([3, 4]);
        print("{}", n);
        n.clear();
        print("{} {}", n.len(), n.is_empty());

        let fl = [2.5, 1];
        fl.sort();
        print("{}", fl);
        print("{}", [1, 2, 3].join(", "));

        // Higher-order methods chain; the free-function forms agree.
        let a: vec<str> = ["some", "other", "something"];
        print("{}", a.filter(|x| x.contains("some")));
        print("{}", a.map(|x| x.len()));
        print("{}", a.map(|x| x.len()).fold(0, |acc, n| acc + n));
        print("{}", a.sort_by(|x| -x.len()));
        print("{}", filter(a, |x| x.contains("some")));
        // They never change the receiver.
        print("{}", a);
        "####,
    );
    assert_eq!(
        out,
        [
            "some(5) [3, 1, 2]",
            "[1, 2, 3]",
            "[3, 2, 1]",
            "[3, 9, 2, 1]",
            "3",
            "[9, 2, 1]",
            "true false",
            "some(1) none",
            "some(9) some(1)",
            "some(2) none",
            "[2, 1]",
            "false",
            "a-b-c",
            "[1, 2, 3, 4]",
            "0 true",
            "[1.0, 2.5]",
            "1, 2, 3",
            r#"["some", "something"]"#,
            "[4, 5, 9]",
            "18",
            r#"["something", "other", "some"]"#,
            r#"["some", "something"]"#,
            r#"["some", "other", "something"]"#,
        ]
    );
}

#[test]
fn json_values_and_nested_collections() {
    let out = lines(
        r#"
        let d = { b: 2, a: 1 };
        print("{} {}", d.keys(), d.values());
        let grid = [[3, 1], [2]];
        grid[0].sort();
        grid[1].push(7);
        print("{}", grid);
        "#,
    );
    assert_eq!(out, [r#"["a", "b"] [1, 2]"#, "[[1, 3], [2, 7]]"]);
}

#[test]
fn math_functions() {
    let out = lines(
        r#"
        print("{} {} {}", abs(-5), abs(-2.5), min(3, 7));
        print("{} {} {}", max(3, 7.5), floor(2.7), ceil(2.1));
        print("{} {} {}", round(2.5), round(-2.5), sqrt(16));
        print("{} {}", pow(2, 10), str(42) + "!");
        print("{}", str(1.5) + str(true) + str([1, 2]));
        "#,
    );
    assert_eq!(
        out,
        [
            "5 2.5 3",
            "7.5 2 3",
            "3 -3 4.0",
            "1024.0 42!",
            "1.5true[1, 2]"
        ]
    );
}

#[test]
fn math_names_can_be_shadowed_but_core_names_cannot() {
    let out = lines("fn max(a: int, b: int): int { return a; } print(\"{}\", max(1, 9));");
    assert_eq!(out, ["1"]);

    let out = run_with(r#"print("{}", min(2, 3));"#, |e| {
        e.register_fn("min", |a: i64, b: i64| a + b);
    })
    .unwrap()
    .1;
    assert_eq!(out, ["5"]);

    let e = Engine::new()
        .compile("fn str(x: int): str { return \"\"; }")
        .unwrap_err();
    assert!(e.message.contains("conflicts"), "{e}");
}

#[test]
fn encoding_and_random_helpers() {
    let out = lines(
        r#"
        print(base64_encode("hello"));
        print(base64_decode("aGVsbG8="));
        print(base64_decode("!!"));
        print(hex_encode("hi"));
        print(hex_decode("6869"));
        print(hex_decode("686"));
        print(utf8_bytes("hé"));
        print(utf8_from_bytes([104, 105]));
        print(utf8_from_bytes([255]));

        let v = [3, 1, 2];
        v.shuffle();
        v.sort();
        print(v);
        let c = v.choice();
        print(match c { some(_) => true, none => false });
        let empty: vec<int> = [];
        print(empty.choice());

        let n = rand_range(10, 20);
        print(n >= 10 && n < 20);
        let f = rand_float(0.0, 1.0);
        print(f >= 0.0 && f < 1.0);
        "#,
    );
    assert_eq!(
        out,
        [
            "aGVsbG8=",
            "ok(hello)",
            "err(base64: invalid character `!`)",
            "6869",
            "ok(hi)",
            "err(hex: odd number of digits)",
            "[104, 195, 169]",
            "ok(hi)",
            "err(bytes are not valid UTF-8)",
            "[1, 2, 3]",
            "true",
            "none",
            "true",
            "true",
        ]
    );

    // An empty range is a runtime error, not a panic.
    let err = run(r#"rand_range(5, 5);"#).unwrap_err();
    assert!(err.message.contains("min < max"), "{err}");
}

#[test]
fn type_errors() {
    let engine = Engine::new();
    for (src, needle) in [
        ("\"abc\".nope();", "no method"),
        ("\"a\".repeat(\"x\");", "expected `int`"),
        ("\"a\".split();", "expects 1"),
        ("\"a\".len(1);", "expects 0"),
        ("let b = [true]; b.sort();", "`sort` needs"),
        ("const v = [1]; v.pop();", "immutable"),
        ("let v = [1]; v.join(1);", "expected `str`"),
        ("let v = [1]; v.push(1, 2);", "expects 1"),
        ("let v = [\"a\"]; v.contains(1);", "expected `str`"),
        (
            "let v = [1]; let x: str = v.first();",
            "expected `str`, found `option<int>`",
        ),
        ("abs(\"x\");", "expects numbers"),
        ("sqrt();", "expects 1"),
        ("let x: int = max(1, 2.5);", "expected `int`, found `float`"),
        ("let d = {}; d.sort();", "no method"),
        ("str();", "expects 1"),
    ] {
        let e = engine.compile(src).unwrap_err();
        assert_eq!(e.kind, ErrorKind::Type, "{src}: {e}");
        assert!(
            e.message.contains(needle),
            "{src}\n  wanted `{needle}`\n  got    `{}`",
            e.message
        );
    }
}

fn limited(src: &str, limits: Limits) -> Outcome {
    run_with(src, move |e| {
        e.set_limits(limits);
        e.on_print(|_| {});
    })
}

#[test]
fn runtime_errors() {
    for (src, needle) in [
        ("print(\"{}\", sqrt(0 - 1));", "negative"),
        ("let s = \"x\".replace(\"\", \"y\");", "non-empty"),
        ("let s = \"a,b\".split(\"\");", "non-empty separator"),
        ("let s = \"x\".repeat(0 - 1);", "0 or more"),
        ("let v = [1]; v.remove(5);", "out of range"),
        ("let v = [1]; v.insert(9, 1);", "out of range"),
        ("let v = [1]; v.remove(0 - 1);", "out of range"),
    ] {
        let err = run(src).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Runtime, "{src}");
        assert!(err.message.contains(needle), "{src}: {err}");
    }
}

#[test]
fn the_standard_library_respects_the_limits() {
    let limits = Limits {
        max_string_len: 100,
        max_collection_len: 5,
        ..Limits::default()
    };
    for (src, needle) in [
        (r#"let s = "ab".repeat(1000000000);"#, "string is longer"),
        (
            r#"let s = "x".repeat(60); let t = s.replace("x", "yy");"#,
            "string is longer",
        ),
        (
            r#"let p = "a,b,c,d,e,f,g".split(",");"#,
            "more than 5 items",
        ),
        (r#"let c = "abcdefgh".chars();"#, "more than 5 items"),
        (
            r#"let v = [""]; for i in 0..30 { v.push("0123456789"); } let j = v.join("-");"#,
            "more than 5 items",
        ),
        (
            r#"let v = [1]; while true { v.push(1); }"#,
            "more than 5 items",
        ),
        (
            r#"let v = [1, 2, 3]; v.extend([4, 5, 6]);"#,
            "more than 5 items",
        ),
        (
            r#"let v = [1, 2, 3, 4, 5]; v.insert(0, 9);"#,
            "more than 5 items",
        ),
    ] {
        let err = limited(src, limits).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Runtime, "{src}");
        assert!(err.message.contains(needle), "{src}: {err}");
    }

    // join checks the text length
    let limits = Limits {
        max_string_len: 100,
        ..Limits::default()
    };
    let err = limited(
        r#"let v = [""]; for i in 0..30 { v.push("0123456789"); } let j = v.join("-");"#,
        limits,
    )
    .unwrap_err();
    assert!(err.message.contains("string is longer"), "{err}");
}
