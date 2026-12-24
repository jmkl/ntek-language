//! Host <-> script callbacks, in both directions.
//!
//! Run with: `cargo run --example callbacks`
//!
//! The embedding bridge has two halves:
//!
//! 1. **Between runs**: a host function (`on`) receives a script closure
//!    and stores it. The app later calls it with
//!    `Engine::call_value(&script, &handler, args)`.
//! 2. **Mid-run**: a host function registered with
//!    `Engine::register_callback_fn` gets a `HostCtx` and calls script
//!    closures while the script is running (`each`, `sum_by`).
//!
//! The script (`examples/callbacks.ntek`) registers handlers and uses the
//! mid-run helpers; `main` then fires events at the stored handlers.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use ntek::{Engine, Error, Type, Value};

fn main() {
    let mut engine = Engine::new();

    // 1) Stored handlers: `on("key", |ev| ...)` keeps the closure in the app.
    let handlers: Arc<Mutex<HashMap<String, Value>>> = Arc::new(Mutex::new(HashMap::new()));
    {
        let handlers = Arc::clone(&handlers);
        engine.register_fn("on", move |name: String, handler: Value| {
            handlers.lock().unwrap().insert(name, handler);
        });
    }

    // 2) Mid-run callbacks: the host invokes the closure it was given.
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
            let f = args[1].clone();
            for item in items {
                ctx.call(&f, vec![item.clone()])?;
            }
            Ok(Value::Void)
        },
    );
    engine.register_callback_fn(
        "sum_by",
        vec![
            Type::Vec(Box::new(Type::Json)),
            Type::Function(vec![Type::Json], Box::new(Type::Int)),
        ],
        Type::Int,
        |ctx, args| {
            let Value::Vec(items) = &args[0] else {
                return Err(Error::host("sum_by expects a vec"));
            };
            let f = args[1].clone();
            let mut total = 0i64;
            for item in items {
                match ctx.call(&f, vec![item.clone()])? {
                    Value::Int(n) => total += n,
                    other => {
                        return Err(Error::host(format!(
                            "sum_by key must be int, got {}",
                            other.type_of()
                        )));
                    }
                }
            }
            Ok(Value::Int(total))
        },
    );

    let script = engine
        .compile(include_str!("callbacks.ntek"))
        .expect("callbacks.ntek should compile");
    engine.execute(&script).expect("callbacks.ntek should run");

    // 3) Fire events at the stored handlers, from Rust, between runs.
    let events = [
        ("key", Value::json_object([("key", Value::Str("a".into()))])),
        ("key", Value::json_object([("key", Value::Str("q".into()))])),
        ("tick", Value::json_object([("n", Value::Int(7))])),
    ];
    for (name, event) in events {
        let handler = handlers.lock().unwrap().get(name).cloned();
        let Some(handler) = handler else { continue };
        match engine.call_value(&script, &handler, vec![event]) {
            Ok(reply) => println!("{name} -> {reply}"),
            Err(e) => eprintln!("{name} failed: {e}"),
        }
    }
}
