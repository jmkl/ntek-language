# ntek vs Lua: feature comparison and benchmarks

Lua is the closest peer to ntek: a small, embeddable scripting
language meant to be driven by a host program. This compares the two
as they are installed on this machine.

**Setup**

| | ntek | Lua |
| --- | --- | --- |
| Version | 0.0.5 (this repo, release build) | 5.1.5 (PUC-Rio) |
| Machine | Windows, Intel i7-9700KF | same |
| Benchmarking | internal `now_ms()` (wall clock) | internal `os.clock()` (CPU time) |
| Scripts | `bench.ntek` with `--unlimited` | `bench.lua` |

The same workloads with the same input sizes run in both. ntek is run
with `--unlimited` because its step budget (10M steps) is a safety
feature with no Lua equivalent and would abort the benchmarks. Each
number is the median of three runs (startup: average of ten); runs
varied by a few percent, more on the smallest timings.

## Benchmarks

| Benchmark | What it does | ntek | Lua 5.1 | ntek / Lua |
| --- | --- | ---: | ---: | ---: |
| `loop_sum_1M` | sum `i % 7` over 1,000,000 loop iterations | 240 ms | 12 ms | 20× slower |
| `fib_27` | recursive `fib(27)` (~830k calls) | 332 ms | 21 ms | 15.8× slower |
| `pattern_100k` | 100k anchored Lua-style pattern captures on `"2026-12-16"` | 129 ms | 26 ms | 5× slower |
| `strbuild_20k` | append `"x"` 20,000 times | 13 ms | 71 ms | **5.5× faster** |
| `sort_10k` | build 10k ints, sort | 4 ms | 3 ms | 1.3× slower |
| `object_10k` | build 10k JSON objects, sum a field | 24 ms | 13 ms | 1.8× slower |
| startup | run an empty script | 9 ms | 9.7 ms | comparable |

Reading the numbers:

- **Compute-bound code is 5-24x slower.** ntek is a tree-walking
  interpreter over owned `Value`s; Lua 5.1 is a register-based bytecode
  VM. Function calls are where it hurts most (`fib`): every call builds
  a frame, binds parameters by name and copies arguments.
- **Builtin-backed work is much closer** (`sort`, object building,
  pattern matching): there the time goes into Rust code on both sides,
  and only the per-item dispatch overhead differs.
- **String building and startup are equal or better.** Rust `String`
  appends beat Lua 5.1's interned-string concatenation, and ntek starts
  as fast as Lua.
- Practical takeaway: for ntek's intended use (configuration, glue,
  file chores, host-driven menus) the difference is irrelevant; for
  heavy numeric loops it matters.

## IO benchmarks

The same file operations through each language's own stdlib
(`read_file`/`write_file`/`read_lines` vs `io.open`/`io.lines`),
5 MB text file, OS file cache warm for both:

| Benchmark | ntek | Lua 5.1 | ntek / Lua |
| --- | ---: | ---: | ---: |
| write 5 MB | 5 ms | 20 ms | **4× faster** |
| read 5 MB × 20 | 31 ms | 300 ms | **9.7× faster** |
| read_lines (small file) × 2000 | 72 ms | 88 ms | **1.2× faster** |

This is ntek's home turf: the IO host functions are thin wrappers over
Rust's `std::fs` (and the per-call overhead is small), while Lua 5.1's
C stdio spends more time per call. For file chores, batch scripts and
host-driven config loading, ntek is the faster of the two.

## Improving the gap

Optimizations landed while writing this report (all tests pass):

| Change | Effect |
| --- | --- |
| One coercion lookup per expression (was five hash-set probes) | small |
| Batched step counter (atomic per node -> per 1024 steps) | small |
| Flat `Vec` scopes instead of a `HashMap` per scope | loop 887 -> 606 ms |
| Recycled scope allocations between loop iterations / calls | loop 606 -> 553 ms |
| **mimalloc as the CLI's global allocator** (`mimalloc` feature) | loop 553 -> 290 ms, `fib` 2606 -> 428 ms |
| FxHash for hot maps (`fast-hash` feature) | `fib` 428 -> 407 ms |
| **rayon** for `copy_dir` file copies and large `vec.sort()` (`parallel` feature) | copy_dir 700 -> 374 ms, sort 1M ints 185 -> 95 ms |
| Variable resolution fast path (one env lookup, no `String` per read), direct fn lookup, `String::with_capacity` concatenation | loop 290 -> 240 ms, `fib` 413 -> 332 ms, `strbuild` 19 -> 13 ms |

Together: `loop_sum_1M` 887 -> 240 ms (3.7x), `fib_27` 2755 -> 332
(8.3x), `pattern_100k` 403 -> 129, `object_10k` 53 -> 24,
`strbuild_20k` 39 -> 13, `sort_10k` 10 -> 4.

The allocator was by far the biggest single win: the interpreter
allocates a scope per loop iteration and a value per clone, and the
Windows heap is slow at that pattern. mimalloc is on by default in the
CLI and can be disabled with `--no-default-features`.

A small-string (`CompactString`) variant of `Value::Str` was also
tried and measured byte-for-byte identical (even on a string-heavy
benchmark building and joining 200k short strings), so it was
reverted: no dependency without a proven gain.

Where the remaining cost is, in rough order of value:

1. **String-keyed variable lookups.** Identifiers are `String`s hashed
   and compared on every read/write. Interning names to integer symbols
   at parse time would turn every lookup into an index compare.
2. **Value clones on reads and arguments.** Every variable read clones
   its value (deep for containers) and every argument is copied.
   Copy-on-write containers (`Arc` + make-mut-on-write) or a
   borrow-based eval would cut this to a refcount bump.
3. **Call frames.** Per call: `enter_frame`, parameter binding by name,
   `fn_rets` push of a cloned `Type`, depth bookkeeping.

Each is a 1.2-3x class improvement on its own. Matching a bytecode VM
is not realistic without eventually compiling to bytecode, but 3-10x
total from here is plausible, which would put ntek within ~5-15x of Lua
on typical code and at parity on builtin-heavy work.

Caveat on measurement: on this machine, longer scripts showed a
one-time warm-up artifact (the second heavy loop in a run could take
4-5x its steady-state time). The table uses medians of repeated runs;
single micro-benchmarks are less reliable.

## Feature comparison

| Area | ntek | Lua 5.1 |
| --- | --- | --- |
| Typing | static, checked before run; annotations optional with inference | dynamic, no type checking |
| Number types | `int` (i64) and `float` (f64) | one `number` (double) |
| Core data model | JSON: `json` objects/arrays, `vec<T>`, tuples, named schemas | tables for everything (array + map + object) |
| String data | UTF-8 text, char-based indexes | byte strings |
| Multiline strings | backtick templates with `${expr}` | `[[ long strings ]]` |
| String patterns | Lua-style (`%d`, `[...]`, captures) | Lua-style (the original) |
| JSON support | first-class type, `serialize`/`json_parse`/`decode<T>` | none built in |
| Functions | `fn`, default args, named args, forward refs, implicit returns | first-class functions, varargs `...`, multiple returns |
| Closures | yes (capture by value snapshot) | yes (lexical, by reference) |
| Higher-order helpers | `map`/`filter`/`fold`/`sort_by`, as functions and methods | manual loops (`table`/`ipairs`) |
| Control flow | `if`/`else`, `if let`, `while`, `for` range & collections, `break`/`continue` | `if`/`elseif`, `while`, `repeat`, numeric & generic `for`, `break` (no `continue`/`goto` in 5.1) |
| Pattern matching | `match` with exhaustiveness, enums, alternatives, literals | none |
| Enums | yes (unit variants) | none |
| Error handling | `option<T>`, `result<T, E>`, `?`, `try`, structured runtime errors | `error`, `pcall`/`xpcall`, nil conventions |
| Modules | `import` with per-file namespaces, selective imports, global library dir | `require` with `package.path` |
| Classes / OOP | none (schemas + enums only) | via metatables (`__index`), not built in |
| Operator overloading | no | yes (metamethods) |
| Coroutines / generators | no | yes (`coroutine.create/resume/yield`) |
| Threads | structured `spawn`/`task.join` (OS threads) | none built in |
| Metatables | no | yes (the core of Lua's extensibility) |
| Embedding API | Rust: `Engine`, typed host fns, host types, IO/terminal libraries | C API (the classic), very mature |
| Sandboxing | `Limits` (steps, time, size, call depth, threads), abort handle, untrusted profile | none built in (you bound it yourself) |
| Editor tooling | LSP, tree-sitter grammar, formatter | none in the core distribution |
| Doc comments | `///` shown by the language server | none in the language |
| JS interop | `@js` declarations rendering JavaScript for a host | none |

Summary: ntek trades Lua's speed and ubiquity for static types, JSON as
the data model, exhaustive matching, structured concurrency and
built-in safety limits. Lua stays the faster, more flexible,
metaprogramming-capable choice; ntek is the more predictable,
better-tooled glue language.
