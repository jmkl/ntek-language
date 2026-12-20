# Deferred calls (`defer`)

Sometimes you want to *describe* a call instead of running it, so a
host program — a launcher, a key remapper like QuickRestore — can
decide when, or whether, to run it. That is what `defer` does:

```ntek
fn double(x: int): int { return x * 2; }

let d = defer double(21);
print(d);
```

Prints `defer double(21)`. The call is captured, not executed: `double`
never runs, and `d` is plain data you can store in variables, put into
objects and vectors, or hand to the host.

## The rules

- **Syntax**: `defer name(args)` or `defer mod::name(args)` with the
  module prefix used for qualified imports (see the modules chapter).
  The callee is a function name and the arguments are positional.
  Named arguments (`defer f(x: 1)`) are rejected.
- **Type-checked like a normal call**: the name must resolve to a
  script function, a builtin, or a host function, and the arguments
  must match its signature. A typo or a wrong argument type is a
  compile error, pointing at the call.
- **Arguments are evaluated when the `defer` runs**, not when the
  captured call is later invoked:

  ```ntek
  let n = 5;
  let d = defer double(n);
  n = 9;
  print(d);
  ```

  Prints `defer double(5)` — the captured argument is the value at
  defer time.
- **What can be deferred**: functions defined in the script, builtins,
  and functions the embedding program registered on the engine. Host
  functions depend on the host — QuickRestore registers things like
  `bring_to_front()` for window control, and its configs defer calls
  to both kinds.
- **The captured value is inert**: it flows like `json` (objects,
  vectors, function returns), displays in source form, and
  `serialize(..)` rejects it — it is a pending call, not data with a
  JSON shape.
- **No shadowing**: with `let double = 5;` in scope,
  `defer double(21);` is an error. The capture is by *name* — the host
  resolves it later, where the variable does not exist.

## For host programs

A deferred call arrives as its own value variant. Resolve it the same
way script code resolves calls — script-defined functions first, host
functions second:

```rust
match value {
    ntek::Value::Deferred { name, args } => {
        if script.defines_fn(name) {
            engine.call_fn(script, name, args.clone())?;
        } else {
            engine.call_host_fn(name, &args)?;
        }
    }
    _ => {}
}
```

`Script::defines_fn` reports whether the name is defined in the script
(host functions live in the engine's registry), and
`Engine::call_host_fn` runs a registered one. QuickRestore builds its
whole keymap on this: a binding like `action: defer local_func(10,
"something")` is captured at config load and invoked when the key is
pressed.

The captured `name` is the *resolved* name: a script function in an
imported module arrives module-qualified (`apps::photoshop::color_knob`),
even when the script wrote it bare, so `defines_fn` / `call_fn` match it
directly. Host and builtin functions keep their written name.
