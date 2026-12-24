# Embedding ntek in Rust

`Engine` is the one type a host application touches. Create one,
register whatever the scripts may call, then compile and run:

```rust
use ntek::Engine;

let mut engine = Engine::new();
engine.register_fn("add", |a: i64, b: i64| a + b);

let value = engine.run("let x: int = add(1, 2); return x;")?;
```

`run` is `compile` + `execute`. For a script you keep around:

```rust
let script = engine.compile("fn handle(req: json): json { return { echo: req }; }")?;
let response = engine.call_fn(&script, "handle", vec![ntek::Value::from_json(r#"{"a":1}"#)?])?;
println!("{}", response.to_json()?);
```

- `compile(source)` / `compile_file(path)` / `compile_at(source, path)`
  parse and type-check; `execute(&script)` / `run_file(path)` run one.
- `call_fn(&script, name, args)` calls a script function from Rust;
  top-level `let`/`const` declarations are initialised first.
- `check_all(source)` returns every type error instead of the first.
- `on_print(f)` replaces the stdout sink for `print(...)`.
- `Value` is the boundary type: `Value::from_json(text)`,
  `value.to_json()`, plus serde-style accessors (`get`, `as_str`,
  `as_i64`, `as_array`, ...). `FromJsonValue` / `ToJsonValue` (and
  their derive macros) convert Rust structs.
- Imports: `compile_file` reads modules from disk;
  `set_module_loader(|name, importer| Result<String, String>)`
  resolves them yourself. `set_module_fallback_dirs(..)` and
  `global_module_dir()` control the per-user library folder.

`Engine` is `Send + Sync`: share one as `Arc<Engine>` across threads
(registration, which needs `&mut`, happens before sharing). Each
`run` / `call_fn` gets its own interpreter, so concurrent calls share
only the host registry, the print sink and the `@global` store.

Scripts never panic the host: `compile` and `run` return
`ntek::Result<_, ntek::Error>` with structured errors.

For editor support, an app can write its host-function declarations as an
`ntek-lsp.json` the language server discovers:

```rust
engine.write_host_manifest(std::path::Path::new("app/ntek-lsp.json"))?;
```

`host_manifest_json()` gives the same content as a string, and
`host_signatures_value()` just the declarations array (for a
`hostFunctionsCommand`).
