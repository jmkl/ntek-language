//! `defer name(args)`: capturing a call as inert data instead of running
//! it. The captured `Value::Deferred` travels through documents; the
//! embedding host decides when (or whether) to invoke the call.

mod common;

use common::{run, run_with};
use ntek::Value;

#[test]
fn defer_captures_without_running_the_callee() {
    let (v, lines) = run(
        r#"
        fn side(): int { print("RAN"); return 1; }
        return defer side();
        "#,
    )
    .unwrap();
    assert!(
        lines.is_empty(),
        "callee must not run at defer time, printed: {lines:?}"
    );
    assert_eq!(
        v,
        Value::Deferred {
            name: "side".to_string(),
            args: vec![],
        }
    );
}

#[test]
fn defer_evaluates_args_at_defer_time() {
    let (v, _) = run(
        r#"
        fn double(x: int): int { return x * 2; }
        let n = 5;
        let d = defer double(n);
        n = 9;
        return d;
        "#,
    )
    .unwrap();
    // The captured arg is the value at defer time (5), not at dispatch.
    assert_eq!(
        v,
        Value::Deferred {
            name: "double".to_string(),
            args: vec![Value::Int(5)],
        }
    );
}

#[test]
fn defer_targets_host_functions_too() {
    let (v, _) = run_with(
        r#"return defer shout("hi", 3);"#,
        |engine| {
            engine.register_fn(
                "shout",
                |s: String, n: i64| Value::Str(format!("{s}x{n}").into()),
            );
        },
    )
    .unwrap();
    assert_eq!(
        v,
        Value::Deferred {
            name: "shout".to_string(),
            args: vec![Value::Str("hi".into()), Value::Int(3)],
        }
    );
}

#[test]
fn defer_type_checks_the_captured_call() {
    // Unknown name.
    let err = run("return defer nope();").unwrap_err();
    assert!(err.message.contains("unknown function"), "{}", err.message);

    // Wrong argument type.
    let err = run(r#"fn f(x: int): int { return x; } return defer f("s");"#).unwrap_err();
    assert!(err.message.contains("argument"), "{}", err.message);

    // Named arguments are positional-only inside `defer`.
    let err = run(r#"fn f(x: int): int { return x; } return defer f(x: 1);"#).unwrap_err();
    assert!(err.message.contains("named arguments"), "{}", err.message);

    // A variable of the same name cannot be captured by name.
    let err = run(r#"fn f(): int { return 1; } let f = 2; return defer f();"#).unwrap_err();
    assert!(err.message.contains("variable"), "{}", err.message);
}

#[test]
fn defer_flows_like_json_in_data_positions() {
    let (_, lines) = run(
        r#"
        fn f(x: int): int { return x; }
        let o = { action: defer f(2) };
        print(o);
        print(typeof(o));
        "#,
    )
    .unwrap();
    assert_eq!(lines[0], "{action: defer f(2)}");
    assert_eq!(lines[1], "json");
}

#[test]
fn defer_of_imported_fn_carries_canonical_name() {
    fn loader(name: &str, _importer: &str) -> Result<String, String> {
        match name {
            "math" => Ok("fn double(x: int): int { return x * 2; }".to_string()),
            "inner" => Ok(
                "fn helper(x: int): int { return x + 1; }\n\
                 fn make(): json { return { a: defer helper(4) }; }"
                    .to_string(),
            ),
            other => Err(format!("no module `{other}`")),
        }
    }
    // Qualified defer from the main script: alias resolves to the
    // target module's canonical prefix.
    let (v, _) = run_with(
        r#"import math; return defer math::double(3);"#,
        |engine| {
            engine.set_module_loader(loader);
        },
    )
    .unwrap();
    assert_eq!(
        v,
        Value::Deferred {
            name: "math::double".to_string(),
            args: vec![Value::Int(3)],
        }
    );
    // Bare defer inside an imported module: the captured name is
    // qualified with that module, so a host dispatching by name
    // (`defines_fn`/`call_fn`) finds the function.
    let (v, _) = run_with(
        r#"import inner; return inner::make();"#,
        |engine| {
            engine.set_module_loader(loader);
        },
    )
    .unwrap();
    let Value::Object(obj) = &v else {
        panic!("expected object, got {v:?}");
    };
    assert_eq!(
        obj.fields.get("a"),
        Some(&Value::Deferred {
            name: "inner::helper".to_string(),
            args: vec![Value::Int(4)],
        })
    );
}

#[test]
fn deferred_calls_do_not_serialize_to_json() {
    let err = run(r#"fn f(): int { return 1; } return serialize(defer f());"#).unwrap_err();
    assert!(
        err.message.contains("cannot be serialized"),
        "{}",
        err.message
    );
}
