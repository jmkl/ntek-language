# Numbers, math and logic

Math works like you expect: `+`, `-`, `*`, `/`, and `%` (remainder).
Comparing numbers gives `true` or `false`: `==`, `!=`, `<`, `>`,
`<=`, `>=`. Combine true/false tests with `&&` (and), `||` (or),
and `!` (not).

```ntek
let score: int = 17;
let passed: bool = score >= 10 && score < 100;
let bonus: bool = !passed;

print("passed={passed} bonus={bonus}");
print("remainder={}", score % 5);
```

Prints `passed=true bonus=false` and `remainder=2`.

An `int` goes where a `float` is expected without any extra work
(`let ratio: float = 1;` is fine). The reverse is never implicit:
use `int(x)` to truncate a float, `float(x)` to widen an int, and
`str(x)` to turn any value into text.

## Math functions

`abs(x)`, `min(a, b)`, `max(a, b)`, `floor(x)`, `ceil(x)`,
`round(x)`, `sqrt(x)`, `pow(base, exp)`, `sin(x)`, `cos(x)`,
`atan2(y, x)` (angle in radians). `abs` keeps its input type; `min`
and `max` give an int only when both inputs are ints; `floor`,
`ceil` and `round` give an `int`; the rest give a `float`.

```ntek
print("{} {} {}", max(3, 7), round(2.6), sqrt(9.0));
```

Prints `7 3 3.0`.

These names may be shadowed by your own functions or host functions.

## Random numbers

`rand()` gives a float from 0 (inclusive) up to but not including 1.
`rand_int(n)` gives a whole number from 0 up to but not including
`n` — so a dice roll is `rand_int(6) + 1`:

```ntek
let roll: int = rand_int(6) + 1;

print("{}", roll);
```

Neither is cryptographic, and neither repeats across runs.

More random helpers: `rand_range(min, max)` gives an int and
`rand_float(min, max)` a float in `[min, max)`, and vectors have
`v.choice()` (a random item as an `option`) and `v.shuffle()` (reorder
in place):

```ntek
let dice: int = rand_range(1, 7);   // 1..=6
let v = [1, 2, 3, 4];
v.shuffle();
print("{} {}", dice, v.choice());
```

## Either/or values

For a quick either/or based on a test, use the ternary form
`test ? value_if_true : value_if_false`:

```ntek
let age: int = 20;
let label: str = age >= 18 ? "adult" : "minor";

print(label);
```

Prints `adult`.

Checking what something is: `typeof(x)` gives a type value that
compares with the type names:

```ntek
print("{}", typeof(1.5) == float);   // true
```
