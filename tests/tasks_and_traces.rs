//! `join_timeout`, `cancel` and script stack traces.

mod common;

use common::{lines, run_with};
use ntek::{Engine, Limits};

#[test]
fn a_timed_out_task_can_be_cancelled() {
    let src = r#"
        fn spin(): int { while true { } return 0; }
        let t = spawn(|| { while true { let r = try spin(); } return 1; });
        match t.join_timeout(20) {
            some(x) => print("finished"),
            none => print("timeout"),
        }
        t.cancel();
    "#;
    let out = run_with(src, |e| {
        e.set_limits(Limits {
            max_steps: None,
            max_duration: Some(std::time::Duration::from_secs(20)),
            ..Limits::default()
        });
    });
    out.expect("a cancelled task must not fail the run");
}

#[test]
fn join_timeout_returns_a_finished_result() {
    let src = r#"
        let t = spawn(|| 7);
        match t.join_timeout(5000) {
            some(x) => print("finished"),
            none => print("timeout"),
        }
    "#;
    assert_eq!(lines(src), ["finished"]);
}

#[test]
fn errors_carry_the_script_call_stack() {
    let src = "fn inner(x: int): int { return 1 / x; }
               fn outer(): int { return inner(0); }
               outer();";
    let err = Engine::new().run(src).expect_err("division by zero");
    let names: Vec<&str> = err.trace().iter().map(|f| f.function.as_str()).collect();
    assert_eq!(names, ["inner", "outer"]);
    assert!(err.render(src, "t.ntek").contains("in `inner`, called at 2:"));
}
