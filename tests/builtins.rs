use ntek::{EnumPayload, Value};

#[test]
fn value_display() {
    assert_eq!(Value::Float(3.0).to_string(), "3.0");
    assert_eq!(
        Value::Vec(vec![Value::Int(1), Value::Int(2)]).to_string(),
        "[1, 2]"
    );
    assert_eq!(Value::Option(None).to_string(), "none");
    assert_eq!(
        Value::Enum(
            "Color".into(),
            "Red".into(),
            Box::new(EnumPayload::Tuple(Vec::new())),
        )
        .to_string(),
        "Red"
    );
}
