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

## The patterns

| Pattern | Matches |
| --- | --- |
| `_` | anything, binds nothing |
| `name` | anything, binds it (a bare enum variant instead when the value's type has that variant) |
| `Color::Red` | one enum variant (also `mod::Color::Red`) |
| `1`, `"text"`, `true` | that exact int, string or bool |
| `none` | the missing option |
| `some(p)` | a present option, inner value matched against `p` |
| `ok(p)` / `err(p)` | the success / error half of a result |
| `A \| B` | either alternative (alternatives cannot bind variables) |
| `(p)` | grouping |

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

Tuples are not a match pattern yet: destructure them with `let`
first (see Tuples).
