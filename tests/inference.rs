mod common;

use common::{lines, run_with};
use ntek::{Engine, ErrorKind};

#[test]
fn types_are_inferred_from_the_initializer() {
    let out = lines(
        r####"
        let x = 50;
        let f = 2.5;
        let s = "hi";
        let b = true;
        let v = [1, 2, 3];
        let d = { a: 1 };
        let t = format("n={x}");
        const K = 10;
        print("{} {} {} {} {} {} {} {}", x, f, s, b, v, d, t, K);
        "####,
    );
    assert_eq!(out, [r#"50 2.5 hi true [1, 2, 3] {"a": 1} n=50 10"#]);
}

#[test]
fn an_inferred_variable_keeps_its_type() {
    let engine = Engine::new();
    for (src, needle) in [
        ("let x = 5; x = 2.5;", "expected `int`, found `float`"),
        ("let x = 5; x = \"s\";", "expected `int`, found `str`"),
        ("let s = \"a\"; s = 1;", "expected `str`"),
        ("const K = 1; K = 2;", "immutable"),
        ("let v = [1]; v.push(\"x\");", "push argument"),
        ("let x = 5; let y: str = x;", "expected `str`, found `int`"),
        ("let e = [];", "empty vector"),
        ("fn f() { } let r = f();", "cannot infer"),
    ] {
        let e = engine.compile(src).unwrap_err();
        assert_eq!(e.kind, ErrorKind::Type, "{src}: {e}");
        assert!(e.message.contains(needle), "{src}: {e}");
    }
}

#[test]
fn inference_works_with_calls_operators_and_options() {
    let out = run_with(
        r####"
        fn two(): int { return 2; }
        let a = two();
        a += 1;
        let h = a / 2.0;
        let c = a > 2 ? "big" : "small";
        let m = maybe(3);
        if let some(n) = m { print("got {}", n); }
        let g = a + two();
        let n = null;
        n = 5;
        print("{} {} {} {} {}", a, h, c, g, n);
        "####,
        |e| {
            e.register_fn("maybe", |x: i64| if x > 0 { Some(x) } else { None });
        },
    )
    .unwrap()
    .1;
    assert_eq!(out, ["got 3", "3 1.5 big 5 5"]);
}

#[test]
fn an_inferred_object_is_dynamic_json() {
    let out = lines(
        r#"
        let d = { a: 1 };
        d.b = [1, "x"];
        d["c"] = null;
        print("{}", serialize(d));
        "#,
    );
    assert_eq!(out, [r#"{"a":1,"b":[1,"x"],"c":null}"#]);
}

#[test]
fn inference_inside_functions_and_loops() {
    let out = lines(
        r#"
        fn f(): int { let t = 5; return t * 2; }
        let items = ["a", "b"];
        let n = 0;
        for it in items { n += 1; }
        print("{} {}", f(), n);
        "#,
    );
    assert_eq!(out, ["10 2"]);
}
