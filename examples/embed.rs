//! Embedding demo: `cargo run --example embed`
//!
//! The app registers Rust functions; scripts call them with JSON, and the app
//! can call script functions with JSON too.

use ntek::{Engine, Value};

fn main() -> Result<(), ntek::Error> {
    let mut engine = Engine::new();

    // Script -> app: `send(endpoint, payload)`. `Value` is "any json".
    engine.register_fn("send", |endpoint: String, payload: Value| {
        println!("-> {endpoint}: {}", payload.to_json().unwrap_or_default());
        true
    });

    engine.run(
        r#"
        json Order = { id: int, items: vec<str>, note: option<str> };

        let order: Order = { id: 42, items: ["apple", "pear"], note: null };
        let sent: bool = send("/orders", order);

        let name: str = "Ann";
        send("/greet", { message: format("hello {name}"), count: order.items.len() });
        "#,
    )?;

    // App -> script: call `handle` with a JSON request, get a JSON response.
    let script = engine.compile(
        r#"
        fn handle(req: json): json {
            // `req.name` would be a runtime error if the key is missing;
            // `get` returns an option instead.
            if let some(value) = req.get("name") {
                if let some(name) = value.as_str() {
                    return { ok: true, reply: format("Hello, {name}!") };
                }
            }
            return { ok: false, error: "missing string field `name`" };
        }
        "#,
    )?;

    for text in [r#"{"name":"Ann"}"#, r#"{"nope":1}"#] {
        let request = Value::from_json(text)?;
        let response = engine.call_fn(&script, "handle", vec![request])?;
        println!("{text} => {}", response.to_json()?);
    }
    Ok(())
}
