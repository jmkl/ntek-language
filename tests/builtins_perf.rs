//! Behaviour that the loop and builtin optimisations must keep.

mod common;

use common::lines;

#[test]
fn loop_variables_are_fresh_on_every_pass() {
    let src = r#"
        let seen = "";
        for i in 0..3 {
            let twice = i * 2;
            let f = || i + twice;
            seen += str(f()) + ";";
        }
        for i, x in [10, 20] { seen += str(i + x) + ";"; }
        print("{}", seen);
    "#;
    assert_eq!(lines(src), ["0;3;6;10;21;"]);
}

#[test]
fn higher_order_methods_leave_the_input_alone() {
    let src = r#"
        let v = [3, 1, 2];
        let sorted = v.sort_by(|x| x);
        let big = v.filter(|x| x > 1);
        let sum = v.fold(0, |acc, x| acc + x);
        print("{} {} {} {}", v.join(","), sorted.join(","), big.join(","), sum);
    "#;
    assert_eq!(lines(src), ["3,1,2 1,2,3 3,2 6"]);
}

#[test]
fn slice_counts_characters_not_bytes() {
    let src = r#"print("{} {}", "hello".slice(1, 3), "héllo".slice(1, 3));"#;
    assert_eq!(lines(src), ["el él"]);
}
