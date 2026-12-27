mod common;

use common::{lines, run};

fn err_of(src: &str) -> String {
    match run(src) {
        Ok(_) => panic!("script should have failed:\n{src}"),
        Err(e) => e.to_string(),
    }
}

#[test]
fn tuple_literals_and_access() {
    let out = lines(
        r#"
        let t = (1, "hello", 20.5, [1, 2]);
        print("{}", t.0);
        print("{}", t.1);
        print("{}", t.2);
        print("{}", t[3]);
        print("{}", t);
        "#,
    );
    assert_eq!(
        out,
        ["1", "hello", "20.5", "[1, 2]", "(1, hello, 20.5, [1, 2])"]
    );
}

#[test]
fn typed_tuples_and_functions() {
    let out = lines(
        r#"
        fn divmod(a: int, b: int): tuple<int, int> {
            return (a / b, a % b);
        }
        let (q, r) = divmod(17, 5);
        print("{} {}", q, r);
        let p: tuple<int, str> = (7, "seven");
        print("{} {}", p.0, p.1);
        "#,
    );
    assert_eq!(out, ["3 2", "7 seven"]);
}

#[test]
fn destructuring_forms() {
    let out = lines(
        r#"
        let (a, b) = (1, "x");
        print("{} {}", a, b);
        let (c, (d, e)) = (1, (2, 3));
        print("{} {} {}", c, d, e);
        let (_, skipped) = (1, 2);
        print("{}", skipped);
        const (f, g): tuple<int, int> = (4, 5);
        print("{} {}", f, g);
        "#,
    );
    assert_eq!(out, ["1 x", "1 2 3", "2", "4 5"]);
}

#[test]
fn match_arms_unify_elementwise() {
    // The user's shape: every arm is a tuple literal; the element types
    // must agree across arms.
    let out = lines(
        r#"
        enum Adj { Curve, ColorBalance, HueSat }
        let adj = Adj::Curve;
        let (which, witch) = match adj {
            Adj::Curve => ("curve", 1),
            Adj::ColorBalance => ("color balance", 2),
            Adj::HueSat => ("hue saturate", 3),
        };
        print("{}", which);
        print("{}", witch);
        "#,
    );
    assert_eq!(out, ["curve", "1"]);
}

#[test]
fn tuple_elements_are_mutable_and_nested() {
    let out = lines(
        r#"
        let t = (1, 2);
        t.0 = 10;
        t[1] = 20;
        print("{} {}", t.0, t.1);
        let nested = ((1, 2), (3, 4));
        print("{}", nested.0.1);
        print("{}", nested.1.0);
        "#,
    );
    assert_eq!(out, ["10 20", "2", "3"]);
}

#[test]
fn tuples_serialize_as_json_arrays_and_decode_back() {
    let out = lines(
        r#"
        let t = (1, "a", true);
        let text = serialize(t);
        print("{}", text);
        let back = decode<tuple<int, str, bool>>(t);
        if let ok(v) = back {
            print("{} {} {}", v.0, v.1, v.2);
        }
        "#,
    );
    assert_eq!(out, ["[1,\"a\",true]", "1 a true"]);
}

#[test]
fn typeof_reports_tuple_element_types() {
    let out = lines(
        r#"
        let t = (1, "a");
        print("{}", typeof(t));
        "#,
    );
    assert_eq!(out, ["tuple<int, str>"]);
}

#[test]
fn type_errors_are_caught() {
    // element type mismatch inside a literal
    let e = err_of(r#"let t: tuple<int, str> = (1, 2);"#);
    assert!(e.contains("expected `str`, found `int`"), "{e}");

    // arity mismatch on annotation
    let e = err_of(r#"let t: tuple<int, str> = (1,);"#);
    assert!(e.contains("expected `tuple<int, str>`"), "{e}");

    // destructuring a non-tuple
    let e = err_of(r#"let x = 5; let (a, b) = x;"#);
    assert!(e.contains("cannot destructure `int`"), "{e}");

    // destructuring arity mismatch
    let e = err_of(r#"let (a, b, c) = (1, 2);"#);
    assert!(
        e.contains("tuple has 2 element(s), but the pattern binds 3"),
        "{e}"
    );

    // out-of-range positional access
    let e = err_of(r#"let t = (1, 2); print("{}", t.5);"#);
    assert!(e.contains("tuple has 2 element(s)"), "{e}");

    // out-of-range index access
    let e = err_of(r#"let t = (1, 2); print("{}", t[2]);"#);
    assert!(e.contains("out of range"), "{e}");

    // non-numeric field on a tuple
    let e = err_of(r#"let t = (1, 2); print("{}", t.name);"#);
    assert!(e.contains("has no field `name`"), "{e}");

    // match arms with disagreeing element types
    let e = err_of(
        r#"
        enum A { X, Y }
        let a = A::X;
        let (p, q) = match a {
            A::X => (1, "s"),
            A::Y => (2, 3),
        };
        "#,
    );
    assert!(e.contains("incompatible types"), "{e}");

    // empty tuple type is a parse error
    let e = err_of(r#"let t: tuple<> = (1);"#);
    assert!(e.contains("at least one type"), "{e}");
}

#[test]
fn parenthesized_single_expression_is_not_a_tuple() {
    let out = lines(
        r#"
        let x = (1 + 2) * 3;
        print("{}", x);
        let y = (5);
        print("{}", y);
        "#,
    );
    assert_eq!(out, ["9", "5"]);
}

#[test]
fn tuples_work_inside_structures() {
    let out = lines(
        r#"
        let rows: vec<tuple<int, str>> = [(1, "a"), (2, "b")];
        for r in rows {
            print("{} {}", r.0, r.1);
        }
        json Holder = { pair: json };
        let h: Holder = { pair: (1, 2) };
        print("{}", h.pair);
        "#,
    );
    // A tuple in a json slot prints in tuple form, not array form.
    assert_eq!(out, ["1 a", "2 b", "(1, 2)"]);
}

#[test]
fn tuple_patterns_in_match_and_if_let() {
    let out = lines(
        r#"
        let pair: tuple<option<int>, option<int>> = (some(1), some(2));
        match pair {
            (some(a), some(b)) => print("{} {}", a, b),
            (some(a), _) => print("only a={}", a),
            (_, some(b)) => print("only b={}", b),
            _ => print("none"),
        }
        if let (some(a), some(b)) = pair {
            print("both {} {}", a, b);
        } else {
            print("missing");
        }
        let half: tuple<option<int>, option<int>> = (some(9), some(8));
        match half {
            (some(a), some(_)) => print("a={}", a),
            _ => print("other"),
        }
        "#,
    );
    assert_eq!(out, ["1 2", "both 1 2", "a=9"]);
}

#[test]
fn tuple_patterns_nested_literals_and_inside_variants() {
    let out = lines(
        r#"
        let v: result<tuple<int, int>, str> = ok((3, 4));
        match v {
            ok((q, r)) => print("{} {}", q, r),
            _ => print("err"),
        }
        match (1, (2, 3)) {
            (1, (x, y)) => print("{} {}", x, y),
            _ => print("no"),
        }
        match (5,) {
            (only,) => print("{}", only),
            _ => print("no"),
        }
        "#,
    );
    assert_eq!(out, ["3 4", "2 3", "5"]);
}

#[test]
fn tuple_pattern_against_dynamic_json() {
    let out = lines(
        r#"
        let j: json = [10, 20];
        match j {
            (a, b) => print("{} {}", a, b),
        }
        "#,
    );
    assert_eq!(out, ["10 20"]);
}

#[test]
fn tuple_pattern_errors() {
    // arity mismatch (same wording as let destructuring)
    let e = err_of(
        r#"
        let t = (1, 2);
        match t {
            (a, b, c) => print("{}", a),
            _ => print("x"),
        }
        "#,
    );
    assert!(
        e.contains("tuple has 2 element(s), but the pattern binds 3"),
        "{e}"
    );

    // tuple pattern against a non-tuple
    let e = err_of(
        r#"
        let x = 5;
        match x {
            (a, b) => print("{}", a),
            _ => print("x"),
        }
        "#,
    );
    assert!(e.contains("cannot match a value of type `int`"), "{e}");

    // element type mismatch
    let e = err_of(
        r#"
        let t: tuple<int, str> = (1, "s");
        match t {
            ("lit", b) => print("{}", b),
            _ => print("x"),
        }
        "#,
    );
    assert!(e.contains("cannot match a value of type `int`"), "{e}");

    // grouping still groups: `(some(a))` binds like `some(a)`
    let out = lines(
        r#"
        let v = some(7);
        match v {
            (some(a)) => print("{}", a),
            _ => print("no"),
        }
        "#,
    );
    assert_eq!(out, ["7"]);
}
