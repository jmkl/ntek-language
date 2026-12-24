//! The embedding tour: the Rust host API in one file.
//!
//! Run with: `cargo run --example embed_tour`
//!
//! The scripting side is `examples/tour.ntek`; this file covers what the
//! host can do around it, section by section:
//!
//!   1. engine setup (print sink, limits)
//!   2. typed host functions          `register_fn`
//!   3. raw host functions            `register_raw_fn`
//!   4. callback host functions       `register_callback_fn` + `HostCtx`
//!   5. host-defined opaque types     `register_host_type`
//!   6. the attribute macro           `#[ntek_fn]`, `reg!`, `Engine::register`,
//!                                    `Callback`, `State<T>`, derives
//!   7. documentation + manifests     `set_host_doc`, `host_signatures`
//!   8. compiling once, calling in    `compile`, `call_fn`, `call_value`
//!   9. `@global` state across runs    `globals_handle`
//!  10. cancellation                  `abort_handle`
//!
//! File imports are in `examples/modules/`; the IO/terminal libraries in
//! `examples/io.ntek` and `examples/menu.ntek`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use ntek::host::{Callback, State};
use ntek::{Engine, Error, IntoValue, Limits, ToJsonValue, Type, Value, ntek_fn};

// ---- 6. #[ntek_fn]: registration without the boilerplate --------------------
//
// The attribute generates `register_<name>(engine)` next to the function.
// Parameters convert with `FromValue`, `///` lines become hover docs, and
// `Result<T, ntek::Error>` raises a script runtime error.

#[derive(Default)]
struct AppState {
    handlers: Mutex<HashMap<String, Value>>,
}

/// Sums the doubled items.
#[ntek_fn]
fn sum_doubled(items: Vec<i64>) -> i64 {
    items.iter().map(|n| n * 2).sum()
}

/// Calls the script closure `f` for every item.
#[ntek_fn(name = "apply_each")]
fn each_item(items: Vec<Value>, mut f: Callback) -> Result<(), Error> {
    for item in items {
        f.call(vec![item])?;
    }
    Ok(())
}

/// Stores a handler in the application state (State<T> is injected).
#[ntek_fn]
fn on(state: State<AppState>, name: String, handler: Value) {
    state.handlers.lock().unwrap().insert(name, handler);
}

#[derive(ToJsonValue, IntoValue)]
struct Reply {
    ok: bool,
}

/// `ret = json` declares the script type for a struct return.
#[ntek_fn(ret = json)]
fn make_reply(flag: bool) -> Reply {
    Reply { ok: flag }
}

fn main() -> ntek::Result<()> {
    // 1. Engine setup: capture print output, keep the default limits
    //    (or tighten them for untrusted scripts).
    let mut engine = Engine::new();
    let printed: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&printed);
    engine.on_print(move |line| sink.lock().unwrap().push(line.to_string()));
    engine.set_limits(Limits {
        max_steps: Some(1_000_000),
        ..Limits::default()
    });

    // 2. Typed host functions: the script signature is derived from the
    //    Rust parameter/return types (i64 = int, String = str, ...).
    engine.register_fn("add", |a: i64, b: i64| a + b);

    // 3. Raw host functions: over Values, and they may fail.
    engine.register_raw_fn("len_of", vec![Type::Json], Type::Int, |args| {
        let n = match &args[0] {
            Value::Str(s) => s.chars().count(),
            Value::Vec(v) => v.len(),
            Value::Object(o) => o.fields.len(),
            _ => 0,
        };
        Ok(Value::Int(n as i64))
    });

    // 4. Callback host functions: they receive a HostCtx and may call
    //    script closures while the script runs.
    engine.register_callback_fn(
        "each",
        vec![
            Type::Vec(Box::new(Type::Json)),
            Type::Function(vec![Type::Json], Box::new(Type::Void)),
        ],
        Type::Void,
        |ctx, args| {
            let Value::Vec(items) = &args[0] else {
                return Err(Error::host("each expects a vec"));
            };
            for item in items {
                ctx.call(&args[1], vec![item.clone()])?;
            }
            Ok(Value::Void)
        },
    );

    // 5. Host-defined opaque types: a Rust value behind an Arc, nominal
    //    in the script (`Window`), cheap to clone, never deep-copied.
    engine.register_host_type("Window");
    engine.register_fn("open_window", |title: String| -> Value {
        Value::host("Window", title)
    });
    engine.register_fn("window_title", |w: Value| -> String {
        w.downcast_host::<String>()
            .cloned()
            .unwrap_or_else(|| "<not a window>".into())
    });

    // 6. The macro layer: state first (State<T> params read it), then the
    //    registration lists as builder steps.
    engine.set_state(AppState::default());
    engine
        .register(ntek::reg![sum_doubled, each_item])
        .register(ntek::reg![on, make_reply]);

    // 7. Documentation rides along in host_signatures (editor tooling).
    engine.set_host_doc("add", "Adds two ints.");
    let names: Vec<String> = engine
        .host_signatures()
        .iter()
        .map(|h| h.name.clone())
        .collect();
    println!("7. registered: {names:?}");

    // 8. Compile once; call named functions and stored closures.
    let script = engine.compile(
        r#"
        @global HITS: int = 0;

        fn demo() {
            print("add: {}", add(1, 2));
            print("len: {} {}", len_of("héllo"), len_of([1, 2]));
            each([1, 2], |x| print("each {}", x));
            let w = open_window("main");
            print("window: {}", window_title(w));
            print("sum_doubled: {}", sum_doubled([1, 2, 3]));
            apply_each(["a", "b"], |x: json| print("macro each {}", x));
            on("key", |ev: json| { return format("handled {}", ev.key); });
            print("reply: {}", make_reply(true));
        }

        fn make_handler(): fn(int) -> int {
            return |x| x + HITS;
        }

        demo();
        "#,
    )?;
    engine.execute(&script)?;

    // A closure the script handed out (here: stored in the app state by
    // `on`) can be called later, from Rust.
    let handler = engine
        .state::<AppState>()
        .and_then(|s| s.handlers.lock().unwrap().get("key").cloned());
    if let Some(handler) = handler {
        let event = Value::json_object([("key", Value::Str("q".into()))]);
        let reply = engine.call_value(&script, &handler, vec![event])?;
        println!("8. handler reply: {reply}");
    }
    let handler = engine.call_fn(&script, "make_handler", vec![])?;
    let out = engine.call_value(&script, &handler, vec![Value::Int(41)])?;
    println!("8. call_value: {out}");

    // 9. @global values persist on the engine between calls.
    let hits = engine.globals_handle();
    println!("9. globals stored: {}", hits.remove("HITS"));

    // 10. Cancellation: an abort handle stops a running evaluation.
    let abort = engine.abort_handle();
    abort.abort();
    let stopped = engine.run("let x = 1;");
    println!("10. aborted run: {}", stopped.is_err());
    abort.reset();

    println!("printed lines: {:?}", printed.lock().unwrap());
    Ok(())
}
