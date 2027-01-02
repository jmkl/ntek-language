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
fn same_scope_let_shadowing_rebinds_the_name() {
    // Rust-style rebinding for data-transform pipelines.
    let out = lines(
        r#"
        let data: vec<int> = [0, 1, 2, 3];
        let data: vec<str> = map(data, |x| format("number{}", x));
        print(data);

        // A closure keeps the value from its creation time: the later
        // `let` is a new binding, not a mutation of the captured one.
        let n = 1;
        let f = || n;
        let n = 2;
        print("{} {}", f(), n);

        // Assignment after shadowing hits the newest binding.
        let v = 1;
        let v = 2;
        v += 1;
        print(v);

        // The newest declaration also decides mutability.
        const C = 1;
        let C = 2;
        C += 1;
        print(C);
        "#,
    );
    assert_eq!(
        out,
        [
            r#"["number0", "number1", "number2", "number3"]"#,
            "1 2",
            "3",
            "3",
        ]
    );
}

#[test]
fn methods_on_primitive_types() {
    let out = lines(
        r#"
        fn int::double(x: int): int { return x * 2; }
        fn str::shout(s: str): str { return s.to_upper() + "!"; }

        let n = 21;
        print(n.double());
        print(int::double(n));
        print("hi".shout());

        // Built-in methods keep their names.
        print("abc".len());
        print([1, 2].len());
        "#,
    );
    assert_eq!(out, ["42", "42", "HI!", "3", "2"]);

    // Shadowing a built-in method is a declaration error, not a surprise.
    let err = run(r#"fn str::len(s: str): str { return "shadowed"; }"#).unwrap_err();
    assert!(err.message.contains("conflicts with the built-in"), "{err}");
    let err = run(r#"fn vec::push(v: json): int { return 0; }"#).unwrap_err();
    assert!(err.message.contains("conflicts with the built-in"), "{err}");
}

#[test]
fn methods_on_generic_base_types() {
    let out = lines(
        r#"
        fn vec::sum(d: json): int {
            let total = 0;
            for x in d { total += x.as_int().unwrap_or(0); }
            return total;
        }

        let d: vec<int> = [10, 11];
        print(d.sum());
        print(vec::sum(d));
        print([1, 2, 3].sum());
        print(d.len());        // built-ins are still there
        "#,
    );
    assert_eq!(out, ["21", "21", "6", "2"]);

    // The receiver parameter decides which element types are accepted.
    let err = run(
        r#"fn vec::first_int(d: vec<int>): int { return d.first().unwrap_or(0); }
           let s: vec<str> = ["a"]; s.first_int();"#,
    )
    .unwrap_err();
    assert!(err.message.contains("receiver"), "{err}");
}

#[test]
fn object_spread_updates_structs() {
    let out = lines(
        r#"
        json Point = { x: int, y: int, tag: option<str> };
        let p: Point = { x: 1, y: 2, tag: null };

        let q: Point = { x: 10, ..p };
        print(q);
        print(q.y);

        // no annotation: the base decides the shape
        let r = { y: 20, ..p };
        print(r);

        // dynamic json: a merge, options normalised like any json field
        let d: json = { a: 1, ..p };
        print(d);
        print(d.tag);

        // explicit fields win over the base
        let s: Point = { tag: "hi", ..p };
        print(s.tag);
        "#,
    );
    assert_eq!(
        out,
        [
            "{\"tag\": null, \"x\": 10, \"y\": 2}",
            "2",
            "{\"tag\": null, \"x\": 1, \"y\": 20}",
            "{\"a\": 1, \"tag\": null, \"x\": 1, \"y\": 2}",
            "null",
            "some(hi)",
        ]
    );

    // The base must be the schema being built.
    let err = run(r#"json A = { x: int }; json B = { x: int };
           let b: B = { x: 1 }; let a: A = { ..b };"#)
    .unwrap_err();
    assert!(err.message.contains("spread needs a `A` value"), "{err}");

    // Spreading a non-object is a runtime error.
    let err = run(r#"let d: json = { ..1 };"#).unwrap_err();
    assert!(err.message.contains("cannot spread"), "{err}");
}

#[test]
fn methods_on_schema_types() {
    let out = lines(
        r#"
        json Point = { x: int, y: int };

        fn Point::norm(p: Point): float { return sqrt(p.x * p.x + p.y * p.y); }
        fn Point::shifted(p: Point, dx: int, dy: int): Point {
            return { x: p.x + dx, y: p.y + dy };
        }

        let p: Point = { x: 3, y: 4 };
        print(p.norm());            // method call
        print(Point::norm(p));      // same function, plain call
        print(p.shifted(1, 1));
        print(p.shifted(1, 1).norm());  // schema type survives the return

        // Schema methods live next to the json builtins, under other names.
        json Counter = { n: int };
        fn Counter::twice(c: Counter): int { return c.n * 2; }
        let c: Counter = { n: 1 };
        print(c.twice());
        let d: json = { a: 1, b: 2 };
        print(d.len());
        "#,
    );
    assert_eq!(
        out,
        [
            "5.0",
            "5.0",
            "{\"x\": 4, \"y\": 5}",
            "6.4031242374328485",
            "2",
            "2",
        ]
    );

    // A method may not shadow a built-in method of its type.
    let err = run(r#"json Counter = { n: int };
           fn Counter::len(c: Counter): str { return "custom"; }"#)
    .unwrap_err();
    assert!(err.message.contains("conflicts with the built-in"), "{err}");

    // The receiver must match the method's first parameter.
    let err = run(r#"json A = { x: int }; json B = { x: int };
           fn A::f(a: A): int { return a.x; }
           let b: B = { x: 1 }; b.f();"#)
    .unwrap_err();
    assert!(err.message.contains("no method"), "{err}");
    // Wrong argument count / type after the receiver.
    let err = run(
        r#"json A = { x: int }; fn A::f(a: A, n: int): int { return a.x + n; }
           let a: A = { x: 1 }; a.f("s");"#,
    )
    .unwrap_err();
    assert!(err.message.contains("argument"), "{err}");
}

#[test]
fn if_expressions_produce_values() {
    let out = lines(
        r#"
        let c = true;
        let x = if c { 1 } else { 2 };
        print(x);

        fn pick(n: int): str {
            let s = if n > 0 { "pos" } else if n < 0 { "neg" } else { "zero" };
            return s;
        }
        print("{} {} {}", pick(1), pick(-1), pick(0));

        fn f(n: int): int {
            let v = if n == 0 { return 100; } else { n };
            return v + 1;
        }
        print("{} {}", f(0), f(5));

        let o: option<int> = if c { 1 } else { 2 };
        print(o);
        "#,
    );
    assert_eq!(out, ["1", "pos neg zero", "100 6", "some(1)"]);

    // Both branches are required and must agree.
    let err = run(r#"let x = if true { 1 };"#).unwrap_err();
    assert!(err.message.contains("needs an `else`"), "{err}");
    let err = run(r#"let x = if true { 1 } else { "s" };"#).unwrap_err();
    assert!(err.message.contains("incompatible"), "{err}");
}

#[test]
fn match_block_arms_in_value_position() {
    let out = lines(
        r#"
        fn run_label(label: str): bool {
            return match label {
                "a" => { print("did a"); true }
                "b" => { print("did b"); false }
                _ => false,
            };
        }
        print(run_label("a"));
        print(run_label("b"));
        print(run_label("z"));

        // A block arm may leave the function early.
        fn pick(n: int): str {
            let v = match n {
                0 => { return "zero"; }
                _ => "other",
            };
            return v;
        }
        print(pick(0));
        print(pick(5));

        // The expected slot types the block arm's tail.
        fn maybe(n: int): option<int> {
            return match n {
                0 => { some(0) }
                _ => some(n),
            };
        }
        print(maybe(0));
        print(maybe(3));
        "#,
    );
    assert_eq!(
        out,
        [
            "did a", "true", "did b", "false", "false", "zero", "other", "some(0)", "some(3)",
        ]
    );

    // A block arm that produces no value is a type error in a value match.
    let err = run(r#"fn f(): int { return match 1 { _ => { print("x"); } }; }"#).unwrap_err();
    assert!(
        err.message.contains("must return `int`") || err.message.contains("value"),
        "{err}"
    );
}

#[test]
fn implicit_returns_from_tail_expressions() {
    let out = lines(
        r#"
        fn f(): int { 1 + 2 }
        fn g(): bool { if true { true } else { false } }
        fn h(): result<bool, str> { if false { return ok(true); } ok(false) }
        fn m(): bool { match 1 { 1 => true, _ => false } }
        fn nested(): int { { 5 } }
        fn v() { print("v ran"); 42 }
        fn leak(): int { if true { 1 } else { 2 } return 9; }

        print("{} {} {} {} {}", f(), g(), h(), m(), nested());
        v();
        print("{}", leak());
        "#,
    );
    assert_eq!(out, ["3 true ok(false) true 5", "v ran", "9"]);

    // A non-void function that never produces its value is an error...
    let err = run(r#"fn bad(): int { print("x"); }"#).unwrap_err();
    assert!(err.message.contains("must return `int`"), "{err}");
    // ...and an `if` used as a value needs an `else`.
    let err = run(r#"fn bad(): bool { if true { true } }"#).unwrap_err();
    assert!(err.message.contains("must return `bool`"), "{err}");
}

#[test]
fn string_escapes_decode() {
    let out = lines(
        r#"print("a\nb\tc");
           print("\e[31mred\u001B[0m");
           print("\x41\u0042");"#,
    );
    assert_eq!(out, ["a\nb\tc", "\u{1b}[31mred\u{1b}[0m", "AB"]);

    // Malformed hex escapes are lex errors, not silent truncation.
    for src in [
        r#"let x = "\x1";"#,
        r#"let x = "\u12";"#,
        r#"let x = "\q";"#,
    ] {
        let err = run(src).unwrap_err();
        assert_eq!(err.kind, ntek::ErrorKind::Lex, "{src}: {err}");
    }
}

#[test]
fn unwrap_or_takes_the_inner_value_or_a_fallback() {
    let out = lines(
        r#"
        let o: option<int> = some(5);
        let n: option<int> = null;
        print("{} {}", o.unwrap_or(0), n.unwrap_or(0));

        let r: result<int, str> = ok(7);
        let bad: result<int, str> = err("boom");
        print("{} {}", r.unwrap_or(0), bad.unwrap_or(0));

        print([1, 2].get(5).unwrap_or(-1));

        let t: task<int> = spawn(|| { let x: int = 1 / 0; return x; });
        print(t.join().unwrap_or(-1));

        let d: json = { a: 1 };
        print(d.get("a").unwrap_or(null).as_int());
        print(d.get("z").unwrap_or(null).is_null());
        "#,
    );
    assert_eq!(out, ["5 0", "7 0", "-1", "-1", "some(1)", "true"]);

    // The fallback must match the inner type.
    let err = run(r#"let o: option<int> = some(1); o.unwrap_or("x");"#).unwrap_err();
    assert!(err.message.contains("fallback"), "{err}");
}

#[test]
fn options_entering_dynamic_json_become_json_values() {
    let out = lines(
        r#"
        let o: option<int> = some(5);
        let missing: option<int> = null;

        let d: json = { a: o, b: missing };
        print(d.a);              // 5
        print(d.b);              // null
        print(d.a == 5);         // true
        print(d.a.as_int());     // some(5)

        let v: vec<json> = [o, missing];
        print(v);
        print(v[0].as_int());

        let bare: json = o;
        print(bare);

        let obj: json = {};
        obj.x = o;
        print(obj.x);

        let nested: json = { a: { b: o } };
        print(nested.a.b);

        // A typed `option<T>` slot keeps the real option.
        json D = { a: option<int> };
        let typed: D = { a: null };
        print(typed.a);
        "#,
    );
    assert_eq!(
        out,
        [
            "5",
            "null",
            "true",
            "some(5)",
            "[5, null]",
            "some(5)",
            "5",
            "5",
            "5",
            "none",
        ]
    );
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
    assert_eq!(out.len(), 110);
    assert_eq!(out[0], "Hello, John");
    assert_eq!(out[1], "Welcome, John");
    assert!(out.contains(&"Index: 0".to_string()));
    assert!(out.contains(&"Index: 2".to_string()));
    assert_eq!(out[100], "done: Ntek after 2 bumps, status adult");
    assert_eq!(out[101], "loop: 1");
    assert_eq!(out[102], "loop: 2");
    assert_eq!(out[103], "loop: 4");
    assert_eq!(out[104], "mapped: [101, 102, 103]");
    assert_eq!(out[105], "filtered: [2, 4]");
    assert_eq!(out[106], "folded: 6");
    assert_eq!(out[107], "sorted: [[\"a\", \"bb\", \"ccc\"]]");
    assert_eq!(out[108], "loaded: ok({\"port\": 8080})");
    assert!(
        out[109].starts_with("load failed: invalid JSON"),
        "{}",
        out[109]
    );
}

#[test]
fn question_mark_propagates_result_errors() {
    let setup = |e: &mut Engine| {
        e.register_fn("risk", |b: i64| -> Result<i64, String> {
            if b == 0 {
                Err("zero".to_string())
            } else {
                Ok(100 / b)
            }
        });
    };
    let src = |tail: &str| {
        format!(
            "fn calc(a: int, b: int): result<int, str> {{ let q: int = risk(b)?; return q + a; }} {tail}"
        )
    };
    let (v, _) = run_with(&src("return calc(1, 2);"), setup).unwrap();
    assert_eq!(v, Value::Result(Ok(Box::new(Value::Int(51)))));
    let (v, _) = run_with(&src("return calc(1, 0);"), setup).unwrap();
    assert_eq!(v, Value::Result(Err(Box::new(Value::Str("zero".into())))));
}

#[test]
fn question_mark_propagates_none() {
    let setup = |e: &mut Engine| {
        e.register_fn("maybe", |b: i64| -> Option<i64> {
            if b > 0 { Some(b * 10) } else { None }
        });
    };
    let src = |tail: &str| {
        format!("fn get(b: int): option<int> {{ let x: int = maybe(b)?; return x + 1; }} {tail}")
    };
    let (v, _) = run_with(&src("return get(3);"), setup).unwrap();
    assert_eq!(v, Value::Option(Some(Box::new(Value::Int(31)))));
    let (v, _) = run_with(&src("return get(0);"), setup).unwrap();
    assert_eq!(v, Value::Option(None));
}

#[test]
fn question_mark_on_json_parse() {
    let src = "fn load(s: str): result<json, str> { let v: json = json_parse(s)?; return v; }";
    let (v, _) = run(&format!("{src} return load({});", r#""{\"a\":1}""#)).unwrap();
    assert_eq!(
        v,
        Value::Result(Ok(Box::new(Value::from_json(r#"{"a":1}"#).unwrap())))
    );
    let (v, _) = run(&format!("{src} return load(\"nope\");")).unwrap();
    match v {
        Value::Result(Err(m)) => {
            assert!(
                matches!(*m, Value::Str(ref s) if s.contains("invalid JSON")),
                "{m:?}"
            )
        }
        other => panic!("expected Err result, got {other:?}"),
    }
}

#[test]
fn ternary_still_parses_next_to_question_mark() {
    let (v, _) = run("let x: int = true ? 1 : 2; return x;").unwrap();
    assert_eq!(v, Value::Int(1));
    let (v, _) = run("fn f(b: bool): int { return b ? 10 : 20; } return f(false);").unwrap();
    assert_eq!(v, Value::Int(20));
}

#[test]
fn question_mark_checker_errors() {
    // Top level: no enclosing result/option function.
    let e = run("let x = json_parse(\"{}\")?;").unwrap_err();
    assert!(e.message.contains("can only be used inside"), "{e}");

    // Enclosing function returns a plain value.
    let e = run("fn f(): int { return json_parse(\"{}\")?; } return f();").unwrap_err();
    assert!(e.message.contains("cannot use `?`"), "{e}");

    // Error type mismatch between operand and function return.
    let setup = |e: &mut Engine| {
        e.register_fn("risk", |b: i64| -> Result<i64, String> { Ok(b) });
    };
    let e = run_with(
        "fn f(): result<int, int> { let x: int = risk(1)?; return x; } return f();",
        setup,
    )
    .unwrap_err();
    assert!(e.message.contains("does not match"), "{e}");
}

#[test]
fn question_mark_before_loop_brace_parses_as_postfix() {
    let setup = |e: &mut Engine| {
        e.register_fn("items", || -> Result<Vec<String>, String> {
            Ok(vec!["a".into(), "b".into()])
        });
    };
    let (v, lines) = run_with(
        r#"
        fn go(): result<bool, str> {
            for name in items()? {
                let src: str = name;
                print("{}", src);
            }
            return true;
        }
        return go();
        "#,
        setup,
    )
    .unwrap();
    assert_eq!(v, Value::Result(Ok(Box::new(Value::Bool(true)))));
    assert_eq!(lines, ["a", "b"]);
}

#[test]
fn break_and_continue_in_loops() {
    // while + break
    let (v, _) = run(
        "let i: int = 0; let total: int = 0; while true { i += 1; if i > 3 { break; } total += i; } return total;",
    )
    .unwrap();
    assert_eq!(v, Value::Int(6));

    // for + continue (skip evens)
    let (v, _) = run(
        "let total: int = 0; for i in 1..6 { if i % 2 == 0 { continue; } total += i; } return total;",
    )
    .unwrap();
    assert_eq!(v, Value::Int(9));

    // foreach + break
    let (v, _) = run(
        "let seen: str = \"\"; for x in [\"a\", \"b\", \"c\"] { if x == \"b\" { break; } seen += x; } return seen;",
    )
    .unwrap();
    assert_eq!(v, Value::Str("a".into()));

    // nested loops: break exits only the inner loop
    let (v, _) = run(
        "let count: int = 0; for i in 1..4 { for j in 1..4 { if j == 2 { break; } count += 1; } } return count;",
    )
    .unwrap();
    assert_eq!(v, Value::Int(3));

    // break inside a match arm inside a loop exits the loop
    let (v, _) = run(
        "enum S { Go, Stop } let total: int = 0; for i in 1..10 { let s: S = i == 3 ? S::Stop : S::Go; match s { S::Stop => { break; } S::Go => { total += i; } } } return total;",
    )
    .unwrap();
    assert_eq!(v, Value::Int(3));
}

#[test]
fn break_outside_loop_is_a_type_error() {
    let e = run("break;").unwrap_err();
    assert!(
        e.message.contains("`break` can only be used inside a loop"),
        "{e}"
    );
    let e = run("fn f() { continue; } return 1;").unwrap_err();
    assert!(
        e.message
            .contains("`continue` can only be used inside a loop"),
        "{e}"
    );
    // A fn called from inside a loop does not inherit the loop.
    let e = run("fn f() { break; } for i in 1..3 { f(); } return 1;").unwrap_err();
    assert!(
        e.message.contains("`break` can only be used inside a loop"),
        "{e}"
    );
}

#[test]
fn lambda_basics_and_hints() {
    let (v, _) = run("let f = |x: int| x + 1; return f(41);").unwrap();
    assert_eq!(v, Value::Int(42));

    // Parameter types inferred from the annotated variable type.
    let (v, _) = run("let f: fn(int) -> int = |x| x * 2; return f(21);").unwrap();
    assert_eq!(v, Value::Int(42));

    // Immediately called, and passed to a script function.
    let (v, _) = run("return (|x: int| x * 3)(14);").unwrap();
    assert_eq!(v, Value::Int(42));
    let (v, _) = run(
        "fn apply(f: fn(int) -> int, x: int): int { return f(x); } return apply(|v| v * 2, 21);",
    )
    .unwrap();
    assert_eq!(v, Value::Int(42));

    // Block body with explicit return, hinted by the variable annotation.
    let (v, _) = run(
        "let f: fn(int) -> int = |x: int| { if x > 0 { return x; } return -x; }; return f(-42);",
    )
    .unwrap();
    assert_eq!(v, Value::Int(42));

    // Unannotated parameter without an expected type is a checker error.
    let e = run("let f = |x| x; return f(1);").unwrap_err();
    assert!(e.message.contains("needs a type annotation"), "{e}");
}

#[test]
fn lambda_captures_are_a_snapshot() {
    // Later mutation of the captured variable does not leak in.
    let (v, _) = run("let y: int = 10; let f = |x: int| x + y; y = 100; return f(1);").unwrap();
    assert_eq!(v, Value::Int(11));

    // Mutating a capture inside the lambda does not leak out.
    let (v, _) = run(
        "let c: int = 0; let inc: fn() -> int = || { c += 1; return c; }; let a: int = inc(); let b: int = inc(); return a * 10 + b + c;",
    )
    .unwrap();
    assert_eq!(v, Value::Int(11));
}

#[test]
fn lambda_question_mark_and_result_returns() {
    let setup = |e: &mut Engine| {
        e.register_fn("risk", |b: i64| -> Result<i64, String> {
            if b == 0 {
                Err("zero".to_string())
            } else {
                Ok(b)
            }
        });
    };
    // Expression body: `?` propagates out of the lambda itself.
    let src = "let f: fn(int) -> result<int, str> = |x: int| risk(x)?;";
    let (v, _) = run_with(&format!("{src} return f(4);"), setup).unwrap();
    assert_eq!(v, Value::Result(Ok(Box::new(Value::Int(4)))));
    let (v, _) = run_with(&format!("{src} return f(0);"), setup).unwrap();
    assert_eq!(v, Value::Result(Err(Box::new(Value::Str("zero".into())))));

    // Block body: `return <plain T>` wraps into ok via the fn type.
    let src = "let f: fn(int) -> result<int, str> = |x: int| { if x == 0 { return risk(x)?; } return x; };";
    let (v, _) = run_with(&format!("{src} return f(5);"), setup).unwrap();
    assert_eq!(v, Value::Result(Ok(Box::new(Value::Int(5)))));
}

#[test]
fn higher_order_builtins() {
    let (v, _) = run("return map([1, 2, 3], |x| x * 2);").unwrap();
    assert_eq!(
        v,
        Value::Vec(vec![Value::Int(2), Value::Int(4), Value::Int(6)])
    );

    let (v, _) = run("return filter([1, 2, 3, 4], |x| x % 2 == 0);").unwrap();
    assert_eq!(v, Value::Vec(vec![Value::Int(2), Value::Int(4)]));

    let (v, _) = run("return fold([1, 2, 3], 0, |acc, x| acc + x);").unwrap();
    assert_eq!(v, Value::Int(6));

    let (v, _) = run("return sort_by([3, 1, 2], |x| x);").unwrap();
    assert_eq!(
        v,
        Value::Vec(vec![Value::Int(1), Value::Int(2), Value::Int(3)])
    );

    let (v, _) = run("return sort_by([\"bb\", \"a\", \"ccc\"], |s| s.len());").unwrap();
    assert_eq!(
        v,
        Value::Vec(vec![
            Value::Str("a".into()),
            Value::Str("bb".into()),
            Value::Str("ccc".into())
        ])
    );

    // Closures capture locals when passed to builtins.
    let (v, _) = run("let k: int = 10; return map([1, 2], |x| x + k);").unwrap();
    assert_eq!(v, Value::Vec(vec![Value::Int(11), Value::Int(12)]));

    // Checker: map over a non-vector.
    let e = run("return map(1, |x: int| x);").unwrap_err();
    assert!(e.message.contains("expects a vector"), "{e}");

    // Checker: filter predicate must return bool (even for json elements,
    // where the predicate body type is `json`, not `bool`).
    let e = run("let xs: json = [1, 2]; return filter(xs, |x| x);").unwrap_err();
    assert!(e.message.contains("expected `bool`"), "{e}");
}

#[test]
fn ok_err_some_constructors() {
    // some() infers option<T> without an expected slot.
    let (v, _) = run("return some(41);").unwrap();
    assert_eq!(v, Value::Option(Some(Box::new(Value::Int(41)))));

    // ok()/err() against annotated result slots (incl. plain-value wrap).
    let (v, _) = run("fn f(): result<int, str> { return ok(41 + 1); } return f();").unwrap();
    assert_eq!(v, Value::Result(Ok(Box::new(Value::Int(42)))));
    let (v, _) = run("fn f(): result<int, str> { return err(\"bad\"); } return f();").unwrap();
    assert_eq!(v, Value::Result(Err(Box::new(Value::Str("bad".into())))));
    let (v, _) = run("let x: option<int> = some(3); return x;").unwrap();
    assert_eq!(v, Value::Option(Some(Box::new(Value::Int(3)))));

    // No expected result type: ok() cannot infer the error type.
    let e = run("let x = ok(1);").unwrap_err();
    assert!(e.message.contains("needs an expected `result<…>`"), "{e}");
    // err() against an option slot is a type error.
    let e = run("let x: option<int> = err(\"x\");").unwrap_err();
    assert!(e.message.contains("needs an expected `result<…>`"), "{e}");

    // Bare `none` is the empty option, given an annotated option slot.
    let (v, _) = run("let x: option<int> = none; return x;").unwrap();
    assert_eq!(v, Value::Option(None));
    let (v, _) = run("fn f(): option<int> { return none; } return f();").unwrap();
    assert_eq!(v, Value::Option(None));
    // Without an expected option type it cannot infer the element type.
    let e = run("let x = none;").unwrap_err();
    assert!(e.message.contains("needs an expected `option<…>`"), "{e}");
    // Against a non-option slot it is a type error.
    let e = run("let x: int = none;").unwrap_err();
    assert!(e.message.contains("needs an expected `option<…>`"), "{e}");
}

#[test]
fn else_if_let_chains() {
    let out = lines(
        r#"
        let a: option<int> = some(1);
        let b: option<int> = none;
        if let some(n) = a { print("some {n}"); } else if let none = a { print("none"); } else { print("other"); }
        if let some(n) = b { print("some {n}"); } else if let none = b { print("is none"); } else { print("other"); }
        if let some(n) = b { print("some"); } else if let some(m) = a { print("second some {m}"); }
        "#,
    );
    assert_eq!(out, ["some 1", "is none", "second some 1"]);
}

#[test]
fn try_expression_catches_raised_errors() {
    // Division by zero raises; `(try …)?` converts it to err(str) then propagates.
    let (v, _) =
        run("fn f(): result<int, str> { let q: int = (try (1 / 0))?; return q; } return f();")
            .unwrap();
    match v {
        Value::Result(Err(m)) => {
            assert!(
                matches!(*m, Value::Str(ref s) if s.contains("zero")),
                "{m:?}"
            )
        }
        other => panic!("expected Err, got {other:?}"),
    }
    // Success path unwraps transparently.
    let (v, _) =
        run("fn f(): result<int, str> { let q: int = (try (40 + 2))?; return q; } return f();")
            .unwrap();
    assert_eq!(v, Value::Result(Ok(Box::new(Value::Int(42)))));
    // `try` result matched directly.
    let (v, _) = run("return match try (6 / 3) { ok(n) => n * 10, err(e) => -1, };").unwrap();
    assert_eq!(v, Value::Int(20));

    // Raised host errors (raw registrations) are caught as err(str) too.
    let setup = |e: &mut Engine| {
        e.register_raw_fn("boom", vec![], ntek::Type::Str, |_| {
            Err(ntek::Error::host("kaboom"))
        });
    };
    let (v, _) = run_with(
        "fn f(): result<str, str> { return (try boom())?; } return f();",
        setup,
    )
    .unwrap();
    match v {
        Value::Result(Err(m)) => {
            assert!(matches!(*m, Value::Str(ref s) if s == "kaboom"), "{m:?}")
        }
        other => panic!("expected Err, got {other:?}"),
    }

    // A `?` propagation *inside* try is not caught: it returns from f.
    // (Here `risk` raises on 0 via a raw host fn, so `try` converts the
    // raise to err(..) and the outer `?` propagates it — same Err either way,
    // distinguished by `try` on a plain raised error above.)
    let setup2 = |e: &mut Engine| {
        e.register_raw_fn("risk", vec![ntek::Type::Int], ntek::Type::Int, |args| {
            let b = match args.first() {
                Some(Value::Int(n)) => *n,
                _ => 0,
            };
            if b == 0 {
                Err(ntek::Error::host("zero"))
            } else {
                Ok(Value::Int(b))
            }
        });
    };
    let (v, _) = run_with(
        "fn f(): result<int, str> { let q: int = (try risk(0))?; return q + 1; } return f();",
        setup2,
    )
    .unwrap();
    assert_eq!(v, Value::Result(Err(Box::new(Value::Str("zero".into())))));
}

#[test]
fn pattern_methods() {
    let (v, _) = run(r#"return "hello 123 world".find_pat("%d+");"#).unwrap();
    assert_eq!(v, Value::Option(Some(Box::new(Value::Int(6)))));

    let (v, _) = run(r#"return "abc123".match_pat("[a-z]+%d+");"#).unwrap();
    assert_eq!(
        v,
        Value::Option(Some(Box::new(Value::Str("abc123".into()))))
    );

    let (v, _) = run(r#"return "2026-12-16".captures("(%d+)-(%d+)-(%d+)");"#).unwrap();
    assert_eq!(
        v,
        Value::Vec(vec![
            Value::Str("2026".into()),
            Value::Str("12".into()),
            Value::Str("16".into())
        ])
    );

    // Greedy vs lazy quantifiers.
    let (v, _) = run(r#"return "aXbXb".match_pat("a.*b");"#).unwrap();
    assert_eq!(v, Value::Option(Some(Box::new(Value::Str("aXbXb".into())))));
    let (v, _) = run(r#"return "aXbXb".match_pat("a.-b");"#).unwrap();
    assert_eq!(v, Value::Option(Some(Box::new(Value::Str("aXb".into())))));

    // Classes, negated classes, sets, anchors.
    let (v, _) = run(r#"return "abc".matches("[^0-9]");"#).unwrap();
    assert_eq!(v, Value::Bool(true));
    let (v, _) = run(r#"return "abc".find_pat("^b");"#).unwrap();
    assert_eq!(v, Value::Option(None));
    let (v, _) = run(r#"return "abc".find_pat("c$");"#).unwrap();
    assert_eq!(v, Value::Option(Some(Box::new(Value::Int(2)))));
    let (v, _) = run(r#"return "a1".match_pat("[a-z][0-9]");"#).unwrap();
    assert_eq!(v, Value::Option(Some(Box::new(Value::Str("a1".into())))));

    // No match: captures is empty, matches is false.
    let (v, _) = run(r#"return "abc".captures("%d+");"#).unwrap();
    assert_eq!(v, Value::Vec(Vec::new()));
    let (v, _) = run(r#"return "abc".matches("%d+");"#).unwrap();
    assert_eq!(v, Value::Bool(false));

    // Escaped literal percent and dot.
    let (v, _) = run(r#"return "a.b".match_pat("a%.b");"#).unwrap();
    assert_eq!(v, Value::Option(Some(Box::new(Value::Str("a.b".into())))));

    // Invalid patterns are runtime errors naming the pattern.
    let e = run(r#"return "x".find_pat("[");"#).unwrap_err();
    assert!(e.message.contains("invalid pattern"), "{e}");
    let e = run(r#"return "x".find_pat("%q");"#).unwrap_err();
    assert!(e.message.contains("invalid pattern"), "{e}");

    // Pathological backtracking hits the step cap instead of hanging.
    let e = run(r#"let s: str = "a".repeat(40) + "!"; return s.match_pat("a*a*a*a*a*a*a*a*a*b");"#)
        .unwrap_err();
    assert!(e.message.contains("step limit"), "{e}");
}

#[test]
fn host_abort_handle_cancels_long_running_eval() {
    use std::sync::{Arc, mpsc};
    use std::time::Duration;

    let mut eng = Engine::new();
    eng.set_limits(ntek::Limits::unlimited());
    let engine = Arc::new(eng);
    let handle = engine.abort_handle();

    let (tx, rx) = mpsc::channel();
    let e2 = Arc::clone(&engine);
    std::thread::spawn(move || {
        let _ = tx.send(e2.run("let i: int = 0; while true { i += 1; }"));
    });
    std::thread::sleep(Duration::from_millis(150));
    handle.abort();

    let r = rx
        .recv_timeout(Duration::from_secs(10))
        .expect("eval should cancel promptly after abort");
    let e = r.unwrap_err();
    assert!(e.message.contains("cancel"), "{e}");

    // The flag is sticky until reset, then the engine works again.
    assert!(engine.run("return 1;").is_err());
    handle.reset();
    assert_eq!(engine.run("return 1;").unwrap(), Value::Int(1));
}

#[test]
fn named_arguments_bind_by_name() {
    // Fully labeled, any order.
    let (v, _) = run(
        "fn f(a: int, b: int, c: int = 100): int { return a * 1000 + b * 10 + c; } return f(c: 3, b: 2, a: 1);",
    )
    .unwrap();
    assert_eq!(v, Value::Int(1023));

    // Positional fills the next unbound slot; defaulted middle skipped.
    let (v, _) = run(
        "fn f(a: int, b: int = 10, c: int = 100): int { return a + b + c; } return f(1, c: 3);",
    )
    .unwrap();
    assert_eq!(v, Value::Int(14));

    // Named first, positional afterwards fills the first unbound slot.
    let (v, _) = run(
        "fn f(a: int, b: int = 10, c: int = 100): int { return a * 100 + b * 10 + c; } return f(c: 3, 1);",
    )
    .unwrap();
    assert_eq!(v, Value::Int(203));

    // Unknown label / duplicate / missing-required are clear errors.
    let e = run("fn f(a: int): int { return a; } return f(z: 1);").unwrap_err();
    assert!(e.message.contains("has no parameter `z`"), "{e}");
    let e = run("fn f(a: int, b: int): int { return a; } return f(1, a: 2);").unwrap_err();
    assert!(e.message.contains("given twice"), "{e}");
    let e = run("fn f(a: int, b: int): int { return a; } return f(a: 1);").unwrap_err();
    assert!(e.message.contains("missing argument `b`"), "{e}");

    // Values are type-checked against the *bound* parameter.
    let e = run("fn f(a: int, b: str): int { return a; } return f(b: 1, a: 2);").unwrap_err();
    assert!(e.message.contains("`str`"), "{e}");

    // Host functions, builtins, methods, and function values reject
    // labels in this version (only script-defined functions bind them).
    let setup = |e: &mut Engine| {
        e.register_fn("hosty", |x: i64| x);
    };
    let e = run_with("return hosty(x: 1);", setup).unwrap_err();
    assert!(
        e.message.contains("named arguments are not supported"),
        "{e}"
    );
    let e = run("return abs(x: 1);").unwrap_err();
    assert!(e.message.contains("not supported"), "{e}");
    let e = run("return \"hi\".to_upper(x: 1);").unwrap_err();
    assert!(
        e.message.contains("methods do not accept named arguments"),
        "{e}"
    );
    let e = run("let f: fn(int) -> int = |x| x; return f(x: 1);").unwrap_err();
    assert!(e.message.contains("function values"), "{e}");
}

#[test]
fn fmt_is_an_alias_for_format() {
    let (v, _) = run("return fmt(\"x={}\", 42);").unwrap();
    assert_eq!(v, Value::Str("x=42".into()));
    let (v, _) = run("return fmt(`v=${1 + 2}`);").unwrap();
    assert_eq!(v, Value::Str("v=3".into()));
    // `fmt` is a built-in name: user code may not redefine it.
    let e = run("fn fmt(x: int): int { return x; }").unwrap_err();
    assert!(e.message.contains("conflicts"), "{e}");
}

#[test]
fn trig_builtins() {
    let (v, _) = run("return sin(0.0) == 0.0 && cos(0.0) == 1.0;").unwrap();
    assert_eq!(v, Value::Bool(true));
    // atan2(1, 1) = pi/4, within a loose float bound.
    let (v, _) = run("let a: float = atan2(1.0, 1.0); return a > 0.78 && a < 0.79;").unwrap();
    assert_eq!(v, Value::Bool(true));
    // int/float mixing: ints are accepted and promoted.
    let (v, _) = run("return cos(0) == 1.0;").unwrap();
    assert_eq!(v, Value::Bool(true));
}

#[test]
fn rand_builtins_stay_in_range() {
    let (v, _) = run("let ok: bool = true; \
         for i in 0..1000 { \
             let r: float = rand(); \
             if r < 0.0 || r >= 1.0 { ok = false; } \
             let n: int = rand_int(6); \
             if n < 0 || n >= 6 { ok = false; } \
         } \
         return ok;")
    .unwrap();
    assert_eq!(v, Value::Bool(true));

    // d6 rolls cover every face quickly; rand_int(1) is always 0.
    let (v, _) = run(
        "let seen: vec<bool> = [false, false, false, false, false, false]; \
         for i in 0..600 { seen[rand_int(6)] = true; } \
         return seen[0] && seen[5] && rand_int(1) == 0;",
    )
    .unwrap();
    assert_eq!(v, Value::Bool(true));

    // Non-positive max is a runtime error; non-int max a type error.
    let e = run("return rand_int(0);").unwrap_err();
    assert!(e.message.contains("positive"), "{e}");
    let e = run("return rand_int(1.5);").unwrap_err();
    assert!(e.message.contains("int"), "{e:?}");
}

#[test]
fn result_void_spelling_in_annotations() {
    // Host functions like `write_file` have type `result<void, str>`; the
    // checker must let scripts spell that in annotations and fn returns.
    let setup = |e: &mut Engine| {
        e.register_raw_fn(
            "touch_it",
            vec![ntek::Type::Str],
            ntek::Type::Result(Box::new(ntek::Type::Void), Box::new(ntek::Type::Str)),
            |_| Ok(Value::Result(Ok(Box::new(Value::Void)))),
        );
    };
    let (v, _) = run_with(
        "fn f(): result<void, str> { return touch_it(\"x\"); } \
         fn g(): result<str, str> { let w: result<void, str> = touch_it(\"x\"); \
         let m: str = match w { ok(_) => \"done\", err(e) => e, }; return ok(m); } \
         return g();",
        setup,
    )
    .unwrap();
    assert_eq!(v, Value::Result(Ok(Box::new(Value::Str("done".into())))));

    // ...but bare `void` values and other nestings stay rejected.
    for bad in [
        "let x: void = touch_it(\"x\");",
        "let x: option<void> = none;",
        "let x: result<int, void> = err(1);",
        "let x: vec<void> = [];",
    ] {
        let e = run_with(bad, setup).unwrap_err();
        assert!(e.message.contains("void"), "{bad} -> {e}");
    }
}

#[test]
fn shebang_first_line_is_skipped() {
    // Unix-style executable scripts: `#!/usr/bin/env ntek` + `chmod +x`.
    let (v, _) = run("#!/usr/bin/env ntek\nreturn 42;").unwrap();
    assert_eq!(v, Value::Int(42));
    // CRLF endings (script edited on Windows, run on Unix).
    let (v, _) = run("#!/usr/bin/env ntek\r\nreturn 42;").unwrap();
    assert_eq!(v, Value::Int(42));
    // Limit flags on the shebang line (and further leading `#!` lines)
    // are skipped by the lexer; the CLI interprets them (see host_io tests).
    let (v, _) = run("#!/usr/bin/env ntek --unlimited\n#! --untrusted\nreturn 42;").unwrap();
    assert_eq!(v, Value::Int(42));
    // `#!` anywhere but the first line is not a comment.
    let e = run("let x = 1;\n#!nope\n").unwrap_err();
    assert!(e.message.contains("unexpected"), "{e}");
}

#[test]
fn lambda_break_is_not_the_enclosing_loop() {
    let e = run("for i in 1..3 { let f = || { break; }; } return 1;").unwrap_err();
    assert!(
        e.message.contains("`break` can only be used inside a loop"),
        "{e}"
    );
}

#[test]
fn string_indexing() {
    let out = lines(
        r#"
        let s: str = "hello";
        print("{}-{}", s[0], s[4]);
        let rows: vec<str> = ["ab", "cd"];
        print("{}", rows[0][1]);
        print("{}", "é"[0]);
        "#,
    );
    assert_eq!(out, ["h-o", "b", "é"]);
}

#[test]
fn string_index_errors() {
    let e = run(r#"let s: str = "ab"; print("{}", s[5]);"#).unwrap_err();
    assert!(e.message.contains("out of range"), "{e}");
    let e = run(r#"let s: str = "ab"; print("{}", s[-1]);"#).unwrap_err();
    assert!(e.message.contains("out of range"), "{e}");
}

#[test]
fn vec_and_json_slices() {
    let out = lines(
        r#"
        let v: vec<int> = [0, 1, 2, 3, 4];
        print("{}", v[1..3]);
        print("{}", v[3..]);
        print("{}", v[..2]);
        print("{}", v[..]);
        let w: vec<int> = v[1..4];
        print("{}", w.len());
        let j: json = [1, 2, 3, 4];
        let part: json = j[1..3];
        print("{}", part);
        "#,
    );
    assert_eq!(
        out,
        ["[1, 2]", "[3, 4]", "[0, 1]", "[0, 1, 2, 3, 4]", "3", "[2, 3]"]
    );
}

#[test]
fn slice_bound_errors() {
    let e = run(r#"let v: vec<int> = [1, 2]; print("{}", v[0..5]);"#).unwrap_err();
    assert!(e.message.contains("slice bounds out of range"), "{e}");
    let e = run(r#"let v: vec<int> = [1, 2]; print("{}", v[1..0]);"#).unwrap_err();
    assert!(e.message.contains("greater than end"), "{e}");
    let e = run(r#"let v: vec<int> = [1, 2]; print("{}", v[-1..]);"#).unwrap_err();
    assert!(e.message.contains("out of range"), "{e}");
}

#[test]
fn ord_and_chr_builtins() {
    let out = lines(
        r#"
        print("{} {}", ord('A'), ord('é'));
        print("{} {}", chr(65), chr(128512));
        if let none = chr(-1) { print("none"); }
        if let none = chr(55296) { print("surrogate none"); }
        "#,
    );
    assert_eq!(out, ["65 233", "some(A) some(😀)", "none", "surrogate none"]);
    let e = run(r#"print("{}", ord("AB"));"#).unwrap_err();
    assert!(e.message.contains("exactly one character"), "{e}");
}
