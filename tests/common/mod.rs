#![allow(dead_code)]

use std::sync::{Arc, Mutex};

use ntek::{Engine, Error, Value};

pub type Outcome = Result<(Value, Vec<String>), Error>;

/// Run a script on a thread with a large stack (deep script recursion uses a
/// lot of native stack in debug builds) and capture everything it prints.
pub fn run(src: &str) -> Outcome {
    run_with(src, |_| {})
}

pub fn run_with(src: &str, setup: impl FnOnce(&mut Engine) + Send + 'static) -> Outcome {
    let src = src.to_string();
    std::thread::Builder::new()
        .stack_size(64 * 1024 * 1024)
        .spawn(move || -> Outcome {
            let out = Arc::new(Mutex::new(Vec::<String>::new()));
            let sink = Arc::clone(&out);
            let mut engine = Engine::new();
            engine.on_print(move |line| sink.lock().unwrap().push(line.to_string()));
            setup(&mut engine);
            let value = engine.run(&src)?;
            let lines = out.lock().unwrap().clone();
            Ok((value, lines))
        })
        .expect("failed to spawn interpreter thread")
        .join()
        .expect("interpreter thread panicked")
}

/// Printed lines of a script that must succeed.
pub fn lines(src: &str) -> Vec<String> {
    match run(src) {
        Ok((_, lines)) => lines,
        Err(e) => panic!("script failed: {e}\n--- source ---\n{src}"),
    }
}
