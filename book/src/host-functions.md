# Host functions

Expose a Rust function or closure to scripts:

```rust
engine.register_fn("add", |a: i64, b: i64| a + b);
```

The script signature is derived from the Rust types. Parameters and
return values may be `i64`, `f64`, `bool`, `String`, `Vec<T>`,
`Option<T>`, `Result<T, E>`, `HashMap<String, T>`,
`BTreeMap<String, T>` and `Value` (any json). Up to four arguments.
`Result` returns become script errors on the `Err` side.

For signatures `register_fn` cannot express, register a raw callback
over argument values:

```rust
engine.register_raw_fn("fail", vec![], ntek::Type::Str, |_args| {
    Err(ntek::Error::host("nope"))
});
```

Other pieces:

- `declare_host_fn(name, params, ret)` declares a signature without
  an implementation, so scripts type-check in editor tooling;
  calling it at runtime is an error.
- `set_host_doc(name, "hover text")` attaches documentation (shown
  by the language server; it rides along in `host_signatures`).
- `host_signatures()` lists everything registered, sorted by name.
  With `engine.set_app_name(..)`, the editor manifest is generated
  from it automatically (see Embedding); emitting declarations by
  hand is the deprecated approach.
- `call_host_fn(name, &args)` calls one from Rust (handy in tests).
- `has_fn(name)` checks a registration.

Host functions take positional arguments only: named arguments are a
script-function feature. Their names join the same namespace as
builtins, so a script cannot redefine a registered one.

## Calling script closures from Rust

A script can hand a function to the host, which stores it and calls it
later (an event handler, a comparator, a hook):

```rust
// app side: receive and store the handler
engine.register_fn("set_handler", move |f: Value| {
    *slot.lock().unwrap() = Some(f);      // Value::Function(_)
});

// ...later, on an event:
let reply = engine.call_value(&script, &handler, vec![Value::Str("key".into())])?;
```

```ntek
fn install() {
    set_handler(|x: str| format("handled {x}"));
}
```

`call_value` takes the compiled script, the closure value and its
arguments, and returns what the closure returns. It behaves like
`call_fn`: top-level `let`/`const`s are initialised first and `@global`
values persist between calls.

For the other direction in time, `register_callback_fn` gives a host
function a `HostCtx` it can use to call script closures *while the
script is running*:

```rust
engine.register_callback_fn(
    "each",
    vec![Type::Vec(Box::new(Type::Json)), Type::Function(vec![Type::Json], Box::new(Type::Void))],
    Type::Void,
    |ctx, args| {
        let Value::Vec(items) = &args[0] else { return Err(Error::host("each expects a vec")) };
        for item in items {
            ctx.call(&args[1], vec![item.clone()])?;   // run the script callback
        }
        Ok(Value::Void)
    },
);
```

```ntek
each([1, 2, 3], |x: json| print("{}", x.as_int().unwrap_or(0)));
```

The nested calls share the run's limits, abort flag and `@global`
store, so a callback cannot escape the sandbox. Calling such a function
directly from Rust (without a running interpreter) is an error.

## Less boilerplate: `#[ntek_fn]`

With the `derive` feature (on by default) an attribute macro writes the
registration for you:

```rust
use ntek::{Engine, Error, Value, ntek_fn};

/// Doubles every number and sums the results.
#[ntek_fn]
fn sum_doubled(items: Vec<i64>) -> i64 {
    items.iter().map(|n| n * 2).sum()
}

#[ntek_fn(name = "apply_each")]
fn each(items: Vec<Value>, mut f: ntek::host::Callback) -> Result<(), Error> {
    for item in items { f.call(vec![item])?; }
    Ok(())
}

fn main() {
    let mut engine = Engine::new();
    register_sum_doubled(&mut engine);   // generated next to each fn
    register_each(&mut engine);
}
```

- `register_<fn_name>(engine)` is generated (the Rust name decides it;
  `name = "..."` sets the name scripts see). Collect them as a builder
  step with `reg!` + `Engine::register`:

  ```rust
  engine
      .register(ntek::reg![sum_doubled, each])
      .register(ntek::reg![other_stuff]);
  ```

  (`ntek::register_all!(&mut engine, sum_doubled, each);` is the
  imperative equivalent.)

- `&mut HostCtx` parameters are injected, `Callback` parameters become
  script closures you can call, other parameters convert with
  `FromValue`, and the return converts with `IntoValue`
  (`Result<T, ntek::Error>` raises a script runtime error).
- A `State<T>` parameter is filled from the engine's state, so a
  function can keep things in the app:

  ```rust
  #[derive(Default)]
  struct AppState { handlers: Mutex<HashMap<String, Value>> }

  #[ntek_fn]
  fn on(state: State<AppState>, name: String, handler: Value) {
      state.handlers.lock().unwrap().insert(name, handler);
  }
  ```

  ```rust
  engine.set_state(AppState::default()).register(ntek::reg![on]);
  ```

  `State<T>` is an `Arc` handle (deref to `T`, cloneable, `Mutex` for
  mutation). One state per engine: put several things in one struct.
  The parameter is invisible to scripts (`on("key", |ev| ...)` takes two
  arguments), and registering a function that needs state without
  setting it fails immediately with a clear message.
- `///` lines become the function's hover documentation.
- `ret = json` declares the script type for a return type without a
  `Typed` impl (e.g. a struct that only implements `ToJsonValue` +
  `IntoValue`). `#[derive(ToJsonValue, IntoValue)]` on a struct gives you
  both: `IntoValue` is implemented as `to_json_value`.

`examples/ntek_fn.rs` (with `examples/ntek_fn.ntek`) is the runnable
version.
