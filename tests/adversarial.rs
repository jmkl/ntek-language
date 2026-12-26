//! Hostile scripts: each must end in a structured error (or a clean result),
//! never a panic, a hang, a stack overflow or an unbounded allocation.

mod common;

use std::time::{Duration, Instant};

use common::{Outcome, lines, run_with};
use ntek::{Engine, ErrorKind, Limits};

fn limited(src: &str, limits: Limits) -> Outcome {
    run_with(src, move |e| {
        e.set_limits(limits);
        e.on_print(|_| {});
    })
}

fn fails_with(src: &str, limits: Limits, needle: &str) {
    let err = limited(src, limits).expect_err("the script must be stopped");
    assert!(
        err.message.contains(needle),
        "wanted `{needle}`, got: {err}"
    );
}

fn steps(n: u64) -> Limits {
    Limits {
        max_steps: Some(n),
        ..Limits::default()
    }
}

// ---- fuel ------------------------------------------------------------------

#[test]
fn try_cannot_swallow_the_step_limit() {
    let src = "fn spin(): int { while true { } return 0; }
               while true { let r = try spin(); }";
    fails_with(src, steps(10_000), "step limit");
}

#[test]
fn small_step_budgets_are_enforced() {
    fails_with("for i in 0..500 { }", steps(100), "step limit");
}

// ---- memory and stack ------------------------------------------------------

#[test]
fn copies_count_against_the_allocation_budget() {
    let limits = Limits {
        max_steps: None,
        max_alloc_bytes: 1_000_000,
        ..Limits::default()
    };
    let src = r#"let s = "x".repeat(1000); let v = [s]; while true { v.push(s); }"#;
    fails_with(src, limits, "allocation limit");
}

#[test]
fn closure_chains_cannot_overflow_the_native_stack() {
    let src = "let f = || 0; for i in 0..1000000 { f = || f(); }";
    fails_with(src, Limits::default(), "closure captures are nested");
}

#[test]
fn encoders_respect_the_size_limits() {
    let limits = Limits {
        max_string_len: 100,
        max_collection_len: 10,
        ..Limits::default()
    };
    fails_with(
        r#"let h = hex_encode("x".repeat(80));"#,
        limits,
        "string is longer",
    );
    fails_with(
        r#"let b = utf8_bytes("x".repeat(100));"#,
        limits,
        "more than",
    );
}

#[test]
fn huge_patterns_are_rejected() {
    let src = r#"let p = "a?".repeat(100000); let b = "x".matches(p);"#;
    fails_with(src, Limits::default(), "too complex");
}

#[test]
fn sorting_nans_does_not_panic() {
    let src = r#"
        let big = pow(10.0, 308.0) * 10.0;
        let nan = big - big;
        let v = [1.0];
        for i in 0..200 { v.push(nan); v.push(float(200 - i)); }
        v.sort();
        print("{}", v.len());
    "#;
    assert_eq!(lines(src), ["401"]);
}

#[test]
fn in_place_append_keeps_its_meaning() {
    let src = r#"let s = ""; for i in 0..1000 { s += "ab"; } print("{}", s.len());"#;
    assert_eq!(lines(src), ["2000"]);
}

// ---- parser ----------------------------------------------------------------

fn parse_bomb(src: String, needle: &str) {
    let err = limited(&src, Limits::default()).expect_err("must not parse");
    assert_eq!(err.kind, ErrorKind::Parse, "{err}");
    assert!(err.message.contains(needle), "{err}");
}

#[test]
fn lambda_bomb() {
    parse_bomb(
        format!("let f = {}1;", "|| ".repeat(100_000)),
        "nested too deeply",
    );
}

#[test]
fn placeholder_path_bomb() {
    parse_bomb(
        format!("let a = 1; print(\"{{a{}}}\");", ".a".repeat(100_000)),
        "path is too long",
    );
}

#[test]
fn chains_nested_in_parentheses_add_up() {
    let mut expr = String::from("1");
    for _ in 0..150 {
        expr = format!("({expr}{})", " + 1".repeat(150));
    }
    parse_bomb(format!("let x = {expr};"), "nested too deeply");
}

// ---- tasks and locking -----------------------------------------------------

#[test]
fn a_task_cannot_return_a_task_handle() {
    let src = "let a = spawn(|| 1); let b = spawn(|| a);";
    fails_with(src, Limits::default(), "task handle");
}

#[test]
fn a_panicking_worker_does_not_hang_join() {
    let mut engine = Engine::new();
    engine.on_print(|_| panic!("host callback panic"));
    engine.set_limits(Limits {
        max_duration: Some(Duration::from_secs(5)),
        ..Limits::default()
    });
    let started = Instant::now();
    let _ = engine.run(r#"let t = spawn(|| { print("x"); return 1; }); let r = t.join();"#);
    assert!(started.elapsed() < Duration::from_secs(4));
}

#[test]
fn join_honours_the_time_limit() {
    let limits = Limits {
        max_duration: Some(Duration::from_millis(200)),
        ..Limits::default()
    };
    let started = Instant::now();
    let _ = limited(
        "let t = spawn(|| { sleep_ms(60000); return 1; }); let r = t.join();",
        limits,
    );
    assert!(started.elapsed() < Duration::from_secs(10));
}

// ---- layout ----------------------------------------------------------------

#[test]
fn value_stays_small() {
    assert!(std::mem::size_of::<ntek::Value>() <= 64);
}
