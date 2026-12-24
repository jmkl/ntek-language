//! `@global NAME = ...;` — persistent, mutable, engine-wide globals.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use ntek::{Engine, Value};

fn quiet_engine() -> Engine {
    let mut e = Engine::new();
    e.on_print(|_| {});
    e
}

#[test]
fn global_persists_across_runs_on_one_engine() {
    let e = quiet_engine();
    let src = "@global SHOW: bool = false;\nSHOW = !SHOW;\nreturn SHOW;";
    assert_eq!(e.run(src).unwrap(), Value::Bool(true));
    assert_eq!(e.run(src).unwrap(), Value::Bool(false));
    assert_eq!(e.run(src).unwrap(), Value::Bool(true));

    // A new engine has a fresh global table.
    let fresh = quiet_engine();
    assert_eq!(fresh.run(src).unwrap(), Value::Bool(true));
}

#[test]
fn global_survives_call_fn_but_plain_let_reinitialises() {
    let e = quiet_engine();
    let script = e
        .compile(
            "@global COUNT: int = 0;\n\
             let LOCAL: int = 0;\n\
             fn bump(): int { COUNT += 1; LOCAL += 1; return COUNT * 100 + LOCAL; }",
        )
        .unwrap();
    for want in [101, 201, 301] {
        assert_eq!(
            e.call_fn(&script, "bump", vec![]).unwrap(),
            Value::Int(want)
        );
    }
}

#[test]
fn global_initializer_runs_once_only() {
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = calls.clone();
    let mut e = quiet_engine();
    e.register_fn("next_id", move || {
        (counter.fetch_add(1, Ordering::SeqCst) + 1) as i64
    });
    let script = e
        .compile("@global ID = next_id();\nfn get(): int { return ID; }")
        .unwrap();
    assert_eq!(e.call_fn(&script, "get", vec![]).unwrap(), Value::Int(1));
    assert_eq!(e.call_fn(&script, "get", vec![]).unwrap(), Value::Int(1));
    assert_eq!(calls.load(Ordering::SeqCst), 1, "initializer must run once");
}

#[test]
fn global_mutation_before_an_error_persists() {
    let e = quiet_engine();
    let script = e
        .compile(
            "@global SHOW: bool = false;\n\
             fn flip(): bool { SHOW = !SHOW; return SHOW; }\n\
             fn boom(): void { SHOW = !SHOW; let z: int = 1 / 0; }",
        )
        .unwrap();
    assert_eq!(
        e.call_fn(&script, "flip", vec![]).unwrap(),
        Value::Bool(true)
    );
    assert!(e.call_fn(&script, "boom", vec![]).is_err());
    assert_eq!(
        e.call_fn(&script, "flip", vec![]).unwrap(),
        Value::Bool(true)
    );
}

#[test]
fn globals_handle_clear_and_remove() {
    let e = quiet_engine();
    let script = e
        .compile(
            "@global SHOW: bool = false;\n\
             fn flip(): bool { SHOW = !SHOW; return SHOW; }",
        )
        .unwrap();
    assert_eq!(
        e.call_fn(&script, "flip", vec![]).unwrap(),
        Value::Bool(true)
    );

    let handle = e.globals_handle();
    assert!(handle.remove("SHOW"));
    assert!(!handle.remove("SHOW"));
    // Stored value gone: initializer applies again.
    assert_eq!(
        e.call_fn(&script, "flip", vec![]).unwrap(),
        Value::Bool(true)
    );

    handle.clear();
    assert_eq!(
        e.call_fn(&script, "flip", vec![]).unwrap(),
        Value::Bool(true)
    );
}

#[test]
fn global_type_mismatch_across_scripts_is_an_error() {
    let e = quiet_engine();
    e.run("@global X: bool = true;").unwrap();
    let err = e.run("@global X: str = \"a\";").unwrap_err();
    assert!(
        err.to_string().contains("holds a `bool`"),
        "unexpected error: {err}"
    );
}

#[test]
fn global_name_must_be_uppercase() {
    let e = quiet_engine();
    let err = e.compile("@global show = false;").unwrap_err();
    assert!(
        err.to_string().contains("SCREAMING_SNAKE_CASE"),
        "unexpected error: {err}"
    );
    // Digits and underscores are fine after the first letter.
    e.compile("@global BG_EFFECT2 = 1;").unwrap();
}

#[test]
fn global_only_at_top_level() {
    let e = quiet_engine();
    let in_fn = e.compile("fn f() { @global X = 1; }").unwrap_err();
    assert!(
        in_fn.to_string().contains("only allowed at the top level"),
        "unexpected error: {in_fn}"
    );
    let in_block = e.compile("{ @global X = 1; }").unwrap_err();
    assert!(
        in_block
            .to_string()
            .contains("only allowed at the top level"),
        "unexpected error: {in_block}"
    );
}

#[test]
fn unknown_at_token_is_a_lex_error() {
    let e = quiet_engine();
    let err = e.compile("@foo X = 1;").unwrap_err();
    assert!(err.to_string().contains("@foo"), "unexpected error: {err}");
}
