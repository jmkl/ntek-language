# Match and patterns

`match` picks the first arm whose pattern fits a value. As a
statement the arm bodies may be blocks; as an expression every arm is
a value and the whole thing has the arms' common type:

```ntek
enum Color { Red, Green, Blue }

fn name(c: Color): str {
    return match c {
        Color::Red => "r",
        Color::Green | Color::Blue => "gb",
    };
}
```

A `match` must be exhaustive: cover every variant, or add `_` (or a
name) as the last arm. Matching a dynamic `json` value always needs a
catch-all arm. The arm body runs in its own scope with the pattern's
bindings.

An arm body is either an expression (`a => 1`) or a block
(`a => { do_a(); 1 }`) — `{` right after `=>` always means a block, so
an arm returning an object literal needs parentheses:
`a => ({ key: 1 })`. When the `match` itself is used as a value, a
block arm's last expression is its value:

```ntek
fn run_label(label: str): bool {
    return match label {
        "print" => { print("action: print"); true }
        "skip" => { print("action: skip"); false }
        _ => false,
    };
}

print(run_label("print"));
print(run_label("nope"));
```

Prints `action: print`, `true`, `false`.

## The patterns

| Pattern | Matches |
| --- | --- |
| `_` | anything, binds nothing |
| `name` | anything, binds it (a bare enum variant instead when the value's type has that variant) |
| `Color::Red` | one enum variant (also `mod::Color::Red`) |
| `Circle(p)` / `Circle(p, q)` | a data variant, payload matched against the patterns (also `Shape::Circle(p)`) |
| `Rect { w }` / `Rect { w: x }` / `Rect { .. }` | a named-style data variant: bind, rename, or ignore the rest |
| `1`, `"text"`, `true` | that exact int, string or bool |
| `none` | the missing option |
| `some(p)` | a present option, inner value matched against `p` |
| `ok(p)` / `err(p)` | the success / error half of a result |
| `A \| B` | either alternative (alternatives cannot bind variables) |
| `(p)` | grouping |
| `(p, q)` | a tuple, element-wise (also `(p,)` for a 1-tuple; against dynamic `json`, an array) |

Matching a data variant by its bare name (`Value::Int => ...`, with
or without qualification) is allowed and ignores the payload; see
Enums for the full data-variant story.

```ntek
fn describe(v: option<int>): str {
    return match v {
        some(0) => "zero",
        some(n) => format("some {}", n),
        none => "nothing",
    };
}

fn explain(r: result<int, str>): str {
    return match r {
        ok(v) => format("got {v}"),
        err(e) => format("failed: {e}"),
    };
}
```

## if let

`if let` takes the same patterns for a single case, with an optional
`else`:

```ntek
if let some(v) = maybe_value {
    print("got {}", v);
} else {
    print("nothing");
}

if let ok(text) = read_file("notes.txt") {
    print(text);
}

if let err(e) = risky() {
    print("failed: {e}");
}
```

## As a value

`match` used where a value is expected returns the chosen arm's
value, and each arm must produce the same type:

```ntek
let n: int = 2;
let word: str = match n {
    1 => "one",
    2 => "two",
    _ => "many",
};
```

Prints `two`.

Tuple patterns nest inside the other pattern forms — `ok((q, r))`
destructures the success value of a result directly. The same
patterns work in `if let`, and `else if let` chains work too:
