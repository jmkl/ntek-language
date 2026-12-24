//! `@js name(params) { raw JS }@` — typed JS snippet declarations.

use ntek::{Engine, Type, Value};

fn quiet_engine() -> Engine {
    let mut e = Engine::new();
    e.on_print(|_| {});
    e
}

const TOGGLE: &str = "@js toggleLayer(value: bool) {\n\
    if (value) {\n\
    console.log(value);\n\
    }\n\
}@";

fn expected_toggle(arg: &str) -> String {
    format!(
        "async function toggleLayer(value) {{\n\
         if (typeof value !== \"boolean\") throw new Error(\"toggleLayer: value must be bool\");\n\
         if (value) {{\n\
         console.log(value);\n\
         }}\n\
         }}\n\
         await toggleLayer({arg});\n"
    )
}

#[test]
fn serialize_call_renders_definition_guard_and_call() {
    let e = quiet_engine();
    let src = format!("{TOGGLE}\nreturn serialize(toggleLayer(true));");
    assert_eq!(
        e.run(&src).unwrap(),
        Value::Str(expected_toggle("true").into())
    );
}

#[test]
fn serialize_bare_name_renders_definition_only() {
    let e = quiet_engine();
    let src = format!("{TOGGLE}\nreturn serialize(toggleLayer);");
    let Value::Str(text) = e.run(&src).unwrap() else {
        panic!("expected str");
    };
    assert!(
        text.starts_with("async function toggleLayer(value) {"),
        "{text}"
    );
    assert!(!text.contains("toggleLayer(true)"), "{text}");
    assert!(text.ends_with("}\n"), "{text}");
}

#[test]
fn call_result_flows_into_a_json_payload() {
    let e = quiet_engine();
    let src = format!(
        "{TOGGLE}\nlet data: json = {{script: serialize(toggleLayer(false))}};\nreturn data.script;"
    );
    assert_eq!(
        e.run(&src).unwrap(),
        Value::Str(expected_toggle("false").into())
    );
}

#[test]
fn stored_js_value_is_callable() {
    let e = quiet_engine();
    let src = format!("{TOGGLE}\nlet f = toggleLayer;\nreturn serialize(f(true));");
    assert_eq!(
        e.run(&src).unwrap(),
        Value::Str(expected_toggle("true").into())
    );
}

#[test]
fn typeof_a_call_is_js() {
    let e = quiet_engine();
    let src = format!("{TOGGLE}\nreturn typeof(toggleLayer(true));");
    assert_eq!(e.run(&src).unwrap(), Value::Type(Type::Js));
}

#[test]
fn wrong_argument_type_is_a_compile_error() {
    let e = quiet_engine();
    let src = format!("{TOGGLE}\nreturn toggleLayer(1);");
    let err = e.compile(&src).unwrap_err();
    assert!(err.to_string().contains("bool"), "unexpected error: {err}");
}

#[test]
fn named_arguments_are_rejected() {
    let e = quiet_engine();
    let src = format!("{TOGGLE}\nreturn toggleLayer(value: true);");
    let err = e.compile(&src).unwrap_err();
    assert!(
        err.to_string()
            .contains("named arguments are not supported"),
        "unexpected error: {err}"
    );
}

#[test]
fn js_values_refuse_json_serialization() {
    let e = quiet_engine();
    let src =
        format!("{TOGGLE}\nlet data: json = {{code: toggleLayer(true)}};\nreturn serialize(data);");
    let err = e.run(&src).unwrap_err();
    assert!(
        err.to_string().contains("cannot be serialized to JSON"),
        "unexpected error: {err}"
    );
}

#[test]
fn guards_cover_str_int_and_vec_params() {
    let e = quiet_engine();
    let src = "@js f(s: str, n: int, xs: vec<int>) { return s; }@\n\
               return serialize(f(\"a\", 2, [1]));";
    let Value::Str(text) = e.run(src).unwrap() else {
        panic!("expected str");
    };
    assert!(text.contains("typeof s !== \"string\""), "{text}");
    assert!(text.contains("!Number.isInteger(n)"), "{text}");
    assert!(text.contains("!Array.isArray(xs)"), "{text}");
    assert!(text.contains("await f(\"a\", 2, [1]);"), "{text}");
}

#[test]
fn int_argument_coerces_to_float_param() {
    let e = quiet_engine();
    let src = "@js f(x: float) { return x; }@\nreturn serialize(f(2));";
    let Value::Str(text) = e.run(src).unwrap() else {
        panic!("expected str");
    };
    assert!(text.contains("await f(2.0);"), "{text}");
}

#[test]
fn js_body_is_raw_text() {
    // Backticks, ${} and quotes inside the body are untouched:
    // no interpolation, no tokenizing.
    let e = quiet_engine();
    let src = "@js f() {\nconst t = `hi ${name} } not-a-terminator`;\nreturn t;\n}@\n\
               return serialize(f());";
    let Value::Str(text) = e.run(src).unwrap() else {
        panic!("expected str");
    };
    assert!(text.contains("`hi ${name} } not-a-terminator`"), "{text}");
}

#[test]
fn nested_js_declaration_is_an_error() {
    let e = quiet_engine();
    let err = e.compile("fn f() { @js g() { return 1; }@ }").unwrap_err();
    assert!(
        err.to_string().contains("only allowed at the top level"),
        "unexpected error: {err}"
    );
}

#[test]
fn unterminated_js_block_is_a_lex_error() {
    let e = quiet_engine();
    let err = e.compile("@js f() { never closed").unwrap_err();
    assert!(
        err.to_string().contains("unterminated `@js` block"),
        "unexpected error: {err}"
    );
}

#[test]
fn default_parameters_are_rejected() {
    let e = quiet_engine();
    let err = e.compile("@js f(x: int = 1) { return x; }@").unwrap_err();
    assert!(
        err.to_string().contains("cannot have defaults"),
        "unexpected error: {err}"
    );
}

#[test]
fn signature_error_spans_point_into_the_main_source() {
    let e = quiet_engine();
    let err = e.compile("@js f(x: nope) { return x; }@").unwrap_err();
    let span = err.span.expect("error has a span");
    // `@js f(x: nope`: `nope` starts at byte 9, column 10.
    assert_eq!(span.start, 9);
    assert_eq!(span.col, 10);
    assert_eq!(span.line, 1);
}
