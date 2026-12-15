use ntek::ErrorKind;
use ntek::lexer::Lexer;
use ntek::token::TokenKind;
use ntek::token::TokenKind::*;

fn kinds(src: &str) -> Vec<TokenKind> {
    Lexer::new(src)
        .tokenize()
        .expect("lex ok")
        .into_iter()
        .map(|t| t.kind)
        .collect()
}

#[test]
fn variable_declaration() {
    assert_eq!(
        kinds("let x: int = 1;"),
        vec![
            Let,
            Ident("x".into()),
            Colon,
            Ident("int".into()),
            Eq,
            Int(1),
            Semi,
            Eof
        ]
    );
}

#[test]
fn const_and_keywords() {
    assert_eq!(
        kinds("const fn return if else for in while json true false typeof"),
        vec![
            Const, Fn, Return, If, Else, For, In, While, Json, True, False, Typeof, Eof
        ]
    );
}

#[test]
fn ranges_do_not_swallow_integers() {
    assert_eq!(kinds("0..10"), vec![Int(0), DotDot, Int(10), Eof]);
    assert_eq!(kinds("0..=10"), vec![Int(0), DotDotEq, Int(10), Eof]);
}

#[test]
fn floats_and_underscores() {
    assert_eq!(kinds("2.5"), vec![Float(2.5), Eof]);
    assert_eq!(kinds("1_000"), vec![Int(1000), Eof]);
}

#[test]
fn operators() {
    assert_eq!(
        kinds("+= -= *= /= == != <= >= && || ? :"),
        vec![
            PlusEq, MinusEq, StarEq, SlashEq, EqEq, BangEq, LtEq, GtEq, AndAnd, OrOr, Question,
            Colon, Eof
        ]
    );
}

#[test]
fn nested_generics_use_separate_gt_tokens() {
    assert_eq!(
        kinds("vec<vec<int>>"),
        vec![
            Ident("vec".into()),
            Lt,
            Ident("vec".into()),
            Lt,
            Ident("int".into()),
            Gt,
            Gt,
            Eof
        ]
    );
}

#[test]
fn string_styles() {
    assert_eq!(kinds(r#""a\nb""#), vec![Str("a\nb".into()), Eof]);
    assert_eq!(kinds("'hi'"), vec![Str("hi".into()), Eof]);
    assert_eq!(kinds("`one\ntwo`"), vec![Template("one\ntwo".into()), Eof]);
}

#[test]
fn comments_are_skipped() {
    assert_eq!(
        kinds("1 // line\n/* block\nspanning */ 2"),
        vec![Int(1), Int(2), Eof]
    );
}

#[test]
fn spans_track_line_and_column() {
    let toks = Lexer::new("let x\n  y").tokenize().unwrap();
    let y = &toks[2];
    assert_eq!((y.span.line, y.span.col), (2, 3));
}

#[test]
fn lex_errors() {
    for bad in ["\"abc", "/* nope", "`abc", "@", "&", "99999999999999999999"] {
        let err = Lexer::new(bad).tokenize().unwrap_err();
        assert_eq!(err.kind, ErrorKind::Lex, "input: {bad}");
    }
}

#[test]
fn empty_strings_are_not_templates() {
    assert_eq!(kinds("\"\""), vec![Str(String::new()), Eof]);
    assert_eq!(
        kinds("\"\" \"\""),
        vec![Str(String::new()), Str(String::new()), Eof]
    );
}

#[test]
fn match_enum_import_are_keywords_and_the_new_symbols_lex() {
    assert_eq!(kinds("match enum import"), vec![Match, Enum, Import, Eof]);
    assert_eq!(
        kinds("Color::Red => 1 | 2"),
        vec![
            Ident("Color".into()),
            ColonColon,
            Ident("Red".into()),
            FatArrow,
            Int(1),
            Pipe,
            Int(2),
            Eof
        ]
    );
    // `:` and `||` still work next to the new tokens
    assert_eq!(
        kinds("a : b || c"),
        vec![
            Ident("a".into()),
            Colon,
            Ident("b".into()),
            OrOr,
            Ident("c".into()),
            Eof
        ]
    );
    assert_eq!(
        kinds("x == y"),
        vec![Ident("x".into()), EqEq, Ident("y".into()), Eof]
    );
}
