//! `#[ntek_fn]`: register host functions without the boilerplate.
//!
//! Run with: `cargo run --example ntek_fn`
//!
//! The attribute generates `register_<fn_name>(engine)` next to the
//! function. Signature rules:
//! - `&mut HostCtx` parameters are injected (not script arguments),
//! - `Callback` parameters wrap a script closure the body can call,
//! - other parameters convert with `FromValue`,
//! - the return converts with `IntoValue`; `Result<T, ntek::Error>`
//!   raises a script runtime error.
//!
//! Options: `#[ntek_fn(name = "wire_name", ret = json)]`.

use std::collections::HashMap;
use std::sync::Mutex;

use ntek::host::{Callback, State};
use ntek::{Engine, Error, IntoValue, ToJsonValue, Value, ntek_fn};

/// App state shared with `on`: the handlers the script registers.
#[derive(Default)]
struct AppState {
    handlers: Mutex<HashMap<String, Value>>,
}

/// Store a handler for later. The `State` parameter is filled in from
/// the engine and is invisible to the script: `on("key", |ev| ...)`.
#[ntek_fn]
fn on(state: State<AppState>, name: String, handler: Value) {
    state.handlers.lock().unwrap().insert(name, handler);
}

/// Doubles every number and sums the results.
#[ntek_fn]
fn sum_doubled(items: Vec<i64>) -> i64 {
    items.iter().map(|n| n * 2).sum()
}

/// Calls `f` for every item.
#[ntek_fn(name = "apply_each")]
fn each(items: Vec<Value>, mut f: Callback) -> Result<(), Error> {
    for item in items {
        f.call(vec![item])?;
    }
    Ok(())
}

/// A host struct handed to the script as json.
#[derive(ToJsonValue, IntoValue)]
struct Reply {
    ok: bool,
}

/// `ret = json` declares the script type for a struct without Typed.
#[ntek_fn(ret = json)]
fn make_reply(flag: bool) -> Reply {
    Reply { ok: flag }
}

fn main() {
    let mut engine = Engine::new();
    // The state is only needed by `on`; set it before registering.
    engine.set_state(AppState::default());
    // Registration as a builder step: one list per API, chainable.
    engine
        .register(ntek::reg![sum_doubled, each])
        .register(ntek::reg![make_reply, on]);

    let script = engine
        .compile(include_str!("ntek_fn.ntek"))
        .expect("ntek_fn.ntek should compile");
    engine.execute(&script).expect("ntek_fn.ntek should run");
    let path = std::path::Path::new(".ntek").join("ntek-lsp.json");
    engine.write_host_manifest(&path).unwrap();

    // The app fires the stored handler later; the handler closure lives in
    // the app state and is called through Engine::call_value.
    let handler = engine
        .state::<AppState>()
        .expect("state was set")
        .handlers
        .lock()
        .unwrap()
        .get("key")
        .cloned();
    if let Some(handler) = handler {
        let event = Value::json_object([("key", Value::Str("q".into()))]);
        match engine.call_value(&script, &handler, vec![event]) {
            Ok(reply) => println!("handler -> {reply}"),
            Err(e) => eprintln!("handler failed: {e}"),
        }
    }
}
