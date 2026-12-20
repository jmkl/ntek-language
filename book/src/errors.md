# Errors: result, option, ?, try

Things can be missing or fail. ntek models that with two types:

- `option<T>` — either `some(value)` or `none`
- `result<T, E>` — either `ok(value)` or `err(reason)`

Build them with the constructors `some(x)`, `ok(x)`, `err(x)`.
`ok(...)` and `err(...)` need a `result<...>` slot to aim at (a
variable annotation or a function's return type), because the
other half of the type can't be guessed from one value.

```ntek
fn safe_div(a: int, b: int): result<int, str> {
    if b == 0 {
        return err("cannot divide by zero");
    }
    return ok(a / b);
}

let r: result<int, str> = safe_div(10, 0);

let msg: str = match r {
    ok(v) => format("got {v}"),
    err(e) => format("failed: {e}"),
};

print(msg);
```

Prints `failed: cannot divide by zero`.

## The ? shortcut

When a function returns a `result` (or `option`), `expr?` unwraps
it: on success you get the inner value; on `err`/`none` the whole
function returns that error right away. It only works inside a
function whose return type is `result<...>` or `option<...>` (not
at the top level of a script). It saves writing `match` for the
common case:

```ntek
fn safe_div(a: int, b: int): result<int, str> {
    if b == 0 {
        return err("cannot divide by zero");
    }
    return ok(a / b);
}

fn show(): result<int, str> {
    let n: int = safe_div(10, 2)?;
    return ok(n * 100);
}

print(show());
```

This prints an `ok(...)` value holding 500.

## unwrap_or: value or default

`unwrap_or(fallback)` gives the value inside an `option` or `result`,
or the fallback when it is empty:

```ntek
let o: option<int> = null;
let v: int = o.unwrap_or(0);        // 0

let r: result<int, str> = err("boom");
let w: int = r.unwrap_or(-1);       // -1
```

The fallback must have the same type as the inner value, and it is
evaluated like any argument, even when it is not needed.

## try: catching raised errors

Some failures are raised as errors instead of returned — dividing
by zero in an expression, reading a missing file. `try expr`
turns a raised error into an `err(...)` value (a `result` with a
`str` message), which `?` can then pass along:

```ntek
fn compute(): result<int, str> {
    let q: int = (try (10 / 0))?;
    return ok(q);
}

print(compute());
```

The division blows up, `try` catches it, `?` returns the error
from `compute`, so this prints an `err(...)` value instead of
crashing. Note the parentheses: `(try ...)?`, because `?` binds
to the thing right before it.
