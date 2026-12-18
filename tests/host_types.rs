//! Host-defined opaque types: the host registers a type name, wraps
//! Rust values with `Value::host`, and implements the conversion
//! traits; scripts then use the type nominally in annotations.

use std::sync::{Arc, Mutex};

use ntek::{Engine, Error, ErrorKind, FromValue, IntoValue, Type, Typed, Value};

#[derive(Debug, Clone, PartialEq)]
struct Token(String);

impl Typed for Token {
    fn ntek_type() -> Type {
        Type::Host("Token".to_string())
    }
}

impl IntoValue for Token {
    fn into_value(self) -> Value {
        Value::host("Token", self)
    }
}

impl FromValue for Token {
    fn from_value(v: Value) -> ntek::Result<Self> {
        match v.downcast_host::<Token>() {
            Some(t) => Ok(t.clone()),
            None => Err(Error::host(format!(
                "expected Token, got {}",
                v.type_of()
            ))),
        }
    }
}

fn engine() -> Engine {
    let mut e = Engine::new();
    e.register_host_type("Token");
    e.register_fn("make_token", || -> Token { Token("abc".to_string()) });
    e.register_fn("token_text", |t: Token| -> String { t.0 });
    e.register_fn("maybe_token", |yes: bool| -> Option<Token> {
        if yes {
            Some(Token("abc".to_string()))
        } else {
            None
        }
    });
    e
}

#[test]
fn host_values_round_trip_through_annotations() {
    let v = engine()
        .run("let t: Token = make_token(); return token_text(t);")
        .unwrap();
    assert_eq!(v, Value::Str("abc".into()));
}

#[test]
fn host_type_mismatches_are_type_errors() {
    // Int where Token is expected.
    let e = engine().compile("let t: Token = 42;").unwrap_err();
    assert_eq!(e.kind, ErrorKind::Type);
    // Wrong argument type at a host function taking Token.
    let e = engine().compile("return token_text(42);").unwrap_err();
    assert_eq!(e.kind, ErrorKind::Type);
    // Unregistered type name.
    let e = engine().compile("let w: Window = make_token();").unwrap_err();
    assert!(e.message.contains("unknown type `Window`"), "{e}");
    // A Token is not an int either.
    let e = engine()
        .compile("fn f(n: int): int { return n; } return f(make_token());")
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::Type);
}

#[test]
fn host_values_compare_by_identity() {
    let v = engine()
        .run("let a: Token = make_token(); let b: Token = a; return a == b;")
        .unwrap();
    assert_eq!(v, Value::Bool(true));
    let v = engine().run("return make_token() == make_token();").unwrap();
    assert_eq!(v, Value::Bool(false));
}

#[test]
fn host_values_inside_option() {
    let v = engine()
        .run(
            "return match maybe_token(true) { some(t) => token_text(t), none => \"none\", };",
        )
        .unwrap();
    assert_eq!(v, Value::Str("abc".into()));
    let v = engine()
        .run(
            "return match maybe_token(false) { some(t) => token_text(t), none => \"none\", };",
        )
        .unwrap();
    assert_eq!(v, Value::Str("none".into()));
}

#[test]
fn host_values_print_by_type_name_and_refuse_json() {
    let lines = Arc::new(Mutex::new(Vec::new()));
    let mut e = engine();
    let sink = Arc::clone(&lines);
    e.on_print(move |line| sink.lock().unwrap().push(line.to_string()));
    e.run("print(make_token());").unwrap();
    assert_eq!(*lines.lock().unwrap(), ["<Token>"]);

    let err = engine()
        .run("return serialize(make_token());")
        .unwrap_err();
    assert!(
        err.message.contains("cannot be serialized"),
        "{err}"
    );
}

#[test]
fn host_function_docs_ride_along_signatures() {
    let mut e = Engine::new();
    e.register_fn("greet", |n: String| -> String { n });
    e.set_host_doc("greet", "Greets by name.");
    // Undocumented functions simply have no doc.
    e.register_fn("plain", || -> i64 { 1 });
    let sigs = e.host_signatures();
    let g = sigs.iter().find(|s| s.name == "greet").unwrap();
    assert_eq!(g.doc.as_deref(), Some("Greets by name."));
    let p = sigs.iter().find(|s| s.name == "plain").unwrap();
    assert_eq!(p.doc, None);
}

#[test]
#[should_panic(expected = "no host function")]
fn documenting_unknown_function_panics() {
    Engine::new().set_host_doc("nope", "x");
}

#[test]
#[should_panic(expected = "already registered")]
fn duplicate_host_type_registration_panics() {
    let mut e = Engine::new();
    e.register_host_type("Token");
    e.register_host_type("Token");
}

#[test]
#[should_panic(expected = "invalid host type name")]
fn invalid_host_type_names_panic() {
    Engine::new().register_host_type("123abc");
}

#[test]
#[should_panic(expected = "invalid host type name")]
fn reserved_host_type_names_panic() {
    Engine::new().register_host_type("int");
}
