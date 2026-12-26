<p align="center">
  <img src="assets/logo.png" alt="Description" width="300">
</p>

# ntek

A small, statically typed, Rust-inspired scripting language for embedding in
Rust applications, built around **producing and consuming JSON**: a first-class
`json` type, typed schemas with serialize/deserialize, and template strings for
building payloads. Tree-walking interpreter with a dependency-free core
(performance features are opt-in Cargo features), Rust 2024.

> **Status:** working end to end and tested: lexer, parser, type checker,
> tree-walking interpreter, host-function bridge, CLI, language server,
> tree-sitter grammar and an mdBook guide. `examples/spec_example.ntek` (the
> spec's §19 program) runs, and `cargo test` is green.

Language spec: [`docs/language-specification.md`](docs/language-specification.md)

## Editor support for embedded apps

After registering host functions and types, name your app:

```rust
engine.set_app_name("gallery_app");
engine.compile_file(&config_dir.join("config.ntek"))?;
```

This writes `hosts/gallery_app.json` in the global ntek directory
(`%APPDATA%\ntek` on Windows). The language server applies it to scripts in
that folder and below.

## Embedding

```rust
use ntek::{Engine, Value};

let mut engine = Engine::new();

// script -> app: a host function that receives JSON (`Value` = any json)
engine.register_fn("send", |endpoint: String, payload: Value| {
    println!("-> {endpoint}: {}", payload.to_json().unwrap_or_default());
    true
});
engine.run(r#"let sent: bool = send("/hello", { message: format("hi {}", 1 + 1) });"#)?;

// app -> script: call a script function with a JSON request
let script = engine.compile("fn handle(req: json): json { return { echo: req }; }")?;
let response = engine.call_fn(&script, "handle", vec![Value::from_json(r#"{"a":1}"#)?])?;
println!("{}", response.to_json()?);   // {"echo":{"a":1}}
```

Host functions can take/return `i64`, `f64`, `bool`, `String`, `Vec<T>`,
`Option<T>`, `Result<T, E>`, `HashMap<String, T>`, `BTreeMap<String, T>` and
`Value`. Errors are structured (`ntek::Error`), never panics. See
`examples/embed.rs`.

The host can also call script closures: `engine.call_value(&script, &handler, args)`
for a function the script handed over, and `register_callback_fn(..)` for host
functions that receive a `HostCtx` and may call script callbacks mid-run.

With the `derive` feature, `#[ntek_fn]` on a Rust function generates its
`register_<name>(engine)` registration (typed parameters, `Callback`
arguments, `&mut HostCtx`, `///` docs) — see `examples/ntek_fn.rs`.

## CLI

```text
ntek run   script.ntek    # type-check, then execute
ntek check script.ntek    # type-check only
ntek help                 # every built-in and host function, with docs
ntek help io              # one category: functions | methods | io | term | all
ntek help --write         # dump the reference to %APPDATA%/ntek/builtins.md
ntek dump-hosts           # the IO host-function declarations as JSON
ntek associate            # register the .ntek file association (Windows)
```

`run` and `check` accept limit flags: `--untrusted` (small budgets, 1 s
timeout), `--unlimited`, `--max-steps N`, `--timeout-ms N` (see
[Limits and safety](#limits-and-safety)). Arguments after the file (or after
`--`) reach the script through `args()`.

## Layout

```text
src/
  lib.rs          crate root + re-exports
  main.rs         the `ntek` CLI (run / check / help / dump-hosts / associate)
  engine.rs       Engine / Script: the public embedding API    (§15)
  host.rs         register_fn machinery (arity 0-4)            (§15)
  convert.rs      FromValue / IntoValue / Typed for Rust types (§15)
  span.rs         source locations                             (§14)
  error.rs        Error, ErrorKind, rendering with caret       (§14)
  token.rs        TokenKind, template parts                    (§2)
  lexer.rs        source -> tokens                             (§2, §8)
  ast.rs          syntax tree mirroring the EBNF               (§16)
  parser.rs       tokens -> AST                                (§16)
  types.rs        Type, ObjectSchema, FnSig                    (§3)
  check.rs        static type checker                          (§13)
  value.rs        runtime Value                                (§3)
  json.rs         JSON parse / write (compact, spaced, pretty) and typed decode
  limits.rs       Limits: step / time / size / thread budgets
  stdlib.rs       str / vec / json methods, math, random, encoding
  format.rs       token-based formatter (used by the LSP)
  builtin_docs.rs docs for built-ins (shared by `ntek help` and the LSP)
  env.rs          scope stack                                  (§12)
  interp.rs       tree-walking evaluator                       (§1)
  host_io.rs      the IO host library (files, env, process, ...)
  host_term.rs    the terminal host library (menus, TUI helpers)
crates/
  ntek-derive/    proc macros: #[derive(ToJsonValue, FromJsonValue)]
  ntek-lsp/       the language server (LSP over stdio)
tree-sitter-ntek/ editor grammar (git submodule)
book/             the mdBook guide
docs/             language specification + Lua comparison
tests/            inference, stdlib, hardening, fuzz, lexer, parser, checker,
                  interpreter, json, templates, typed json, lsp, for-each,
                  builtins, types, host bridge, host io, imports, threading,
                  defer, examples, globals
examples/         tour.ntek (every language feature in one file),
                  embed_tour.rs (every host API in one file),
                  embed.rs, payload.ntek, spec_example.ntek, io.ntek,
                  menu.ntek, snake.ntek, doom_tui.ntek, life.ntek, donut.ntek,
                  config.rs, callbacks.rs + callbacks.ntek (host <-> script
                  callbacks), ntek_fn.rs + ntek_fn.ntek (#[ntek_fn]), modules/
```

The specification is [`docs/language-specification.md`](docs/language-specification.md),
the guide is [`book/`](book/) (build with `mdbook build book`), and
[`docs/lua-comparison.md`](docs/lua-comparison.md) compares ntek with Lua
(features and benchmarks).

## The `json` type

`json` is a built-in type for dynamic, nested key/value data, exactly the JSON
data model: `null`, `bool`, numbers (`int` / `float`), `str`, arrays and
objects (string keys -> json). At runtime an object is a
`BTreeMap<String, Value>` (sorted keys, so output is deterministic).

```ntek
let d: json = {
    "name": "Ann",                 // keys: identifiers or string literals
    age: 30,
    tags: ["a", 1, true],          // json arrays may mix types
    address: { city: "X", zip: null }
};

print("{}", d.name);                // field access      -> Ann
print("{}", d["age"]);              // string index      -> 30
print("{}", d.tags[1]);             // array index       -> 1
d.email = "ann@example.com";       // add / replace a key
d["tags"][0] = "z";                // nested assignment (parents must exist)
d.tags.push(false);

if d.age == 30 { }                 // json compares with any value
if let some(n) = d.age.as_int() { }   // typed extraction -> option<T>
```

Everything read out of a `json` is `json`, so there is no implicit unwrapping:
use `as_int()`, `as_float()`, `as_str()`, `as_bool()`, `as_vec()` (all return
`option<..>`) to get typed values.

| call                      | result                         |
| ------------------------- | ------------------------------ |
| `d.len()`                 | number of keys / array items   |
| `d.keys()`                | `vec<str>`                     |
| `d.has("k")`              | `bool`                         |
| `d.get("k")` / `d.get(0)` | `option<json>` (never errors)  |
| `d.remove("k")`           | `option<json>` (removed value) |
| `d.push(v)`               | append to an array             |
| `d.is_null()`             | `bool`                         |
| `json_parse(text)`        | `result<json, str>`            |
| `serialize(v)`            | compact JSON `str`             |
| `serialize_pretty(v)`     | indented JSON `str`            |
| `deserialize<T>(text)`    | `result<T, str>`               |
| `decode<T>(j)`            | `result<T, str>`               |

Reading a missing key with `d.k` / `d["k"]` is a runtime error; use `has` /
`get` for optional keys. A typed `json Person = {..}` instance can be stored in
a `json` (it keeps working as a plain object); to go the other way use
`decode<T>(..)`. An `option<T>` stored in a `json` slot takes its JSON form
(`some(v)` -> `v`, `none` -> `null`), so dynamic data never hides an option
wrapper; typed `option<..>` slots keep the real option.

From Rust: `Value::from_json(text)`, `value.to_json()`,
`Value::json_object([("k", Value::Int(1))])`, serde_json-style accessors
(`value.get("k")`, `as_str`, `as_bool`, `as_i64`, `as_u64`, `as_f64`,
`as_array`, `as_object`) for reading fields out of a returned config/JSON
value, and `HashMap<String, T>` /
`BTreeMap<String, T>` convert to and from `json` in host functions (or take a
`Value` for the whole tree).

## Printing and formatting

`print` and `format` take a string literal with Rust-style placeholders; the
placeholders are checked when the script is compiled.

```ntek
let name = "Ann";
let n = 5;
print("hello {name}");                     // hello Ann
print("{} + {} = {}", 1, 2, 1 + 2);        // 1 + 2 = 3
print("{user.name} lives in {user.address.city}");
print("{{literal braces}} and {n}");       // {literal braces} and 5

let s = format("{name} is {n}");           // like print, but returns the string
```

- `{}` takes the next argument (any expression); `{name}` and `{a.b.c}` embed a
  variable or field path. Anything else (`{1 + 2}`, `{0}`, `{:?}`) is an error:
  put the expression in an argument instead.
- `{{` and `}}` are literal braces. Unused or missing arguments are compile errors.
- Vectors, objects and `null` print as JSON; strings print as is.
- `print(value)` with a single non-literal argument prints it unchanged, so text
  held in a variable is never re-interpreted.
- Backtick strings are template strings and may span lines: `${expr}`
  (JS-style) interpolates any expression right where the string is written.
  Braces are otherwise literal text — embedded JS/JSON needs no escaping —
  and no escapes are processed. A literal `${` cannot be written directly;
  `$${x}` is a literal `$` followed by the value of `x`.

```ntek
let data = 12;
let result = `
console.log(${data})
`;
// "\nconsole.log(12)\n"

let id = 7;
let name = "Ann";
let body = `{"id": ${id}, "name": ${serialize(name)}}`;
// {"id": 7, "name": "Ann"}
```

A backtick template cannot contain another backtick template inside an
interpolation; `format(`...`)` with a backtick template is accepted and
simply returns the template.

To put a string _value_ into JSON text with correct quoting use
`serialize(value)`, as above.

## Enums and match

```ntek
enum Color { Red, Green, Blue }

let c = Color::Green;

match c {                          // as a statement
    Red => print("red"),           // a bare variant name works when the type is known
    Color::Green => { print("green"); }
    Blue => {}
}

fn name(c: Color): str {
    return match c {               // as an expression: every arm is an expression
        Color::Red => "r",
        Color::Green | Color::Blue => "gb",
    };
}
```

Patterns: `_`, a name (binds the value), `Enum::Variant`, int / string / bool
literals, `none`, `some(p)`, `ok(p)`, `err(p)`, and alternatives `A | B`
(alternatives cannot bind variables). A match must be exhaustive: cover every
variant, or add `_` / a name. Enums compare with `==`, print as their variant
name, and are JSON strings: `serialize(Color::Red)` is `"Red"`, and
`deserialize<Color>("\"Red\"")` / `decode<Color>(json)` read them back.
Enums, like schemas and functions, are declared at the top level.

## Tuples

Fixed-length, heterogeneous groups of values:

```ntek
let t = (1, "hello", 20.5);        // tuple<int, str, float> — inferred
print("{}", t.0);                  // 1  (or t[0])
print("{}", t.1);                  // hello

let (which, value) = t;            // destructuring; `_` binds nothing
let (a, (b, c)) = (1, (2, 3));     // nested

fn divmod(a: int, b: int): tuple<int, int> {
    return (a / b, a % b);
}
let (q, r) = divmod(17, 5);        // 3 2
```

Element types are checked statically (`t.5` on a 2-tuple is an error); match
arms that produce tuples unify element-wise. Tuples serialize to JSON as
arrays and `decode<tuple<int, str>>(json)` reads them back. There is no
empty tuple — use `void` / `option` for "no value". Tuples are not a match
pattern (yet): destructure with `let` or access with `.0` / `[0]`.

## Doc comments

```ntek
/// Computes the area of a circle.
/// Radius must be non-negative.
fn area(r: float): float { return 3.14159 * r * r; }
```

`///` lines (and `/** ... */` blocks) directly above a declaration are its
documentation: the LSP shows them on hover and in completion, under the
signature. A blank line breaks the attachment; `////` is an ordinary
comment. Doc comments are editor-only — the runtime ignores them.

## Modules

```ntek
// pan.ntek
import another;           // loads another.ntek from the same directory
import utils::strings;    // loads utils/strings.ntek

print(greet(Person::Ann));
```

An imported file may only contain `import`, `fn`, `json`, `enum`, `let` and
`const`. Each file is its own namespace: `import myutils;` binds the name
`myutils`, and items are accessed qualified — `myutils::greet(...)`,
`myutils::Person::Ann`, `let p: myutils::Point = ...`. Two modules may
declare the same name; only collisions within one file are errors.
`import myutils::{greet};` selectively brings named items into the
importing file's unqualified scope. A module's own imports are not
re-exported. Each file is loaded once, imports are resolved from the
directory of the file containing the `import` (a module's own imports look
next to that module first), and errors inside a module are reported with
that module's name and line.

From Rust: `engine.compile_file(path)` / `run_file(path)` read modules from
disk; for scripts that do not come from files give the engine a loader:
`engine.set_module_loader(|name, importer| Ok(source_of(name, importer)))`.

## Threads

`spawn(closure)` (or `thread::spawn(closure)`) runs a closure on a new
thread and returns a `task<T>`; `task.join()` waits and returns
`result<T, str>`. Spawn several first, then join them, to run in parallel:

```ntek
fn go(): result<str, str> {
    let a = spawn(|| heavy(1));
    let b = spawn(|| heavy(2));
    return format("{} {}", a.join()?, b.join()?);
}
```

Tasks are structured: the run joins every spawned thread before
returning (an unjoined failure fails the run), concurrency is capped by
`Limits.max_threads`, and all tasks share the run's step/time/output
budgets. Closures capture by value, so tasks share no mutable script
data — except the `@global` store, which a task flushes to when it
finishes and `join()` refreshes in the parent. `sleep_ms(ms)` (core
builtin, also `thread::sleep_ms(ms)`) sleeps interruptibly: host abort
and the time limit cut it short.

## Serialize / deserialize

```ntek
json Address = { city: str, zip: option<str> };
json User = { name: str, age: int, address: Address, nick: option<str> };

// text -> typed value (parse + validate)
let text: str = `{"name":"Ann","age":30,"address":{"city":"X"}}`;
if let ok(u) = deserialize<User>(text) {
    print("{} is {}", u.name, u.age);
}

// json value -> typed value
let r: result<User, str> = decode<User>(some_json);

// typed or json value -> text
let compact: str = serialize(u);        // {"address":{...},"age":30,...}
let pretty: str  = serialize_pretty(u); // indented
```

Decoding is strict and tells you where it went wrong:
`$.address: missing field 'city'`, `$.tags[0]: expected str, found int`.
`int` needs an integer, `float` accepts integers, `option<T>` accepts `null` or
a missing field, extra keys are ignored. `null` is `none` wherever an
`option<T>` is expected, and a plain `T` is accepted (as `some`) for an `option<T>`. `decode<T>` / `deserialize<T>` work for any
JSON-shaped `T`: primitives, `vec<..>`, `option<..>`, schemas, `json`.

## Editor support

**Language server** (`ntek-lsp`, its own crate at `crates/ntek-lsp`, LSP
over stdio):

```sh
cargo install --path crates/ntek-lsp
```

- diagnostics for lex, parse and type errors, with exact ranges; `@js`
  bodies are fully syntax-checked with oxc (the LSP crate's dependency —
  the ntek library itself has no oxc)
- hover and go to definition for locals, parameters, top-level
  `fn` / `json` / `let` / `const` / `@js` / `@global`, schema fields, enum
  variants, and names from imported modules
- `///` doc comments (and `/** ... */` blocks) shown on hover and in
  completion
- completion: keywords, types, built-in and host functions with signatures,
  names declared in the file, imported names, and the json / vec methods
  after a `.`
- document symbols (outline) and full-document formatting honoring the
  editor's tab size
- import-aware diagnostics: `import a::b;` is resolved next to the file

The editor cannot see the functions your app registers, so declare them in the
client's `initializationOptions` or they show up as "unknown function":

```lua
-- Neovim
vim.lsp.start({
  name = "ntek-lsp",
  cmd = { "ntek-lsp" },
  root_dir = vim.fn.getcwd(),
  init_options = {
    hostFunctions = {
      { name = "send", params = { "str", "json" }, ret = "bool" },
    },
  },
})
```

Highlighting: the tree-sitter grammar lives in `../tree-sitter-ntek`
(see its `SYMBOLS.md` for the full list of keywords, operators and built-ins).
The same logic is available as a library: `ntek_lsp::Server::handle`.

Current limits: the whole file is re-checked on every change (full sync);
there are no code actions, rename or references requests yet.

## Type inference

`let` and `const` can leave the type out; it is taken from the initializer and
then stays fixed:

```ntek
let x = 50;              // int
let name = "ntek";       // str
let ids = [1, 2, 3];     // vec<int>
let body = { ok: true }; // json (a dynamic object)
let t = format("n={x}"); // str
x = 2.5;                 // type error: expected `int`, found `float`
```

Annotate when you want something else: `let ratio: float = 1;`,
`let list: vec<int> = [];` (an empty vector has no type to infer),
`let u: User = { ... };` (a schema), `let slot: option<int> = null;`.
Function parameters and `json` schema fields always need types; return types
are optional (`void` when omitted).

## Standard library

**Numbers:** `abs min max floor ceil round sqrt pow`, `int(x)`, `float(x)`,
`str(x)` (any value to text). **Random:** `rand() rand_int(n) rand_range(lo, hi) rand_float(lo, hi)`
plus `v.choice()` / `v.shuffle()` on vectors. **Encoding:** `base64_encode/decode`,
`hex_encode/decode`, `utf8_bytes`, `utf8_from_bytes`. The math, random and encoding
names can be shadowed by your own functions or host functions; `int float str print typeof` cannot.

**`str`** (lengths and indexes count characters; nothing mutates a string):

| method                                                         | result                                      |
| -------------------------------------------------------------- | ------------------------------------------- |
| `len()` `is_empty()`                                           | `int` / `bool`                              |
| `to_upper()` `to_lower()` `trim()` `trim_start()` `trim_end()` | `str`                                       |
| `contains(s)` `starts_with(s)` `ends_with(s)`                  | `bool`                                      |
| `find(s)`                                                      | `option<int>` (character index)             |
| `replace(from, to)`                                            | `str` (every match)                         |
| `split(sep)` `chars()`                                         | `vec<str>`                                  |
| `slice(start, end)`                                            | `str` (indexes are clamped, never an error) |
| `repeat(n)`                                                    | `str`                                       |
| `to_int()` `to_float()`                                        | `option<int>` / `option<float>`             |
| `find_pat(p)` `match_pat(p)` `captures(p)` `matches(p)`         | Lua-style patterns (see the book)            |

**`vec<T>`:**

| method                                   | result                                          |
| ---------------------------------------- | ----------------------------------------------- |
| `len()` `is_empty()`                     | `int` / `bool`                                  |
| `push(x)` `insert(i, x)` `extend(other)` | change the vec                                  |
| `pop()` `remove(i)`                      | `option<T>` / `T`                               |
| `reverse()` `sort()` `clear()`           | change the vec (`sort` needs int, float or str) |
| `contains(x)` `index_of(x)`              | `bool` / `option<int>`                          |
| `first()` `last()` `get(i)`              | `option<T>`                                     |
| `slice(start, end)`                      | `vec<T>` (clamped)                              |
| `join(sep)`                              | `str`                                           |
| `choice()` `shuffle()`                   | random element (`option<T>`) / reorder in place |
| `map(f)` `filter(f)` `fold(init, f)`     | higher-order helpers, chainable (same as the    |
| `sort_by(f)`                             | free `map(v, f)` / `filter(v, f)` / ... forms)   |

**`json`:** `len keys values has get remove push is_null as_int as_float as_str
as_bool as_vec` (see above). Methods that change a value need a `let` variable
(not a `const`).

Everything that can grow a string or a collection is checked against the
[limits](#limits-and-safety) before it allocates.

## Limits and safety

Every `Engine` runs scripts under [`Limits`](src/limits.rs), so a bad script
becomes a normal error instead of a hang, a crash or a memory blow-up:

```rust
use ntek::{Engine, Limits};

let mut engine = Engine::new();
engine.set_limits(Limits::untrusted());          // or Limits::default() / ::unlimited()
engine.set_limits(Limits { max_steps: Some(100_000), ..Limits::default() });
```

| limit                                                                  | default    | `untrusted()` |
| ---------------------------------------------------------------------- | ---------- | ------------- |
| `max_steps` (statements + expressions + loop iterations)               | 10 000 000 | 1 000 000     |
| `max_duration` (wall clock, per `run` / `call_fn`)                     | none       | 1 s           |
| `max_call_depth`                                                       | 128        | 64            |
| `max_string_len` (any string a script builds)                          | 16 MiB     | 256 KiB       |
| `max_collection_len` (vec items, json keys)                            | 1 000 000  | 10 000        |
| `max_value_depth` (arrays/objects inside each other)                   | 64         | 32            |
| `max_output_bytes` (total `print`)                                     | 16 MiB     | 64 KiB        |
| `max_source_len`                                                       | 4 MiB      | 256 KiB       |
| `max_nesting` (parentheses, blocks, long operator / `.` / call chains) | 200        | 100           |
| `max_threads` (concurrent spawned tasks per run)                        | 16         | 4             |
| `max_alloc_bytes` (cumulative bytes of values created or copied)        | 1 GiB      | 32 MiB        |
| `max_closure_depth` (closures capturing closures)                       | 512        | 64            |

Exceeding the step, time or allocation budget, or a host abort, is fatal:
`try` does not catch it.

CLI: `ntek run --untrusted script.ntek`, `--max-steps N`, `--timeout-ms N`,
`--unlimited`.

Also hardened: JSON text is parsed with a depth limit and never panics on
malformed input; the lexer, parser, checker, interpreter and language server
are fuzzed (`tests/fuzz.rs`) to make sure arbitrary input produces errors,
not panics.

**Not covered:**

- `max_alloc_bytes` is an estimate: allocator overhead, the AST and host
  allocations are not counted. For hard guarantees on untrusted code also run
  it in a separate process with OS limits.
- Two tasks that `join()` each other are only broken by `max_duration` or a
  host abort.
- Host functions you register are trusted: a panic or a long-running call in
  one is not stopped by these limits.
- Scripts use the native stack (deep recursion, nested source). Run them on a
  thread with at least `ntek::limits::RECOMMENDED_STACK_BYTES` (64 MiB of
  address space, committed lazily). The `ntek` and `ntek-lsp` binaries and the
  tests already do; Windows gives a main thread only 1 MiB.

## Language behaviour implemented

- Static types, checked before anything runs. The only implicit conversion is
  `int -> float` (not inside generics). A `json` slot accepts any value.
- `let` / `const`, block scopes with shadowing (including same-scope
  `let` rebinding, Rust-style), `if` / `else if` / `else`,
  `if let` with `some` / `ok` / `err` / `none`, `while`, ternary,
  short-circuit `&&` / `||`.
- `enum` declarations, `match` (statement and expression) with exhaustiveness
  checking, and `import`.
- Loops (loop variables are immutable): `for i in a..b` / `a..=b`,
  `for x in vec_or_json_array`, `for i, x in vec` (index, element) and
  `for key, value in json_object`. Collections are iterated as a snapshot.
- Functions with typed parameters, default arguments (evaluated at call time),
  forward references, recursion (depth limit 128), return-path checking,
  and implicit returns (a body's last expression, including a final
  `if`/`match`, is the return value).
- `json Name = {..};` schemas, object literals checked against them
  (including struct update `{ x: 10, ..p }`), methods declared as
  `fn Point::len(p: Point)` and called `p.len()`, dynamic `json` objects
  (new fields may be added by assignment).
- `vec<T>` with indexing, `push`, `len`; `option<T>` / `result<T, E>` values
  (`some(..)`/`ok(..)`/`err(..)` constructors, `unwrap_or(fallback)`; `null`
  becomes `none` where an `option<T>` is expected), `?` propagation and the
  `try` expression.
- `defer name(args)`: capture a call as data (`Value::Deferred`) for the host
  to run later. `@global` values persist on the engine across runs; `@js`
  declarations render JavaScript for the host.
- Structured threads: `spawn(closure)` returns `task<T>`; `task.join()` waits
  and gives `result<T, str>`; `sleep_ms(ms)` (also `thread::spawn` /
  `thread::sleep_ms`). Captures are copies, so tasks share no mutable data
  except `@global`.
- Qualified module namespaces: `import m;` then `m::f()`, `m::Type`,
  `m::Enum::Variant`; selective `import m::{f, X};`.
- Built-ins: `print("{} {}", a, b)` and `format(..)` (placeholders checked at compile time), `typeof(x)`, `int(x)`, `float(x)`, and the type names
  `int` / `float` / `bool` / `str` as values (`typeof(x) == int`).
- Runtime errors (never panics): division by zero, integer overflow, index out
  of range, missing json field, call-stack overflow.

## Design decisions you may want to revisit

- **Values are copied** on assignment and when passed to functions (no
  aliasing). Simple, but indexing/reading clones containers; see `src/value.rs`.
- `fn`, `json` and `enum` declarations are only allowed at the top level (the
  parser accepts them nested; the checker rejects them).
- `compile()` reports the first error; `check_all()` (the CLI `check` and the
  LSP) collects one error per broken top-level declaration instead.
- `main()` is not called automatically; the example calls it explicitly.
- A top-level `return expr;` becomes the script's result (`Engine::run`).
- `Engine::call_fn` re-initialises top-level `let`/`const` declarations, then
  calls the function; other top-level statements are not re-run.

## Roadmap

1. [x] Lexer, parser (spec §2, §16)
2. [x] Type checker, interpreter, builtins, host bridge
3. [x] Collect multiple diagnostics instead of failing on the first (`check_all`; the LSP shows all)
4. [x] Execution limits (step budget / timeout / size limits) for untrusted scripts
5. [x] Closures/lambdas, `break` / `continue`, `for` over ranges and collections
6. [x] `some(..)` / `ok(..)` / `err(..)` constructors; `decode<T>` casts json into a typed schema
7. [x] Host-defined types and objects
8. [x] Host -> script callbacks between runs (`Engine::call_value`)
9. [x] Re-entrant callbacks (`register_callback_fn` + `HostCtx::call`)
10. [ ] Shared (reference) semantics for `vec` / objects (copy-on-write is also the main
       remaining performance lever; see `docs/lua-comparison.md`)
11. [x] Formatter (in the LSP)
12. [ ] REPL; `serde_json` interop behind a feature flag
13. [ ] Networking / crypto host libraries behind Cargo features

## Spec notes

- `typeof(age) == int` uses a type name as an _expression_; ntek models this
  with a `type` descriptor value (`Type::Descriptor`).
- `json` is both a declaration keyword (`json Person = {..};`) and a type
  (`let d: json = ..`); the parser disambiguates by lookahead (spec §20).
- Trailing commas are accepted only where the EBNF allows them (object
  literals and `json` declarations).
- `vec<int>= []` works: the parser splits `>=` after a generic.
- `decode` and `deserialize` are the only names followed by `<Type>`; they are
  reserved (as are `serialize`, `serialize_pretty`, `print`, `typeof`, `int`,
  `float`, `json_parse`).
- Printing a vector or object shows JSON (`{"a": 1}`), not a debug format.

## Build

```sh
cargo test
cargo run -- check examples/spec_example.ntek
cargo run --example embed
```

Requires Rust 1.85+ (edition 2024).
