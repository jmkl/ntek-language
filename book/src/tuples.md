# Tuples

A tuple groups a fixed number of values of any types, in order:

```ntek
let t = (1, "hello", 20.5);   // tuple<int, str, float>

print("{}", t.0);            // 1
print("{}", t.1);            // hello
print("{}", t[2]);           // 20.5  (same as t.2)
```

Element types are checked when you compile: `t.5` on a three-element
tuple is an error, and so is using `t.0` as a string.

## Taking a tuple apart

A `let` pattern can destructure a tuple into named values. `_` skips
a slot:

```ntek
let (which, value) = ("x", 42);
print("{which} {value}");     // x 42

let (a, (b, c)) = (1, (2, 3)); // nested tuples work too
print("{} {} {}", a, b, c);    // 1 2 3
```

## Returning several values

The most common use: a function that returns more than one thing.

```ntek
fn divmod(a: int, b: int): tuple<int, int> {
    return (a / b, a % b);
}

let (q, r) = divmod(17, 5);
print("{} {}", q, r);         // 3 2
```

## As data

Tuples serialize to JSON as arrays, and `decode<tuple<...>>(json)`
reads them back. There is no empty tuple — use `void` or `option`
for “no value”.

Tuples also work as patterns in `match` and `if let`, including
nested inside `some(...)` / `ok(...)`:

```ntek
let pair: tuple<option<int>, option<int>> = (some(1), some(2));
match pair {
    (some(a), some(b)) => print("{} {}", a, b),
    _ => print("missing"),
}
```

Prints `1 2`. Against a dynamic `json` value a tuple pattern
matches an array element-wise.
