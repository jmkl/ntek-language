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

`if` can also produce a value, when both branches do (so it needs an
`else`). The last expression of each branch is the value:

```ntek
let n: int = 5;
let label: str = if n >= 0 { "non-negative" } else { "negative" };
print(label);
```

It works anywhere a value is expected, chaining with `else if`:

```ntek
let score: int = 85;
let grade = if score >= 90 { "A" } else if score >= 80 { "B" } else { "C" };
print(grade);   // B
```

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
includes 10:

```ntek
let total: int = 0;

for x in 1..=4 {
    total += x;
}

print("{}", total);
```

Prints `10`.

It also walks collections:

```ntek
let items = ["a", "b"];
for x in items { print(x); }         // each item
for i, x in items { print("{} {}", i, x); }   // index + item
let d: json = { a: 1, b: 2 };
for k, v in d { print("{}={}", k, v); }       // key + value
```

A collection is captured as a snapshot when the loop starts:
changing the vector inside the body does not change what the loop
visits. Loop variables are immutable and scoped to the body.

## if let: when a value might be missing

`if let` runs a block when a value matches a pattern, with the
pattern's names bound. It works with `some`, `ok`, `err` and `none`,
and may have an `else`:

```ntek
let maybe: option<int> = "42".to_int();

if let some(v) = maybe {
    print("got {}", v);
}

if let err(e) = risky() {
    print("failed: {e}");
} else {
    print("fine");
}
```

Prints `got 42`. (`"42".to_int()` gives `some(42)` because the text
really is a number; `"abc".to_int()` would give `none`.)

## match

`match` picks the first arm whose pattern fits, and as an expression
every arm is a value:

```ntek
let n: int = 2;

let word: str = match n {
    1 => "one",
    2 => "two",
    _ => "many",
};

print(word);
```

Prints `two`. The `_` arm catches everything else. See Match and
patterns for the full pattern grammar, exhaustiveness and matching
enums, options and results.
