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

- [ ] Lua-ish loop conveniences: `repeat ... until`, numeric `for` with a
      step (`for i in 1..=10 step 2` or `for i = 1, 10, 2`).
- [ ] `@global` inside closures: the captured copy shadows the engine
      store, so mutations do not compose across calls. Decide whether
      globals should be looked up dynamically instead.

## Stdlib / IO host library follow-ups

- [ ] `set_env`: blocked by edition-2024 `env::set_var` unsafety plus
      the crate's `forbid(unsafe_code)` — needs a deliberate waiver or
      permanent drop.
- [ ] No-clobber IO defaults with opt-in overwrite: `copy_file`/
      `copy_dir`/`move_path` overwrite today; a `_with` variant taking
      `{ overwrite: bool }` plus pre-checked conflicts in `copy_dir`
      (discussed, deferred).
- [ ] `join_timeout(ms)` on `task` values (join is blocking today).
- [ ] Hash/crypto host library behind a feature: `sha256`/`md5` etc.,
      `uuid`, `random_bytes` (the text encoding builtins landed).
- [ ] Networking host library behind a `net` feature: `http_get`/
      `http_request`, websocket, dns, url helpers (needs rustls for
      https; see docs/lua-comparison.md discussion).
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
- [ ] Several app states per engine (Tauri-style `StateManager`); today
      `Engine::set_state` holds one value, so hosts bundle them in one
      struct.

## Performance

- [ ] Intern identifiers to symbols at parse time, resolve variable
      slots in the checker, and look bindings up by index instead of
      string compare (the biggest remaining interpreter win).
- [ ] Copy-on-write containers (`Arc` + make-mut-on-write) so value
      clones are cheap (also the "shared semantics" item above).
- [ ] Bytecode compiler + stack VM (keep the tree-walker as reference),
      the path to closing the compute gap with Lua.

## CLI / tooling

- [ ] `ntek repl` for interactive daily use.
- [ ] `ntek run -` to execute a script from stdin.

## Recently completed

- [x] Data-carrying enum variants, Rust-style: tuple fields
      (`Circle(int)`), named fields (`Rect { w: int }`), recursive
      enums, payload patterns (`Circle(p)`, `Rect { w }`, `Rect { w:
      x }`, `Rect { .. }`), tagged-object JSON (`{"Circle": 1}`,
      `{"Rect": {"w": 1}}`; unit variants stay bare strings), and
      fixed a latent checker bug (pattern bindings were invisible in
      block arms of value `match`es) — §6.6, §9.4, §9.5
- [x] Lexer conveniences: string indexing `s[i]` (read-only, character
      indexes), `v[a..b]` slice syntax for vec/json (bounds checked,
      not clamped), `ord`/`chr` character-code builtins, and the
      single-character class methods `is_digit`/`is_alphabet`/
      `is_alnum`/`is_whitespace`/`is_upper`/`is_lower` — the
      script-realm lexing toolkit (§5.2, §8.3, §11.3; tree-sitter +
      formatter + book verified)
- [x] Tuple patterns in `match` / `if let` (nested, `(p,)`, against
      `json` arrays), `else if let` chains, and bare `none` as a
      type-directed constructor expression (§9.4, §9.5, §10.6)
- [x] `ntek fmt` subcommand (in-place; `--check` for CI; honors
      `//#[skip_format]` blocks, same formatter as the LSP)
- [x] Callbacks both ways: `Engine::call_value` (stored handlers),
      `register_callback_fn` + `HostCtx`/`Callback` (mid-run),
      `State<T>` + `Engine::set_state`, `#[ntek_fn]`, `reg!` +
      `Engine::register`, `register_all!`, `#[derive(IntoValue)]` - §15
- [x] Auto-generated LSP manifest: `Engine::host_manifest_json`,
      `host_signatures_value`, `write_host_manifest`; LSP
      `extraManifestDirs` fallback
- [x] `exec_detached` + `kill_process` IO host functions
- [x] `if` as an expression (`let x = if c { 1 } else { 2 };`) and block
      arms in value `match` (the block's tail is the arm's value)
- [x] Methods on any type (`fn Point::len`, `fn int::twice`,
      `fn vec::sum`; called `p.len()`), schema-type methods
      `Method::call` dispatch, builtin shadowing rejected
- [x] Struct update `{ x: 10, ..p }` (spread in object literals)
- [x] `unwrap_or` on option/result; encoding builtins
      (`base64_encode/decode`, `hex_encode/decode`, `utf8_bytes`,
      `utf8_from_bytes`); random helpers (`rand_range`, `rand_float`,
      `vec.choice`, `vec.shuffle`)
- [x] String escapes `\e`, `\xNN`, `\uNNNN`; formatter fixes (postfix
      `?` vs ternary, `tuple<...>` generics)
- [x] Performance: mimalloc (CLI, `mimalloc` feature), FxHash
      (`fast-hash`), rayon for `copy_dir` + large sorts (`parallel`),
      flat `Vec` scopes with recycling, single coercion lookup,
      batched step counter, variable resolution fast path - see
      docs/lua-comparison.md
- [x] Book reorganised (17+ chapters, embedding part, tours:
      `examples/tour.ntek` and `examples/embed_tour.rs`); tree-sitter
      updated for imports, methods, named args, tail expressions,
      ternary/postfix `?`, escapes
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
