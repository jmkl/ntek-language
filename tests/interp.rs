mod common;

use common::{lines, run, run_with};
use ntek::{Engine, ErrorKind, Value};

#[test]
fn hello_world() {
    assert_eq!(lines(r#"print("Hello, {}!", "world");"#), ["Hello, world!"]);
}

#[test]
fn arithmetic_and_precedence() {
    let out = lines(
        r#"
        print("{}", 1 + 2 * 3);
        print("{}", (1 + 2) * 3);
        print("{}", 7 / 2);
        print("{}", 7 % 3);
        print("{}", 7 / 2.0);
        print("{}", -5 + 2);
        "#,
    );
    assert_eq!(out, ["7", "9", "3", "1", "3.5", "-3"]);
}

#[test]
fn int_converts_to_float_where_float_is_expected() {
    let out = lines(
        r#"
        let r: float = 7 / 2;
        let a: float = 2;
        print("{}", r);
        print("{}", a * 2);
        print("{}", true ? 1 : 2.5);
        "#,
    );
    assert_eq!(out, ["3.0", "4.0", "1.0"]);
}

#[test]
fn strings() {
    let out = lines(
        r#"
        let s: str = "a" + "b";
        print("{}", s);
        print("{}", "x" < "y");
        let m: str = `l1
l2`;
        print("{}", m);
        print("100%");
        "#,
    );
    assert_eq!(out, ["ab", "true", "l1\nl2", "100%"]);
}

#[test]
fn loops_and_branches() {
    let out = lines(
        r#"
        let total: int = 0;
        for i in 1..=10 { total += i; }
        print("{}", total);

        for i in 0..3 { print("{}", i); }
        for i in 5..5 { print("never"); }

        let n: int = 0;
        while n < 3 { n += 1; }
        print("{}", n);

        if n == 4 { print("four"); }
        else if n == 3 { print("three"); }
        else { print("other"); }
        "#,
    );
    assert_eq!(out, ["55", "0", "1", "2", "3", "three"]);
}

#[test]
fn functions_recursion_and_forward_calls() {
    let out = lines(
        r#"
        print("{}", twice(4));
        print("{}", fib(15));

        fn twice(x: int): int { return x * 2; }
        fn fib(n: int): int {
            if n < 2 { return n; }
            return fib(n - 1) + fib(n - 2);
        }
        "#,
    );
    assert_eq!(out, ["8", "610"]);
}

#[test]
fn default_arguments_are_evaluated_at_call_time() {
    let out = lines(
        r#"
        let base: int = 1;
        fn f(x: int = base): int { return x; }
        fn g(a: int, b: int = 10): int { return a + b; }
        print("{}", f());
        base = 5;
        print("{}", f());
        print("{} {}", g(1), g(1, 2));
        "#,
    );
    assert_eq!(out, ["1", "5", "11 3"]);
}

#[test]
fn globals_are_visible_and_mutable_from_functions() {
    let out = lines(
        r#"
        let counter: int = 0;
        const STEP: int = 2;
        fn inc() { counter += STEP; }
        inc();
        inc();
        print("{}", counter);
        "#,
    );
    assert_eq!(out, ["4"]);
}

#[test]
fn block_scoping_and_shadowing() {
    let out = lines(
        r#"
        let x: int = 1;
        { let x: int = 2; print("{}", x); }
        print("{}", x);
        "#,
    );
    assert_eq!(out, ["2", "1"]);
}

#[test]
fn vectors() {
    let out = lines(
        r#"
        let v: vec<int> = [1, 2, 3];
        v.push(4);
        v[0] = 10;
        v[1] += 5;
        print("{}", v);
        print("{} {}", v.len(), v[3]);

        let w: vec<float> = [1, 2.5];
        print("{}", w);

        let nested: vec<vec<int>> = [[1, 2], [3]];
        nested[1].push(9);
        print("{}", nested);
        "#,
    );
    assert_eq!(
        out,
        ["[10, 7, 3, 4]", "4 4", "[1.0, 2.5]", "[[1, 2], [3, 9]]"]
    );
}

#[test]
fn values_are_copied_into_functions() {
    let out = lines(
        r#"
        fn bump(v: vec<int>) { v.push(99); }
        let a: vec<int> = [1];
        bump(a);
        print("{}", a.len());
        "#,
    );
    assert_eq!(out, ["1"]);
}

#[test]
fn named_objects() {
    let out = lines(
        r#"
        json Person = { name: str, age: int };
        let p: Person = { name: "Ann", age: 30 };
        p.age = 31;
        p.age += 1;
        print("{} {}", p.name, p.age);
        print("{}", typeof(p.age) == int);

        let people: vec<Person> = [p, { name: "Bob", age: 5 }];
        people[1].age = 6;
        print("{}", people[1].age);
        print("{}", p);
        "#,
    );
    assert_eq!(
        out,
        ["Ann 32", "true", "6", r#"{"age": 32, "name": "Ann"}"#]
    );
}

#[test]
fn dynamic_json_objects() {
    let out = lines(
        r#"
        let d: json = { a: 1, nested: { b: "x" } };
        print("{}", d.a);
        print("{}", d.nested.b);
        d.c = 3;
        print("{}", d.c);
        "#,
    );
    assert_eq!(out, ["1", "x", "3"]);
}

#[test]
fn missing_dynamic_field_is_a_runtime_error() {
    let err = run(r#"let d: json = { a: 1 }; print("{}", d.zzz);"#).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Runtime);
    assert!(err.message.contains("no field"));
}

#[test]
fn logical_operators_short_circuit() {
    let out = lines(
        r#"
        let z: int = 0;
        if z != 0 && 10 / z > 1 { print("a"); } else { print("b"); }
        if z == 0 || 10 / z > 1 { print("c"); }
        "#,
    );
    assert_eq!(out, ["b", "c"]);
}

#[test]
fn typeof_and_conversions() {
    let out = lines(
        r#"
        let x: int = 3;
        if typeof(x) == int { print("int"); }
        if typeof(x) == float { print("float?!"); }
        let y: float = 1.5;
        print("{}", typeof(y));
        print("{} {}", int(3.9), float(2));
        "#,
    );
    assert_eq!(out, ["int", "float", "3 2.0"]);
}

#[test]
fn option_and_result_pattern_matching_with_host_functions() {
    let out = run_with(
        r#"
        if let some(v) = maybe(4) { print("got {}", v); } else { print("none"); }
        if let some(v) = maybe(0) { print("got {}", v); } else { print("none"); }
        if let none = maybe(0) { print("is none"); }
        if let ok(n) = parse("42") { print("ok {}", n); }
        if let err(m) = parse("zz") { print("err {}", m); }
        "#,
        |e| {
            e.register_fn("maybe", |x: i64| if x > 0 { Some(x * 2) } else { None });
            e.register_fn("parse", |s: String| {
                s.parse::<i64>().map_err(|e| e.to_string())
            });
        },
    )
    .unwrap()
    .1;
    assert_eq!(
        out,
        [
            "got 8",
            "none",
            "is none",
            "ok 42",
            "err invalid digit found in string"
        ]
    );
}

#[test]
fn host_function_calls() {
    let out = run_with(
        r#"
        let x: int = add(1, 2);
        let f: float = half(5);
        print("{} {}", x, f);
        "#,
        |e| {
            e.register_fn("add", |a: i64, b: i64| a + b);
            e.register_fn("half", |x: f64| x / 2.0);
        },
    )
    .unwrap()
    .1;
    assert_eq!(out, ["3 2.5"]);
}

#[test]
fn top_level_return_value_reaches_the_host() {
    let (value, _) = run("return 1 + 2;").unwrap();
    assert_eq!(value, Value::Int(3));
}

#[test]
fn runtime_errors_are_structured() {
    let cases = [
        ("let z: int = 0; let a: int = 1 / z;", "division by zero"),
        (
            "let a: int = 9223372036854775807; let b: int = a + 1;",
            "overflow",
        ),
        (
            "let v: vec<int> = [1]; let i: int = 5; print(\"{}\", v[i]);",
            "out of range",
        ),
        (
            "let v: vec<int> = [1]; let i: int = 0 - 1; print(\"{}\", v[i]);",
            "out of range",
        ),
        (
            "fn f(n: int): int { return f(n + 1); } print(\"{}\", f(0));",
            "call stack overflow",
        ),
    ];
    for (src, needle) in cases {
        let err = run(src).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Runtime, "{src}");
        assert!(err.message.contains(needle), "{src}: {err}");
        assert!(
            err.span.is_some() || needle == "overflow",
            "{src}: missing span"
        );
    }
}

#[test]
fn calling_script_functions_from_rust() {
    let engine = Engine::new();
    let script = engine
        .compile(
            r#"
            const K: int = 10;
            fn add(a: int, b: int): int { return a + b + K; }
            fn half(x: float): float { return x / 2; }
            "#,
        )
        .unwrap();

    assert_eq!(
        engine
            .call_fn(&script, "add", vec![Value::Int(1), Value::Int(2)])
            .unwrap(),
        Value::Int(13)
    );
    assert_eq!(
        engine
            .call_fn(&script, "half", vec![Value::Int(5)])
            .unwrap(),
        Value::Float(2.5)
    );
    assert!(
        engine
            .call_fn(&script, "add", vec![Value::Str("x".into()), Value::Int(1)])
            .is_err()
    );
    assert!(engine.call_fn(&script, "add", vec![Value::Int(1)]).is_err());
    assert!(engine.call_fn(&script, "nope", vec![]).is_err());
}

#[test]
fn the_spec_example_runs() {
    let out = lines(include_str!("../examples/spec_example.ntek"));
    assert_eq!(out.len(), 101);
    assert_eq!(out[0], "Hello, John");
    assert_eq!(out[1], "Welcome, John");
    assert!(out.contains(&"Index: 0".to_string()));
    assert!(out.contains(&"Index: 2".to_string()));
    assert_eq!(out[100], "done: PhotoCraft after 2 bumps, status adult");
}
