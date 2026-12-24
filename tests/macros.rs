//! `#[ntek_fn]`: attribute macro that registers a Rust function as a host
//! function (see examples/ntek_fn.rs for the readable walkthrough).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use ntek::host::{Callback, HostCtx, State};
use ntek::{Engine, Error, IntoValue, ToJsonValue, Value, ntek_fn};

/// App state shared with handlers: the stored script closures.
#[derive(Default)]
struct AppState {
    handlers: Mutex<HashMap<String, Value>>,
}

#[ntek_fn]
fn on(state: State<AppState>, name: String, handler: Value) {
    state.handlers.lock().unwrap().insert(name, handler);
}

#[ntek_fn]
/// Doubles every number in `items` and sums them.
fn sum_doubled(items: Vec<i64>) -> i64 {
    items.iter().map(|n| n * 2).sum()
}

#[ntek_fn(name = "apply_each")]
fn each(items: Vec<Value>, mut f: Callback) -> Result<(), Error> {
    for item in items {
        f.call(vec![item])?;
    }
    Ok(())
}

#[ntek_fn]
fn where_am_i(ctx: &mut HostCtx, depth: i64) -> i64 {
    depth + ctx.span().start as i64 * 0
}

#[derive(Debug, PartialEq, ToJsonValue, IntoValue)]
struct Reply {
    ok: bool,
}

#[ntek_fn(ret = json)]
fn make_reply(flag: bool) -> Reply {
    Reply { ok: flag }
}

#[ntek_fn]
fn explode() -> Result<i64, Error> {
    Err(Error::host("boom"))
}

#[test]
fn state_is_injected_and_handlers_run_later() {
    let mut engine = Engine::new();
    engine.set_state(AppState::default());
    engine.register(ntek::reg![on]);
    let script = engine
        .compile(r#"fn install() { on("key", |ev: json| { return ev.key; }); }"#)
        .unwrap();
    engine.call_fn(&script, "install", vec![]).unwrap();

    // The handler the script stored lives in the app state...
    let handler = engine
        .state::<AppState>()
        .unwrap()
        .handlers
        .lock()
        .unwrap()
        .get("key")
        .cloned()
        .expect("handler stored");
    // ...and the app calls it later with an event.
    let event = Value::json_object([("key", Value::Str("x".into()))]);
    let reply = engine.call_value(&script, &handler, vec![event]).unwrap();
    assert_eq!(reply, Value::Str("x".into()));
}

#[test]
#[should_panic(expected = "no application state")]
fn registering_without_state_fails_at_startup() {
    let mut engine = Engine::new();
    engine.register(ntek::reg![on]);
}

#[test]
fn registered_functions_work_from_scripts() {
    let mut engine = Engine::new();
    // Registration as a builder step: each `reg!` is one list.
    engine
        .register(ntek::reg![sum_doubled, each, where_am_i])
        .register(ntek::reg![
            make_reply, // the Rust fn name; the script sees `apply_each` for `each`
            explode,
        ]);

    // `///` lines on the function become the host documentation.
    let sigs = engine.host_signatures();
    let sd = sigs.iter().find(|s| s.name == "sum_doubled").unwrap();
    assert!(
        sd.doc.as_deref().unwrap_or("").contains("Doubles"),
        "doc missing: {:?}",
        sd.doc
    );

    let out = Arc::new(Mutex::new(Vec::<String>::new()));
    let sink = out.clone();
    engine.on_print(move |line| sink.lock().unwrap().push(line.to_string()));

    engine
        .run(
            r#"
            print("{}", sum_doubled([1, 2, 3]));
            apply_each(["a", "b"], |x| print("item {}", x));
            print("{}", where_am_i(7));
            print(make_reply(true));
            "#,
        )
        .unwrap();
    assert_eq!(
        *out.lock().unwrap(),
        ["12", "item a", "item b", "7", r#"{"ok": true}"#]
    );

    // The `Result<_, ntek::Error>` return raises a script runtime error.
    let err = engine.run("explode();").unwrap_err();
    assert!(err.message.contains("boom"), "{err}");

    // Calling a callback host function from Rust without an interpreter
    // is an error, not a panic (arity checked first, then the context).
    let err = engine
        .call_host_fn("apply_each", &[Value::Vec(vec![]), Value::Void])
        .unwrap_err();
    assert!(err.message.contains("running interpreter"), "{err}");
}
