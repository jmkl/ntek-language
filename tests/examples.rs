mod common;

use common::lines;

#[test]
fn the_payload_example_runs() {
    let out = lines(include_str!("../examples/payload.ntek"));
    assert_eq!(out.len(), 3);
    assert_eq!(out[0], "Ann lives in Paris");
    assert_eq!(
        out[1],
        r#"{"adult":true,"greeting":"Hello Ann","tags":["a",1,null]}"#
    );
    assert_eq!(
        out[2],
        "{\n  \"adult\": true,\n  \"greeting\": \"Hello Ann\",\n  \"tags\": [\n    \"a\",\n    1,\n    null\n  ]\n}"
    );
}

#[test]
fn the_module_example_runs() {
    use std::cell::RefCell;
    use std::path::Path;
    use std::rc::Rc;

    let out = Rc::new(RefCell::new(Vec::<String>::new()));
    let sink = Rc::clone(&out);
    let mut engine = ntek::Engine::new();
    engine.on_print(move |line| sink.borrow_mut().push(line.to_string()));
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/modules/pan.ntek");
    engine.run_file(&path).unwrap();
    assert_eq!(*out.borrow(), ["hello Ann", "42"]);
}
