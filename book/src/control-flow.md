# Making choices and loops

`if` runs a block when its test is true. Add `else if` and `else`
for more branches.

```ntek
let age: int = 15;

if age >= 18 {
    print("adult");
} else if age >= 13 {
    print("teen");
} else {
    print("kid");
}
```

Prints `teen`.

`while` repeats a block while its test stays true. `break;` stops
the loop early; `continue;` jumps to the next round.

```ntek
let n: int = 0;

while n < 3 {
    n += 1;
}

print("{}", n);
```

Prints `3`.

`for` loops over a range — `0..10` stops before 10, `0..=10`
includes 10 — or over a list, item by item (or index + item):

```ntek
let total: int = 0;

for x in 1..=4 {
    total += x;
}

print("{}", total);
```

Prints `10`.

## match: picking one of several shapes

`match` checks a value against several patterns and picks the arm
that fits. Used as an expression, every arm is a value:

```ntek
let n: int = 2;

let word: str = match n {
    1 => "one",
    2 => "two",
    _ => "many",
};

print(word);
```

Prints `two`. The `_` arm catches everything else.

## if let: when a value might be missing

Some functions return `option<...>` — either `some(value)` or
`none`. `if let some(x) = ...` runs the block only when there is a
value, with `x` bound to it:

```ntek
let maybe: option<int> = "42".to_int();

if let some(v) = maybe {
    print("got {}", v);
}
```

Prints `got 42`. (`"42".to_int()` gives `some(42)` because the text
really is a number; `"abc".to_int()` would give `none`.)
