# Changes since specification v0.2

`language-specification-v0_2.md` is the original design. The implementation
has moved on; where the two disagree, this file and the README win.

## Changed rules

| v0.2 | now |
|------|-----|
| §3.3 type annotations are mandatory for variables | optional: `let x = 50;` infers `int`. Parameters and `json` schema fields still need types |
| §9 `for` only iterates numeric ranges | also `for x in vec`, `for i, x in vec`, `for key, value in json` |
| §8 strings: `"..."`, `'...'`, `` `...` `` | unchanged; backtick strings are raw and multi-line |
| §11.1 `print("% %", a, b)` | Rust-style `print("{} {x}", a)`; `format(..)` returns the string; `print(x)` prints a value as is |
| `json` declarations only | `json` is also a dynamic type with `null`, string keys, indexing, methods, `json_parse`, `serialize`, `serialize_pretty` |
| no conversion between json and typed values | `decode<T>(json)` and `deserialize<T>(text)` return `result<T, str>` |
| `option<T>` only from host functions | `null` is `none` and a plain `T` is accepted (as `some`) wherever an `option<T>` is expected |

## Added

- `enum` and `match` with patterns and exhaustiveness checking.
- `import a::b;` modules (flat namespace, declarations only).

- `Limits`: step, time, call-depth, string, collection, nesting, output and
  source-size limits (README, "Limits and safety").
- Standard library: string, vec and json methods, and `abs min max floor ceil
  round sqrt pow str` (README, "Standard library").
- Editor support: `ntek-lsp` and a tree-sitter grammar.

## Still as in v0.2

Static typing with a single implicit conversion (`int` to `float`), block
scoping, functions with default arguments, no automatic call of `main`, copy
semantics for values.
