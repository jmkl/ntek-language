use ntek::Type;
use ntek::ast::{TypeExpr, TypeExprKind};
use ntek::check::{TypeInfo, resolve_type};
use ntek::lexer::Lexer;
use ntek::parser::Parser;
use ntek::span::Span;

#[test]
fn only_int_to_float_is_implicit() {
    assert!(Type::Float.accepts(&Type::Int));
    assert!(!Type::Int.accepts(&Type::Float));
    // not applied inside generics
    let vf = Type::Vec(Box::new(Type::Float));
    let vi = Type::Vec(Box::new(Type::Int));
    assert!(!vf.accepts(&vi));
}

#[test]
fn display_matches_source_syntax() {
    let t = Type::Result(
        Box::new(Type::Vec(Box::new(Type::Int))),
        Box::new(Type::Str),
    );
    assert_eq!(t.to_string(), "result<vec<int>, str>");
}

#[test]
fn parse_and_resolve_nested_type() {
    let tokens = Lexer::new("vec<option<int>>").tokenize().unwrap();
    let te = Parser::new(tokens).parse_type().unwrap();
    let ty = resolve_type(&te, &TypeInfo::default()).unwrap();
    assert_eq!(ty, Type::Vec(Box::new(Type::Option(Box::new(Type::Int)))));
}

#[test]
fn unknown_type_is_a_type_error() {
    let te = TypeExpr {
        kind: TypeExprKind::Named("Nope".into()),
        span: Span::default(),
    };
    assert!(resolve_type(&te, &TypeInfo::default()).is_err());
}
