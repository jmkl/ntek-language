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
- `host_signatures()` lists everything registered, sorted by name —
  hosts use it to emit editor declarations that cannot drift from
  the runtime.
- `call_host_fn(name, &args)` calls one from Rust (handy in tests).
- `has_fn(name)` checks a registration.

Host functions take positional arguments only: named arguments are a
script-function feature. Their names join the same namespace as
builtins, so a script cannot redefine a registered one.
