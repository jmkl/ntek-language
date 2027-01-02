use ntek::{Engine, Value};

#[test]
fn registers_and_calls_typed_host_fns() {
    let mut engine = Engine::new();
    engine.register_fn("add", |a: i64, b: i64| a + b);
    engine.register_fn("shout", |s: String| s.to_uppercase());
    engine.register_fn("ping", || true);

    assert!(engine.has_fn("add"));
    assert_eq!(
        engine
            .call_host_fn("add", &[Value::Int(2), Value::Int(3)])
            .unwrap(),
        Value::Int(5)
    );
    assert_eq!(
        engine
            .call_host_fn("shout", &[Value::Str("hi".into())])
            .unwrap(),
        Value::Str("HI".into())
    );
    assert_eq!(engine.call_host_fn("ping", &[]).unwrap(), Value::Bool(true));
}

#[test]
fn int_is_accepted_where_float_is_expected() {
    let mut engine = Engine::new();
    engine.register_fn("half", |x: f64| x / 2.0);
    assert_eq!(
        engine.call_host_fn("half", &[Value::Int(5)]).unwrap(),
        Value::Float(2.5)
    );
}

#[test]
fn flush_calls_the_engine_hook() {
    // Regression: `flush()` used to clone the engine's flush closure
    // and drop it without calling it, so buffered `write` output only
    // appeared at the next newline or exit.
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = calls.clone();
    let mut engine = Engine::new();
    engine.on_flush(move || {
        counter.fetch_add(1, Ordering::SeqCst);
    });
    engine.run(r#"write("x"); flush(); flush(); write("y");"#).unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

#[test]
fn bad_host_arguments_are_errors_not_panics() {
    let mut engine = Engine::new();
    engine.register_fn("add", |a: i64, b: i64| a + b);
    assert!(
        engine
            .call_host_fn("add", &[Value::Str("x".into()), Value::Int(1)])
            .is_err()
    );
    assert!(engine.call_host_fn("add", &[Value::Int(1)]).is_err());
    assert!(engine.call_host_fn("missing", &[]).is_err());
}

#[test]
fn vec_and_option_round_trip() {
    let mut engine = Engine::new();
    engine.register_fn("first", |xs: Vec<i64>| xs.first().copied());
    let out = engine
        .call_host_fn("first", &[Value::Vec(vec![Value::Int(7)])])
        .unwrap();
    assert_eq!(out, Value::Option(Some(Box::new(Value::Int(7)))));
}
