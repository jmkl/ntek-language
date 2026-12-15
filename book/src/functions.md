# Functions

A function takes inputs (parameters), does its work, and may give
back a value with `return`. A parameter can have a default value,
used when the caller leaves it out.

```ntek
fn add(a: int, b: int = 10): int {
    return a + b;
}

print("{}", add(5));
print("{}", add(5, 1));
```

Prints `15` and `6`.

A function can call itself. This one multiplies downward:

```ntek
fn fact(n: int): int {
    if n <= 1 {
        return 1;
    }
    return n * fact(n - 1);
}

print("{}", fact(5));
```

Prints `120`.
