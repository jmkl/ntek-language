# Formatting text

`print(...)` writes a line and `format(...)` returns the same text as
a `str` (`fmt` is a short alias). Both take a string literal with
placeholders:

```ntek
let name = "Ann";
let n = 5;

print("hello {name}");                // hello Ann
print("{} + {} = {}", 1, 2, 1 + 2);   // 1 + 2 = 3
print("{{literal braces}} and {n}");  // {literal braces} and 5

let s = format("{name} is {n}");
```

Rules:

- `{}` takes the next argument (any expression).
- `{name}` and `{user.address.city}` embed a variable or field path.
  Anything else (`{1 + 2}`, `{0}`, type characters like `{:?}`) is an
  error — put the expression in an argument instead. A padding or
  precision spec (`{:>5}`) is fine: see below.
- `{{` and `}}` are literal braces.
- Placeholders are checked when the script is compiled: unused or
  missing arguments are errors.
- `print(value)` with a single argument that is not a literal prints
  it unchanged, so text held in a variable is never re-interpreted.
- Vectors, objects and `null` print as JSON; strings print as-is.

## Padding and precision

Placeholders take a Rust-style `:spec` — alignment, fill, width,
sign and precision (no type characters like `x` or `?`):

```ntek
print("[{:>5}]", "ab");      // [   ab]    right
print("[{:<5}]", "ab");      // [ab   ]    left
print("[{:^5}]", "ab");      // [ ab  ]    centre
print("[{:05}]", 42);        // [00042]    zero-pad
print("[{:+}]", 5);          // [+5]       force the sign
print("[{:.2}]", 3.14159);   // [3.14]     float decimal places
print("[{:.3}]", "hello");   // [hel]      string: max characters
print("[{:*^8}]", "hi");     // [***hi***] custom fill
```

The spec is `[fill][align][sign][width][.precision]`:

- Alignment is `<` (left), `>` (right), `^` (centre). Default: left
  for strings, right for everything else.
- A leading `0` before the width zero-pads (`{:05}`); any other fill
  character must be followed by an alignment (`{:0>5}`, `{:*^8}`).
- Sign is `+` or `-` and applies to numbers only (`+` forces the
  sign on positives).
- Precision applies to floats (decimal places) and strings
  (truncate to that many characters); on any other type it is an
  error.
- Text at least as wide as `width` is emitted unchanged.
- A spec works on `{}` and on `{name}` / `{user.city}` alike, in
  `print`, `format`, and `fmt`.

Widths and precisions are bounded (100000); a malformed spec
(`{:x}`, `{:.}`, `{:999999999}`) is a compile error.

## Template strings

Backtick strings may span lines and interpolate any expression with
`${...}` right where the string is written:

```ntek
let data = 12;
let result = `
console.log(${data})
`;
```

Braces are otherwise literal text, so embedded JS/JSON needs no
escaping. No escapes are processed at all — a literal `${` cannot be
written directly, but `$${x}` is a literal `$` followed by the value
of `x`.

A backtick template cannot contain another backtick template inside
an interpolation; `format(`...`)` with a backtick template is
accepted and simply returns the template.

To put a string *value* into JSON text with correct quoting, use
`serialize(value)`:

```ntek
let id = 7;
let name = "Ann";
let body = `{"id": ${id}, "name": ${serialize(name)}}`;
// {"id": 7, "name": "Ann"}
```
