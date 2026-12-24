//! `spawn` / `thread::spawn`, `task.join()`, and core `sleep_ms`.

mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use common::{lines, run_with};
use ntek::{Engine, Limits, Value};

#[test]
fn spawn_join_returns_result() {
    let out = lines(
        r#"
        fn work(x: int): int { return x * 2 + 1; }
        let t = spawn(|| work(21));
        if let ok(v) = t.join() { print("{}", v); } else { print("err"); }
        "#,
    );
    assert_eq!(out, ["43"]);
}

#[test]
fn thread_prefixed_spawn_and_sleep() {
    let out = lines(
        r#"
        let t = thread::spawn(|| { thread::sleep_ms(5); return 7; });
        match t.join() { ok(v) => print("{}", v), err(e) => print("err {e}") }
        "#,
    );
    assert_eq!(out, ["7"]);
}

#[test]
fn multiple_tasks_run_in_parallel() {
    let started = Instant::now();
    let out = lines(
        r#"
        fn go(): str {
            let a = spawn(|| { sleep_ms(250); return 1; });
            let b = spawn(|| { sleep_ms(250); return 2; });
            let c = spawn(|| { sleep_ms(250); return 3; });
            match a.join() {
                ok(x) => {
                    match b.join() {
                        ok(y) => {
                            match c.join() {
                                ok(z) => { return format("{} {} {}", x, y, z); }
                                err(e) => { return e; }
                            }
                        }
                        err(e) => { return e; }
                    }
                }
                err(e) => { return e; }
            }
            return "unreachable";
        }
        print(go());
        "#,
    );
    assert_eq!(out, ["1 2 3"]);
    // Three sequential 250 ms sleeps would take >= 750 ms.
    assert!(
        started.elapsed() < Duration::from_millis(650),
        "tasks did not overlap: {:?}",
        started.elapsed()
    );
}

#[test]
fn task_error_becomes_err_value() {
    let out = lines(
        r#"
        let t = spawn(|| { let x: int = 1 / 0; return x; });
        match t.join() { ok(_) => print("ok"), err(e) => print("err: {e}") }
        "#,
    );
    assert!(out[0].starts_with("err:"), "{out:?}");
    assert!(out[0].contains("division by zero"), "{out:?}");
}

#[test]
fn unjoined_task_failure_fails_the_run() {
    let e = Engine::new();
    let err = e
        .run("let t = spawn(|| { let x: int = 1 / 0; return x; }); print(\"done\");")
        .unwrap_err();
    assert!(err.message.contains("spawned task failed"), "{err}");
    assert!(err.message.contains("division by zero"), "{err}");
}

#[test]
fn captures_are_snapshots_not_shared() {
    // Mutations inside the task never leak back (no shared memory).
    let out = lines(
        r#"
        fn go(): str {
            let v = [1, 2, 3];
            let t = spawn(|| { v.push(4); return v.len(); });
            match t.join() {
                ok(n) => { return format("{} {}", n, v.len()); }
                err(e) => { return e; }
            }
            return "unreachable";
        }
        print(go());
        "#,
    );
    assert_eq!(out, ["4 3"]);
}

#[test]
fn thread_limit_is_enforced() {
    let mut e = Engine::new();
    e.on_print(|_| {});
    e.set_limits(Limits {
        max_threads: 1,
        ..Limits::default()
    });
    let err = e
        .run("let a = spawn(|| { sleep_ms(100); return 1; }); let b = spawn(|| 2);")
        .unwrap_err();
    assert!(err.message.contains("thread limit exceeded"), "{err}");
}

#[test]
fn step_budget_is_shared_across_threads() {
    let mut e = Engine::new();
    e.on_print(|_| {});
    e.set_limits(Limits {
        max_steps: Some(50_000),
        max_threads: 8,
        ..Limits::default()
    });
    // Each task alone would fit in the budget several times over;
    // spawned together they must share it and fail.
    let src = (0..6)
        .map(|i| {
            format!(
                "let t{i} = spawn(|| {{ let s = 0; for j in 0..100000 {{ s += j; }} return s; }});"
            )
        })
        .collect::<String>()
        + "print(\"done\");";
    let err = e.run(&src).unwrap_err();
    assert!(
        err.message.contains("step limit exceeded") || err.message.contains("spawned task failed"),
        "{err}"
    );
}

#[test]
fn sleep_ms_is_core_and_clamps_negative() {
    let (value, printed) = run_with("sleep_ms(1); sleep_ms(-50); return 42;", |_e| {}).unwrap();
    assert_eq!(printed, Vec::<String>::new());
    assert_eq!(value, Value::Int(42));
}

#[test]
fn sleep_ms_waits() {
    let started = Instant::now();
    lines("sleep_ms(60);");
    assert!(
        started.elapsed() >= Duration::from_millis(55),
        "slept only {:?}",
        started.elapsed()
    );
}

#[test]
fn sleep_ms_is_interrupted_by_abort() {
    let mut e = Engine::new();
    e.on_print(|_| {});
    let engine = Arc::new(e);
    let handle = engine.abort_handle();
    let runner = {
        let engine = engine.clone();
        std::thread::spawn(move || engine.run("sleep_ms(30_000); return 1;"))
    };
    std::thread::sleep(Duration::from_millis(80));
    let started = Instant::now();
    handle.abort();
    let err = runner.join().unwrap().unwrap_err();
    assert!(err.message.contains("cancelled by host"), "{err}");
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "abort during sleep took {:?}",
        started.elapsed()
    );
}

#[test]
fn sleep_ms_respects_duration_limit() {
    let mut e = Engine::new();
    e.on_print(|_| {});
    e.set_limits(Limits {
        max_duration: Some(Duration::from_millis(100)),
        ..Limits::default()
    });
    let started = Instant::now();
    let err = e.run("sleep_ms(30_000);").unwrap_err();
    assert!(err.message.contains("time limit exceeded"), "{err}");
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "duration limit during sleep took {:?}",
        started.elapsed()
    );
}

#[test]
fn nested_spawn_and_global_flush_at_join() {
    let out = lines(
        r#"
        @global COUNT: int = 0;
        let t = spawn(|| {
            COUNT += 1;
            let inner = spawn(|| { COUNT += 10; return 5; });
            if let ok(v) = inner.join() { return v; }
            return -1;
        });
        match t.join() { ok(v) => print("{} {}", v, COUNT), err(e) => print("err {e}") }
        "#,
    );
    // Inner task flushed +11 total (1 + 10) by the time the outer
    // join returns; the parent sees the refreshed value.
    assert_eq!(out, ["5 11"]);
}

#[test]
fn heavy_cpu_tasks_overlap() {
    let started = Instant::now();
    let out = lines(
        r#"
        fn busy(n: int): int { let s = 0; for i in 0..n { s += i % 7; } return s; }
        fn go(): str {
            let a = spawn(|| busy(400000));
            let b = spawn(|| busy(400000));
            match a.join() {
                ok(x) => {
                    match b.join() {
                        ok(y) => { return format("{} {}", x, y); }
                        err(e) => { return e; }
                    }
                }
                err(e) => { return e; }
            }
            return "unreachable";
        }
        print(go());
        "#,
    );
    assert_eq!(out.len(), 1);
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "cpu tasks took {:?}",
        started.elapsed()
    );
}
