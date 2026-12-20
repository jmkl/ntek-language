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

You can also label arguments by parameter name, in any order —
unlabeled arguments fill the next still-empty parameter, and
values are checked against the parameter they land on:

```ntek
fn move_to(x: int, y: int, speed: int = 10): int {
    return x * 1000 + y * 10 + speed;
}

print("{}", move_to(y: 2, x: 1));
print("{}", move_to(5, speed: 1, 7));
```

Prints `1030` and `5071`. Unknown labels, giving the same parameter
twice, and missing required parameters are errors. Labels work on
functions you define; built-in and host functions take plain
positional arguments.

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

## Documenting a function

Lines starting with `///` directly above a declaration document it.
Several in a row are one doc comment, line by line — just keep
stacking them:

```ntek
/// Adds up a list of numbers.
/// An empty list adds to zero.
fn total(xs: vec<int>): int {
    let sum = 0;
    for x in xs {
        sum += x;
    }
    return sum;
}
```

The same works with a `/** ... */` block. A blank line ends the
comment, so write it directly above the `fn`. Doc comments are for
people and editors only: the language server shows them on hover and
in completion, and the program itself ignores them. `////` (four
slashes) is an ordinary comment.

