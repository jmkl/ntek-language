mod common;

use std::time::{Duration, Instant};

use common::{Outcome, run, run_with};
use ntek::{Engine, ErrorKind, Limits, Value};

fn limited(src: &str, limits: Limits) -> Outcome {
    run_with(src, move |e| {
        e.set_limits(limits);
        e.on_print(|_| {});
    })
}

fn expect_runtime_error(out: Outcome, needle: &str) {
    let err = out.expect_err("expected the script to be stopped");
    assert_eq!(err.kind, ErrorKind::Runtime, "{err}");
    assert!(
        err.message.contains(needle),
        "wanted `{needle}` in `{}`",
        err.message
    );
}

// ---- step and time budgets -------------------------------------------------------

#[test]
fn runaway_loops_hit_the_step_limit() {
    let limits = Limits {
        max_steps: Some(10_000),
        ..Limits::default()
    };
    for src in [
        "while true { }",
        "for i in 0..1000000000 { }",
        "let v: vec<int> = [1]; for x in v { while true { } }",
        "fn f() { while true { } } f();",
        "let n: int = 0; while n >= 0 { n += 1; }",
    ] {
        expect_runtime_error(limited(src, limits), "step limit");
    }
}

#[test]
fn the_default_limits_stop_an_infinite_loop() {
    let started = Instant::now();
    expect_runtime_error(run("while true { }"), "step limit");
    assert!(started.elapsed() < Duration::from_secs(60));
}

#[test]
fn a_time_limit_stops_a_script_without_a_step_budget() {
    let limits = Limits {
        max_steps: None,
        max_duration: Some(Duration::from_millis(50)),
        ..Limits::default()
    };
    let started = Instant::now();
    expect_runtime_error(limited("while true { }", limits), "time limit");
    assert!(started.elapsed() < Duration::from_secs(30));
}

#[test]
fn the_budget_is_per_run() {
    let mut engine = Engine::new();
    engine.set_limits(Limits {
        max_steps: Some(5_000),
        ..Limits::default()
    });
    assert!(engine.run("while true { }").is_err());
    assert!(engine.run("let x: int = 1 + 2;").is_ok());
    assert!(engine.run("while true { }").is_err());
}

// ---- calls ----------------------------------------------------------------------------

#[test]
fn the_call_depth_is_configurable() {
    let script = |depth: i64| {
        format!(
            "fn down(n: int): int {{ if n == 0 {{ return 0; }} return down(n - 1); }}
             print(\"{{}}\", down({depth}));"
        )
    };
    let tight = Limits {
        max_call_depth: 10,
        ..Limits::default()
    };
    expect_runtime_error(limited(&script(20), tight), "call stack overflow");
    assert!(limited(&script(5), tight).is_ok());

    let roomy = Limits {
        max_call_depth: 50,
        ..Limits::default()
    };
    assert!(limited(&script(20), roomy).is_ok());
}

// ---- data sizes ----------------------------------------------------------------------

#[test]
fn strings_cannot_grow_without_bound() {
    let limits = Limits {
        max_string_len: 1_000,
        ..Limits::default()
    };
    for src in [
        r#"let s: str = "ab"; for i in 0..40 { s = s + s; }"#,
        r#"let s: str = "ab"; for i in 0..40 { s += s; }"#,
        r####"let s: str = "x"; for i in 0..40 { s = format("{s}{s}"); }"####,
        r#"let s: str = "x"; for i in 0..40 { s = s + s; } print("{}", serialize(s));"#,
    ] {
        expect_runtime_error(limited(src, limits), "string is longer");
    }
}

#[test]
fn collections_cannot_grow_without_bound() {
    let limits = Limits {
        max_collection_len: 100,
        ..Limits::default()
    };
    expect_runtime_error(
        limited("let v: vec<int> = []; while true { v.push(1); }", limits),
        "more than 100 items",
    );
    expect_runtime_error(
        limited(
            "let d: json = {}; for i in 0..1000 { d[serialize(i)] = i; }",
            limits,
        ),
        "more than 100 keys",
    );
}

#[test]
fn values_cannot_nest_without_bound() {
    let limits = Limits {
        max_value_depth: 10,
        ..Limits::default()
    };
    for src in [
        "let x: json = []; for i in 0..1000 { x = [x]; }",
        "let x: json = {}; for i in 0..1000 { x = { inner: x }; }",
        "let x: json = []; for i in 0..1000 { let y: json = [x]; x = y; }",
        "let x: json = []; for i in 0..1000 { let y: json = []; y.push(x); x = y; }",
    ] {
        expect_runtime_error(limited(src, limits), "nested more than 10 levels");
    }
}

#[test]
fn printing_is_budgeted() {
    let limits = Limits {
        max_output_bytes: 100,
        ..Limits::default()
    };
    expect_runtime_error(
        limited(r#"while true { print("hello"); }"#, limits),
        "printed more than",
    );
}

#[test]
fn the_source_size_is_limited() {
    let mut engine = Engine::new();
    engine.set_limits(Limits {
        max_source_len: 100,
        ..Limits::default()
    });
    let big = format!("let x: int = 1;{}", " ".repeat(200));
    let err = engine.compile(&big).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Parse);
    assert!(err.message.contains("limit"), "{err}");
    assert!(engine.compile("let x: int = 1;").is_ok());
}

#[test]
fn the_untrusted_preset_is_tighter_and_the_unlimited_one_is_looser() {
    let (d, u, x) = (Limits::default(), Limits::untrusted(), Limits::unlimited());
    assert!(u.max_steps < d.max_steps);
    assert!(u.max_duration.is_some());
    assert!(u.max_string_len < d.max_string_len);
    assert_eq!(x.max_steps, None);
    // the limits that protect the native stack never disappear
    assert_eq!(x.max_call_depth, d.max_call_depth);
    assert_eq!(x.max_nesting, d.max_nesting);
    assert_eq!(x.max_value_depth, d.max_value_depth);
}

// ---- hostile source ----------------------------------------------------------------------

fn adversarial_sources() -> Vec<(&'static str, String)> {
    let n = 5_000;
    vec![
        (
            "parentheses",
            format!("let x: int = {}1{};", "(".repeat(n), ")".repeat(n)),
        ),
        ("unary minus", format!("let x: int = {}1;", "-".repeat(n))),
        (
            "logical not",
            format!("let x: bool = {}true;", "!".repeat(n)),
        ),
        (
            "operator chain",
            format!("let x: int = {};", vec!["1"; n].join(" + ")),
        ),
        ("member chain", format!("let x: int = a{};", ".b".repeat(n))),
        ("call chain", format!("let x: int = f{};", "()".repeat(n))),
        ("index chain", format!("let x: int = a{};", "[0]".repeat(n))),
        ("assignment chain", format!("{}1;", "a = ".repeat(n))),
        (
            "ternary chain",
            format!("let x: int = {}1;", "true ? 1 : ".repeat(n)),
        ),
        (
            "nested arrays",
            format!("let x: json = {}{};", "[".repeat(n), "]".repeat(n)),
        ),
        (
            "nested objects",
            format!("let x: json = {}1{};", "{a: ".repeat(n), "}".repeat(n)),
        ),
        (
            "nested calls",
            format!("let x: int = {}1{};", "f(".repeat(n), ")".repeat(n)),
        ),
        (
            "nested blocks",
            format!("{}{}", "{".repeat(n), "}".repeat(n)),
        ),
        (
            "nested ifs",
            format!("{}{}", "if true { ".repeat(n), "}".repeat(n)),
        ),
        (
            "else-if chain",
            format!("if true {{ }} {}", "else if true { } ".repeat(n)),
        ),
        (
            "nested generics",
            format!("let x: {}int{} = [];", "vec<".repeat(n), ">".repeat(n)),
        ),
        (
            "nested decode",
            format!(
                "let x: int = {}1{};",
                "decode<int>(".repeat(n),
                ")".repeat(n)
            ),
        ),
    ]
}

#[test]
fn hostile_nesting_is_a_parse_error_not_a_crash() {
    for (name, src) in adversarial_sources() {
        let err = run(&src).expect_err(name);
        assert_eq!(err.kind, ErrorKind::Parse, "{name}: {err}");
        assert!(err.message.contains("nested too deeply"), "{name}: {err}");
    }
}

#[test]
fn reasonable_nesting_still_works() {
    // 100 terms in one chain and 50 levels of parentheses
    let chain = format!("return {};", vec!["1"; 100].join(" + "));
    assert_eq!(run(&chain).unwrap().0, Value::Int(100));

    let parens = format!("return {}1{};", "(".repeat(50), ")".repeat(50));
    assert_eq!(run(&parens).unwrap().0, Value::Int(1));

    let out = run("let x: vec<vec<vec<int>>> = [[[1]]]; print(\"{}\", x);")
        .unwrap()
        .1;
    assert_eq!(out, ["[[[1]]]"]);
}

#[test]
fn a_nesting_limit_can_be_lowered() {
    let mut engine = Engine::new();
    engine.set_limits(Limits {
        max_nesting: 10,
        ..Limits::default()
    });
    let src = format!("let x: int = {}1{};", "(".repeat(20), ")".repeat(20));
    assert_eq!(engine.compile(&src).unwrap_err().kind, ErrorKind::Parse);
    assert!(engine.compile("let x: int = (((1)));").is_ok());
}

// ---- small fixes ------------------------------------------------------------------------

#[test]
fn a_generic_type_may_touch_the_equals_sign() {
    let out = run(r#"
        let v: vec<int>= [1, 2];
        let w: vec<vec<int>>= [[1]];
        fn f(a: option<int>= null): int { return 7; }
        print("{} {} {}", v.len(), w.len(), f());
        "#)
    .unwrap()
    .1;
    assert_eq!(out, ["2 1 7"]);
}
