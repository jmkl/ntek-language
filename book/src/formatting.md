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
  Anything else (`{1 + 2}`, `{0}`, `{:?}`) is an error — put the
  expression in an argument instead.
- `{{` and `}}` are literal braces.
- Placeholders are checked when the script is compiled: unused or
  missing arguments are errors.
- `print(value)` with a single argument that is not a literal prints
  it unchanged, so text held in a variable is never re-interpreted.
- Vectors, objects and `null` print as JSON; strings print as-is.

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
