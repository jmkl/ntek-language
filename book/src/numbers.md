# Numbers and logic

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

## Random numbers

`rand()` gives a float from 0 (inclusive) up to but not including 1.
`rand_int(n)` gives a whole number from 0 up to but not including
`n` — so a dice roll is `rand_int(6) + 1`:

```ntek
let roll: int = rand_int(6) + 1;

print("{}", roll);
```

For a quick either/or based on a test, use the ternary form
`test ? value_if_true : value_if_false`:

```ntek
let age: int = 20;
let label: str = age >= 18 ? "adult" : "minor";

print(label);
```

Prints `adult`.
