# ntek TODO

Future work, extracted from the spec's out-of-scope list (§18) and from
deferred design decisions. Tick off and delete an item when it lands —
the spec (`docs/language-specification.md`) is updated in the same
change; implementations claiming spec compatibility must not add §18
features implicitly.

## Language (spec §18 candidates)

- [ ] Variadic function parameters (`...args`).
- [ ] Interpolation inside plain `"..."`/`'...'` strings (backticks and
      `format` literals cover most cases; low priority).
- [ ] C-style `for` loops (range/for-each cover most cases).
- [ ] Implicit `float`-to-`int` conversion (deliberate exclusion;
      revisit only with a spec change).
- [ ] User-defined operator overloading.
- [ ] Classes/inheritance, interfaces/traits (presumably never;
      tracked so the decision stays explicit).
- [ ] Async/await and generators/coroutines (structured threads
      landed; async still a big semantics change).
- [ ] Host-defined types usable inside scripts (hosts currently expose
      values as `json`, primitives, and functions only).

## Stdlib / IO host library follow-ups

- [ ] `set_env`: blocked by edition-2024 `env::set_var` unsafety plus
      the crate's `forbid(unsafe_code)` — needs a deliberate waiver or
      permanent drop.
- [ ] Fire-and-forget processes (spawn without capturing output);
      `exec` is synchronous-only today.
- [ ] Someday, maybe: opt-in *windowed* graphics host library for
      toy games (`register_gfx_fns` over minifb: open window, poll
      keys/dt, draw rects, present). Text-mode TUIs already exist
      behind the `terminal` feature (`examples/menu.ntek`,
      `examples/doom_tui.ntek`); windowed graphics is explicitly
      *not* core purpose; host-opt-in only, if ever.

## Embedding

- [ ] Async host functions (awaiting host futures from scripts) —
      tied to the async language item above. (Poll-style host fns
      like `key_in` cover the practical cases without language async.)

## CLI / tooling

- [ ] `ntek fmt` subcommand (formatter exists in the LSP; add a CLI
      front-end with `--check` for CI).
- [ ] `ntek repl` for interactive daily use.
- [ ] `ntek run -` to execute a script from stdin.

## Recently completed

- [x] Namespaces: per-file modules, qualified access (`mod::item`,
      `mod::Enum::Variant`, qualified types), selective imports
      (`import m::{x};`) — breaking change from the flat shared
      namespace (spec v0.3, §12)
- [x] Structured threads: `spawn`/`thread::spawn`, `task<T>.join()`,
      shared limits, `@global` flush-at-join; core interruptible
      `sleep_ms`/`thread::sleep_ms` (spec §11.6)
- [x] Host-defined opaque types (`register_host_type`, `Type::Host`,
      `Value::host`/downcast) - §15
- [x] LSP: enum-variant + schema-field go-to-definition (incl.
      imports), hover for locals/parameters; Zed/helix extension
      files regenerated (in sync at tree-sitter `a175a50`); installed
      `ntek-lsp` refreshed (`--features terminal`)
- [x] Named function arguments (script-defined functions) and the
      `fmt` alias for `format` - §10.5, §11.1
- [x] `exec_with` options (stdin/cwd/env), `path_*` helpers + `glob`,
      ISO date helpers (`now_iso`/`format_iso`/`parse_iso`), and host
      cancellation via `Engine::abort_handle()` - §11.5, §15
- [x] Multiple type-error diagnostics (per-declaration recovery;
      LSP shows all, `ntek check` lists all, `compile()` unchanged) - §13
Kept for visibility; prune freely once stale.

- [x] Per-user global module directory fallback for `import`
      (script dir wins; `%APPDATA%\ntek`, `$NTEK_MODULE_DIR` override) - §12;
      host manifest renamed `hosts.json` → `ntek-lsp.json`
- [x] `ok(..)`/`err(..)`/`some(..)` constructors + `try` expression
      (raised errors → `err(str)`; composes with `?`) - §10.6
- [x] Lua-style pattern matching for strings (`find_pat`/`match_pat`/
      `captures`/`matches`, step-capped) - §8.3; real regex stays a
      host-library matter (§18)
- [x] Rust-style `?` propagation (+ `ok` return wrapping) - §10.6
- [x] `break` / `continue` statements
- [x] Closures/lambdas + `fn(...) -> T` types; `map`/`filter`/`fold`/`sort_by`
- [x] Opt-in IO host library (`register_io_fns`, CLI fully enabled) — §11.5
- [x] Fast native IO primitives: `move_path`, binary-safe `copy_file`/`copy_dir`,
      `file_info`, `touch`, `temp_dir`/`temp_file`, `which`, `eprint`
- [x] `Engine: Send + Sync` (Arc host callbacks; one shared `Arc<Engine>`)
- [x] Raw fallible host registration (`register_raw_fn`)
- [x] LSP go-to-definition for locals/params and imported modules
- [x] Tree-sitter grammar for the above (ntek-language submodule `15c9a79`)
- [x] `cwd()` IO host function; tree-sitter `generate.ntek` replaces
      `generate.nu` (submodule `8661f3c`, TOML output verified identical)
