mod common;

use common::{lines, run};
use ntek::{Engine, ErrorKind};

#[test]
fn iterate_vectors_and_json() {
    let out = lines(
        r#"
        let xs: vec<int> = [10, 20, 30];
        let sum: int = 0;
        for x in xs { sum += x; }
        print("{}", sum);

        for i, x in xs { print("{} {}", i, x); }

        let d: json = { b: 2, a: 1, list: [1, 2, 3] };
        for k, v in d { print("{} {}", k, v); }
        for item in d.list { print("{}", item); }
        "#,
    );
    assert_eq!(
        out,
        [
            "60",
            "0 10",
            "1 20",
            "2 30",
            "a 1",
            "b 2",
            "list [1, 2, 3]",
            "1",
            "2",
            "3"
        ]
    );
}

#[test]
fn typed_elements_keep_their_types() {
    let out = lines(
        r#"
        json P = { name: str, age: int };
        let ps: vec<P> = [{ name: "a", age: 1 }, { name: "b", age: 2 }];
        let total: int = 0;
        for p in ps { total += p.age; print("{}", p.name); }
        print("{}", total);
        "#,
    );
    assert_eq!(out, ["a", "b", "3"]);
}

#[test]
fn the_loop_sees_a_snapshot() {
    let out = lines(
        r#"
        let xs: vec<int> = [1, 2, 3];
        let n: int = 0;
        for x in xs { xs.push(x); n += 1; }
        print("{} {}", n, xs.len());
        "#,
    );
    assert_eq!(out, ["3 6"]);
}

#[test]
fn return_from_inside_a_loop() {
    let out = lines(
        r#"
        fn first_big(xs: vec<int>): int {
            for x in xs { if x > 15 { return x; } }
            return 0;
        }
        print("{} {}", first_big([10, 20, 30]), first_big([1]));
        "#,
    );
    assert_eq!(out, ["20 0"]);
}

#[test]
fn nested_loops_and_ranges_still_work() {
    let out = lines(
        r#"
        let grid: vec<vec<int>> = [[1, 2], [3, 4]];
        let sum: int = 0;
        for row in grid { for cell in row { sum += cell; } }
        for i in 0..2 { sum += i; }
        print("{}", sum);
        "#,
    );
    assert_eq!(out, ["11"]);
}

#[test]
fn loop_variables_are_immutable_and_must_be_distinct() {
    let engine = Engine::new();
    for (src, needle) in [
        (
            "let xs: vec<int> = [1]; for x in xs { x = 2; }",
            "immutable",
        ),
        (
            "let xs: vec<int> = [1]; for a, a in xs { }",
            "already declared",
        ),
        ("for x in 5 { }", "cannot iterate"),
        ("let s: str = \"ab\"; for c in s { }", "cannot iterate"),
        (
            "json P = { a: int }; let p: P = { a: 1 }; for k, v in p { }",
            "cannot iterate",
        ),
        ("let d: json = {}; for a, b, in d { }", ""),
    ] {
        let r = engine.compile(src);
        let e = match r {
            Err(e) if needle.is_empty() => {
                assert_eq!(e.kind, ErrorKind::Parse, "{src}");
                continue;
            }
            Err(e) => e,
            Ok(_) => panic!("expected an error for: {src}"),
        };
        assert_eq!(e.kind, ErrorKind::Type, "{src}: {e}");
        assert!(e.message.contains(needle), "{src}: {e}");
    }
}

#[test]
fn looping_over_the_wrong_kind_of_json_is_a_runtime_error() {
    for src in [
        "let d: json = { a: 1 }; for x in d { }",
        "let d: json = [1]; for k, v in d { }",
        "let d: json = 5; for x in d { }",
    ] {
        let err = run(src).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Runtime, "{src}");
        assert!(err.message.contains("cannot loop over"), "{src}: {err}");
    }
}
