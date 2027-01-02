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
  `on_flush(f)` replaces the `flush()` hook (stdout by default) —
  hosts whose output goes elsewhere flush that sink there.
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

## Editor support: name your app

After registering everything, name the app:

```rust
engine.set_app_name("gallery_app");
engine.compile_file(&config_dir.join("config.ntek"))?;
```

No manifest file to write or keep in sync yourself. On every file
compile (`compile_at` / `compile_file`), before checking, the engine
writes `<global module dir>/hosts/gallery_app.json` — on Windows
`%APPDATA%\ntek\hosts\gallery_app.json`, with `$NTEK_MODULE_DIR`
overriding the base directory. The file contains the app name, the
`roots` (folders of scripts compiled so far that still exist), your
host `types`, and `hostFunctions` generated from the live registry,
so editor signatures cannot drift from runtime ones. The name must
be non-empty ASCII letters, digits, `_` or `-` (anything else is a
host programming error and panics).

The language server applies a manifest only to scripts in or below
one of its roots (the most specific root wins; ties merge), re-reads
it from disk on every request — so the next compile updates the
editor with no restart — and app declarations win name collisions
over the standard and manually declared ones. App manifests are
data-only: a `hostFunctionsCommand` inside one is never executed.
If the app and the language server see different global module
directories, point the server at the right place with
`initializationOptions.hostsDir`.

> **Deprecated:** the previous manual approaches — writing an
> `ntek-lsp.json` yourself (`write_host_manifest` /
> `host_manifest_json`), declaring functions through
> `initializationOptions`, a project manifest's
> `hostFunctionsCommand`, and `extraManifestDirs` — still work in
> current builds, but they are deprecated and subject to deletion.
> Migrate to `set_app_name`.
