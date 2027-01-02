# Enums

An enum is a type that can be one of a few named values — like a
traffic light that is red, green, or blue, never purple.

```ntek
enum Color { Red, Green, Blue }

let c: Color = Color::Green;

let name: str = match c {
    Color::Red => "red",
    Color::Green => "green",
    Color::Blue => "blue",
};

print(name);
```

Prints `green`.

Because `match` on an enum must be exhaustive, the checker reminds
you when a new variant is added and not yet handled (see Match and
patterns for the full pattern language).

Other things enums do:

- Compare with `==`: `Color::Red == Color::Red`.
- Print as the variant name: `print(c)` shows `Green`.
- Serialize as JSON strings: `serialize(Color::Red)` is `"Red"`,
  and `deserialize<Color>("\"Red\"")` / `decode<Color>(json)` read
  them back.
- Be declared only at the top level of a file (like schemas and
  functions).

In an imported module they are reached through the module name:
`mod::Color::Green` (see Modules).

## Variants with data

Variants can carry values, either tuple-style or with named fields:

```ntek
enum Value {
    Int(int),
    Pair(int, str),
    Named { key: str, value: Value },
    Unit,
}
```

Construct them like Rust: tuple-style with a call, named-style with
braces. `match` patterns take the data apart and bind the pieces:

```ntek
let v: Value = Value::Int(42);

let label: str = match v {
    Value::Int(n) => format("int {n}"),
    Value::Pair(a, b) => format("{a} and {b}"),
    Value::Named { key, .. } => format("named {key}"),
    Value::Unit => "unit",
};

print(label);    // int 42
```

A named pattern binds every field (`Rect { w, h }`), renames
(`Rect { w: width }`), or ignores the rest (`Rect { .. }`). Matching
a data variant by its bare name (`Value::Int => ...`) is allowed and
ignores the payload.

Variants may reference their own enum, so values nest to any depth —
a tree, a JSON-value enum, a lexer's token stream:

```ntek
enum Tree { Leaf, Node { left: Tree, right: Tree } }

fn size(t: Tree): int {
    return match t {
        Tree::Leaf => 1,
        Tree::Node { left, right } => 1 + size(left) + size(right),
    };
}

let t: Tree = Tree::Node { left: Tree::Leaf, right: Tree::Leaf };
print("{}", size(t));    // 3
```

## Data variants in JSON

A unit variant is still the bare variant name. A data variant is a
tagged object — one tuple field is the value itself, several are an
array, named fields are an object:

```ntek
print(serialize(Value::Int(42)));
// {"Int":42}
print(serialize(Value::Pair(1, "x")));
// {"Pair":[1,"x"]}
print(serialize(Value::Named { key: "k", value: Value::Int(1) }));
// {"Named":{"key":"k","value":{"Int":1}}}
```

`deserialize`/`decode` read all of these back (a one-field tuple also
accepts the `[value]` array form), and reject a bare name for a
variant that carries data:

```ntek
if let ok(v) = deserialize<Value>(`{"Int":7}`) {
    print(v == Value::Int(7));    // true
}
```
