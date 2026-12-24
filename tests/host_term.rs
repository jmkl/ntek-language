use ntek::{Engine, Value};

/// With the `terminal` feature, the terminal host functions register
/// (and `key_in` times out quietly without a TTY); without it, none
/// of them exist. Either way this test must pass headless — it never
/// calls `term_enter`, which would switch the developer's terminal
/// into raw mode.
#[test]
fn terminal_fns_follow_the_feature_flag() {
    let mut engine = Engine::new();
    #[cfg(feature = "terminal")]
    {
        ntek::register_terminal_fns(&mut engine);
        for name in [
            "term_enter",
            "term_leave",
            "term_clear",
            "term_at",
            "term_size",
            "key_in",
            "menu",
            "menu_multi",
        ] {
            assert!(engine.has_fn(name), "`{name}` should be registered");
        }
        // No TTY in the test harness: polling just times out to none.
        let v = engine
            .call_host_fn("key_in", &[Value::Int(1)])
            .expect("key_in should not raise without a TTY");
        assert_eq!(v, Value::Option(None));
    }
    #[cfg(not(feature = "terminal"))]
    {
        assert!(
            !engine.has_fn("key_in"),
            "terminal fns must stay out of default builds"
        );
    }
}
