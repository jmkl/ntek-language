use ntek::ast::*;
use ntek::lexer::Lexer;
use ntek::parser::Parser;
use ntek::{ErrorKind, Result};

fn program(src: &str) -> Result<Program> {
    let tokens = Lexer::new(src).tokenize()?;
    Parser::new(tokens).parse_program()
}

fn ok(src: &str) -> Program {
    program(src).unwrap_or_else(|e| panic!("parse failed for {src:?}: {e}"))
}

fn expr(src: &str) -> Expr {
    let tokens = Lexer::new(src).tokenize().unwrap();
    Parser::new(tokens).parse_expr().unwrap()
}

fn err_message(src: &str) -> String {
    let e = program(src).expect_err("expected a parse error");
    assert_eq!(e.kind, ErrorKind::Parse, "input: {src}");
    e.message
}

#[test]
fn spec_canonical_example_parses() {
    let p = ok(include_str!("../examples/spec_example.ntek"));
    // const, 2 top-level lets, 2 json decls, enum, 13 fns, the trailing
    // `main();`, and the closing closures/`?` demo section (10 items).
    assert_eq!(p.items.len(), 29);
}

#[test]
fn var_decls() {
    let p = ok("let a: int = 1; const B: vec<str> = [];");
    match &p.items[0].kind {
        StmtKind::Var(v) => assert!(v.mutable && v.names()[0].name == "a"),
        other => panic!("{other:?}"),
    }
    match &p.items[1].kind {
        StmtKind::Var(v) => assert!(!v.mutable),
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_type_annotation_is_optional() {
    let p = ok("let a = 1; const B: str = \"x\"; let c: vec<int> = [];");
    let annotated: Vec<bool> = p
        .items
        .iter()
        .map(|s| match &s.kind {
            StmtKind::Var(v) => v.ty.is_some(),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(annotated, [false, true, true]);
    // an initializer is still required
    assert!(err_message("let a;").contains("expected `=`"));
    assert!(err_message("let a: int;").contains("expected `=`"));
}

#[test]
fn missing_semicolon_is_an_error() {
    assert!(err_message("let a: int = 1").contains("expected `;`"));
}

#[test]
fn object_declaration() {
    let p = ok("json Person = { name: str, age: int, };");
    match &p.items[0].kind {
        StmtKind::Object(o) => {
            assert_eq!(o.name.name, "Person");
            assert_eq!(o.fields.len(), 2);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn json_as_a_type_is_not_a_declaration() {
    let p = ok("let d: json = { a: 1 };");
    assert!(matches!(p.items[0].kind, StmtKind::Var(_)));
}

#[test]
fn function_with_defaults_and_return_type() {
    let p = ok("fn greet(name: str, prefix: str = \"Hello\"): str { return prefix + name; }");
    match &p.items[0].kind {
        StmtKind::Fn(f) => {
            assert_eq!(f.params.len(), 2);
            assert!(f.params[0].default.is_none());
            assert!(f.params[1].default.is_some());
            assert!(f.ret.is_some());
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn void_function_has_no_return_type() {
    let p = ok("fn f() { }");
    match &p.items[0].kind {
        StmtKind::Fn(f) => assert!(f.ret.is_none()),
        other => panic!("{other:?}"),
    }
}

#[test]
fn required_param_after_default_is_rejected() {
    assert!(err_message("fn f(a: int = 1, b: int) { }").contains("no default"));
}

#[test]
fn precedence_mul_binds_tighter_than_add() {
    match expr("1 + 2 * 3").kind {
        ExprKind::Binary {
            op: BinaryOp::Add,
            rhs,
            ..
        } => {
            assert!(matches!(
                rhs.kind,
                ExprKind::Binary {
                    op: BinaryOp::Mul,
                    ..
                }
            ));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn binary_ops_are_left_associative() {
    // (10 - 3) - 2
    match expr("10 - 3 - 2").kind {
        ExprKind::Binary {
            op: BinaryOp::Sub,
            lhs,
            ..
        } => {
            assert!(matches!(
                lhs.kind,
                ExprKind::Binary {
                    op: BinaryOp::Sub,
                    ..
                }
            ));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn logical_precedence_and_over_or() {
    // a || (b && c)
    match expr("a || b && c").kind {
        ExprKind::Binary {
            op: BinaryOp::Or,
            rhs,
            ..
        } => {
            assert!(matches!(
                rhs.kind,
                ExprKind::Binary {
                    op: BinaryOp::And,
                    ..
                }
            ));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn unary_binds_tighter_than_multiplication() {
    match expr("-a * b").kind {
        ExprKind::Binary {
            op: BinaryOp::Mul,
            lhs,
            ..
        } => {
            assert!(matches!(
                lhs.kind,
                ExprKind::Unary {
                    op: UnaryOp::Neg,
                    ..
                }
            ));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn assignment_is_right_associative() {
    match expr("a = b = 1").kind {
        ExprKind::Assign {
            op: AssignOp::Assign,
            value,
            ..
        } => {
            assert!(matches!(value.kind, ExprKind::Assign { .. }));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn compound_assignment_and_targets() {
    assert!(matches!(
        expr("x += 5").kind,
        ExprKind::Assign {
            op: AssignOp::Add,
            ..
        }
    ));
    assert!(matches!(expr("v[1] = 2").kind, ExprKind::Assign { .. }));
    assert!(matches!(expr("p.age = 26").kind, ExprKind::Assign { .. }));
}

#[test]
fn invalid_assignment_target() {
    assert!(err_message("a + b = 1;").contains("assignment target"));
    assert!(err_message("f() = 1;").contains("assignment target"));
}

#[test]
fn ternary_is_right_associative() {
    match expr("a ? 1 : b ? 2 : 3").kind {
        ExprKind::Ternary { otherwise, .. } => {
            assert!(matches!(otherwise.kind, ExprKind::Ternary { .. }));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn method_call_is_call_of_field() {
    match expr("numbers.push(40)").kind {
        ExprKind::Call { callee, args } => {
            assert_eq!(args.len(), 1);
            assert!(matches!(callee.kind, ExprKind::Field { .. }));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn postfix_chain() {
    assert!(matches!(expr("a.b[0].c").kind, ExprKind::Field { .. }));
}

#[test]
fn typeof_parses_as_a_call() {
    match expr("typeof(age) == int").kind {
        ExprKind::Binary {
            op: BinaryOp::Eq,
            lhs,
            rhs,
        } => {
            assert!(matches!(lhs.kind, ExprKind::Call { .. }));
            assert!(matches!(rhs.kind, ExprKind::Ident(_)));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn literals() {
    assert!(matches!(expr("[1, 2, 3]").kind, ExprKind::Array(v) if v.len() == 3));
    assert!(matches!(expr("[]").kind, ExprKind::Array(v) if v.is_empty()));
    assert!(matches!(expr("{ a: 1, b: \"x\", }").kind, ExprKind::Object(f) if f.len() == 2));
    assert!(matches!(expr("{}").kind, ExprKind::Object(f) if f.is_empty()));
    assert!(matches!(expr("true").kind, ExprKind::Bool(true)));
    assert!(matches!(
        expr("(1 + 2) * 3").kind,
        ExprKind::Binary {
            op: BinaryOp::Mul,
            ..
        }
    ));
}

#[test]
fn if_else_if_else_chain() {
    let p = ok("if a { } else if b { } else { }");
    match &p.items[0].kind {
        StmtKind::If(i) => match i.else_branch.as_deref() {
            Some(ElseBranch::If(inner)) => {
                assert!(matches!(
                    inner.else_branch.as_deref(),
                    Some(ElseBranch::Block(_))
                ));
            }
            other => panic!("{other:?}"),
        },
        other => panic!("{other:?}"),
    }
}

#[test]
fn if_let_patterns() {
    let cases = [
        ("if let some(n) = x { }", "some"),
        ("if let ok(v) = f() { } else { }", "ok"),
        ("if let err(e) = f() { }", "err"),
        ("if let none = x { }", "none"),
        ("if let y = x { }", "binding"),
        ("if let (some(a), ok((q, r))) = x { }", "tuple"),
    ];
    for (src, which) in cases {
        let p = ok(src);
        let StmtKind::If(i) = &p.items[0].kind else {
            panic!("not an if: {src}")
        };
        let IfCond::Let { pattern, .. } = &i.cond else {
            panic!("not if-let: {src}")
        };
        let got = match &pattern.kind {
            PatKind::Some(_) => "some",
            PatKind::Ok(_) => "ok",
            PatKind::Err(_) => "err",
            PatKind::None => "none",
            PatKind::Ident(_) => "binding",
            PatKind::Tuple(_) => "tuple",
            other => panic!("unexpected pattern {other:?}"),
        };
        assert_eq!(got, which, "input: {src}");
    }
}

#[test]
fn for_ranges() {
    for (src, inclusive) in [("for i in 0..10 { }", false), ("for i in 0..=n { }", true)] {
        let p = ok(src);
        match &p.items[0].kind {
            StmtKind::For { range, var, .. } => {
                assert_eq!(range.inclusive, inclusive);
                assert_eq!(var.name, "i");
            }
            other => panic!("{other:?}"),
        }
    }
    // no range operator: a for-each over any expression
    let p = ok("for x in items { }");
    assert!(matches!(&p.items[0].kind, StmtKind::ForEach { vars, .. } if vars.len() == 1));
    let p = ok("for i, x in items { }");
    assert!(matches!(&p.items[0].kind, StmtKind::ForEach { vars, .. } if vars.len() == 2));
    assert!(err_message("for a, b in 0..3 { }").contains("single loop variable"));
}

#[test]
fn decode_and_deserialize_take_a_type_argument() {
    match expr("decode<vec<Person>>(d)").kind {
        ExprKind::Decode { from_text, ty, .. } => {
            assert!(!from_text);
            assert!(matches!(ty.kind, TypeExprKind::Vec(_)));
        }
        other => panic!("{other:?}"),
    }
    assert!(matches!(
        expr("deserialize<Person>(text)").kind,
        ExprKind::Decode {
            from_text: true,
            ..
        }
    ));
    // without `<` they are ordinary identifiers
    assert!(matches!(expr("decode").kind, ExprKind::Ident(_)));
}

#[test]
fn while_return_and_nested_block() {
    let p = ok("while n < 10 { n += 1; { return; } }");
    assert!(matches!(p.items[0].kind, StmtKind::While { .. }));
}

#[test]
fn nested_functions_are_allowed_in_blocks() {
    let p = ok("fn outer() { fn inner() { } inner(); }");
    assert!(matches!(p.items[0].kind, StmtKind::Fn(_)));
}

#[test]
fn unclosed_block_is_an_error_not_a_hang() {
    assert!(err_message("fn f() { let a: int = 1;").contains("`}`"));
}

#[test]
fn stray_tokens_are_errors() {
    assert!(err_message(")").contains("expected expression"));
    assert!(err_message("json x;").contains("expected expression"));
}

#[test]
fn statement_spans_cover_the_whole_statement() {
    let p = ok("let a: int = 1;\nlet b: int = 2;");
    assert_eq!(p.items[1].span.line, 2);
    assert!(p.items[0].span.end >= 14);
}

#[test]
fn print_and_format_literals_become_one_template() {
    // print("a {x} {}", y)  ==>  print(<template>)
    let p = ok(r#"print("a {x} {}", y);"#);
    match &p.items[0].kind {
        StmtKind::Expr(e) => match &e.kind {
            ExprKind::Call { args, .. } => {
                assert_eq!(args.len(), 1);
                match &args[0].kind {
                    ExprKind::Template(pieces) => {
                        assert_eq!(pieces.len(), 4);
                        assert!(matches!(&pieces[0], TemplatePiece::Text(t) if t == "a "));
                        assert!(matches!(&pieces[1], TemplatePiece::Expr(_, _)));
                        assert!(matches!(&pieces[2], TemplatePiece::Text(t) if t == " "));
                        assert!(matches!(&pieces[3], TemplatePiece::Expr(_, _)));
                    }
                    other => panic!("{other:?}"),
                }
            }
            other => panic!("{other:?}"),
        },
        other => panic!("{other:?}"),
    }
    // format(..) is just the template
    assert!(matches!(
        expr("format(\"hi {x}\")").kind,
        ExprKind::Template(_)
    ));
    // escaped braces stay text
    match expr("format(\"{{x}}\")").kind {
        ExprKind::Template(pieces) => {
            assert_eq!(pieces.len(), 1);
            assert!(matches!(&pieces[0], TemplatePiece::Text(t) if t == "{x}"));
        }
        other => panic!("{other:?}"),
    }
    // a plain value is not a format string
    assert!(matches!(expr("print(x)").kind, ExprKind::Call { .. }));
}

#[test]
fn bad_format_strings_are_parse_errors() {
    for (src, needle) in [
        (r#"print("{} {}", 1);"#, "more `{}` placeholders"),
        (r#"print("x", 1);"#, "never used"),
        (r#"print("{", 1);"#, "unclosed"),
        (r#"print("}");"#, "unmatched"),
        (r#"print("{1 + 2}");"#, "unsupported placeholder"),
        (r#"print("{0}", 1);"#, "unsupported placeholder"),
        (r#"print("{a.}");"#, "unsupported placeholder"),
        (r#"print(1, 2);"#, "takes one value"),
        (r#"format(x);"#, "needs a string literal"),
    ] {
        assert!(err_message(src).contains(needle), "{src}");
    }
}

#[test]
fn enum_declarations() {
    let p = ok("enum Color { Red, Green, Blue, }");
    match &p.items[0].kind {
        StmtKind::Enum(e) => {
            assert_eq!(e.name.name, "Color");
            let names: Vec<&str> = e.variants.iter().map(|v| v.name.name.as_str()).collect();
            assert_eq!(names, ["Red", "Green", "Blue"]);
        }
        other => panic!("{other:?}"),
    }
    assert!(err_message("enum E { }").contains("at least one variant"));
    assert!(err_message("enum E { A, A }").contains("duplicate variant"));
}

#[test]
fn match_statements_and_expressions() {
    let p = ok("match x { A => { }, B => print(\"b\"), _ => {} }");
    match &p.items[0].kind {
        StmtKind::Match { arms, .. } => {
            assert_eq!(arms.len(), 3);
            assert!(matches!(arms[0].body, ArmBody::Block(_)));
            assert!(matches!(arms[1].body, ArmBody::Expr(_)));
        }
        other => panic!("{other:?}"),
    }
    // `{` after `=>` is a block, in expression matches too; an object arm
    // needs parentheses.
    match expr("match x { 1 => { a(); 1 }, _ => { 2 } }").kind {
        ExprKind::Match { arms, .. } => {
            assert!(matches!(&arms[0].body, ArmBody::Block(_)));
        }
        other => panic!("{other:?}"),
    }
    match expr("match x { 1 => ({ a: 1 }), _ => ({ a: 2 }) }").kind {
        ExprKind::Match { arms, .. } => {
            assert!(
                matches!(&arms[0].body, ArmBody::Expr(e) if matches!(e.kind, ExprKind::Object(_)))
            );
        }
        other => panic!("{other:?}"),
    }
    assert!(err_message("match x { }").contains("at least one arm"));
    assert!(err_message("match x { A => 1 B => 2 }").contains("expected `,`"));
}

#[test]
fn patterns() {
    let kinds = |src: &str| -> Vec<PatKind> {
        match expr(src).kind {
            ExprKind::Match { arms, .. } => arms.into_iter().map(|a| a.pattern.kind).collect(),
            other => panic!("{other:?}"),
        }
    };
    let k = kinds(
        "match v { _ => 0, none => 0, some(n) => 0, ok(Color::Red) => 0, err(_) => 0, 7 => 0, -3 => 0, \"s\" => 0, true => 0, A | B => 0, name => 0, Color::Blue => 0 }",
    );
    assert!(matches!(k[0], PatKind::Wildcard));
    assert!(matches!(k[1], PatKind::None));
    assert!(matches!(k[2], PatKind::Some(_)));
    assert!(matches!(&k[3], PatKind::Ok(inner) if matches!(inner.kind, PatKind::Variant { .. })));
    assert!(matches!(k[4], PatKind::Err(_)));
    assert!(matches!(k[5], PatKind::Int(7)));
    assert!(matches!(k[6], PatKind::Int(-3)));
    assert!(matches!(&k[7], PatKind::Str(s) if s == "s"));
    assert!(matches!(k[8], PatKind::Bool(true)));
    assert!(matches!(&k[9], PatKind::Or(alts) if alts.len() == 2));
    assert!(matches!(&k[10], PatKind::Ident(n) if n == "name"));
    assert!(
        matches!(&k[11], PatKind::Variant { segments, .. } if segments == &["Color".to_string(), "Blue".to_string()])
    );
}

#[test]
fn enum_paths_and_imports() {
    assert!(matches!(expr("Color::Red").kind, ExprKind::Path { .. }));
    let p = ok("import a; import b::c::d;");
    match (&p.items[0].kind, &p.items[1].kind) {
        (StmtKind::Import(a), StmtKind::Import(b)) => {
            assert_eq!(a.len(), 1);
            let names: Vec<&str> = b.iter().map(|i| i.name.as_str()).collect();
            assert_eq!(names, ["b", "c", "d"]);
        }
        other => panic!("{other:?}"),
    }
    assert!(err_message("import ;").contains("expected identifier"));
    assert!(err_message("import a").contains("expected `;`"));
}
