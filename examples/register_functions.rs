//! Example of embedding `ntek` in Rust and registering host functions.
//!
//! Run with: `cargo run --example register_functions`

use std::sync::{Arc, Mutex};

use ntek::{Engine, Error};

#[derive(Debug, Default)]
struct AppState {
    logs: Vec<String>,
    total_score: i64,
}

/// Embeds the `ntek` engine, registers Rust functions, runs a script that calls
/// them, and returns the resulting Rust-side state.
fn run_embedded_script(script_src: &str) -> Result<AppState, Error> {
    let mut engine = Engine::new();
    let state = Arc::new(Mutex::new(AppState::default()));

    // 1. Register a stateless Rust function callable from ntek.
    engine.register_fn("multiply_and_add", |a: i64, b: i64, bonus: i64| -> i64 {
        let result = a * b + bonus;
        println!("[Rust] multiply_and_add({a}, {b}, {bonus}) -> {result}");
        result
    });

    // 2. Register a stateful Rust function that logs messages on the Rust side.
    let log_state = Arc::clone(&state);
    engine.register_fn("log_event", move |event: String| {
        println!("[Rust] log_event: {event}");
        log_state.lock().unwrap().logs.push(event);
    });

    // 3. Register a stateful Rust function that updates a score on the Rust side.
    let score_state = Arc::clone(&state);
    engine.register_fn("add_score", move |player: String, points: i64| -> i64 {
        let mut guard = score_state.lock().unwrap();
        guard.total_score += points;
        println!(
            "[Rust] add_score({player}, {points}) -> total_score = {}",
            guard.total_score
        );
        guard.total_score
    });

    // Run the ntek script; it will call the registered Rust functions.
    engine.run(script_src)?;

    // Extract the final state to return to the caller.
    let final_state = std::mem::take(&mut *state.lock().unwrap());
    Ok(final_state)
}

fn main() -> Result<(), Error> {
    let script = r#"
        log_event("script started");

        let combo: int = multiply_and_add(3, 10, 5);
        let total1: int = add_score("Alice", combo);
        let total2: int = add_score("Bob", 15);

        log_event(format("finished with totals: {total1}, {total2}"));
    "#;

    let state = run_embedded_script(script)?;
    println!("\nFinal Rust state: {state:#?}");
    Ok(())
}
