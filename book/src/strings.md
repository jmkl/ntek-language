# Strings

Text is a `str`. Join two strings with `+`. Strings never change in
place — methods give back a new string.

```ntek
let who: str = "world";
let msg: str = "Hello " + who;

print(msg);
print("len={} upper={}", msg.len(), "hi".to_upper());
```

Prints `Hello world` and `len=11 upper=HI`.

Lengths and indexes count characters, not bytes.

Useful string methods: `len`, `is_empty`, `to_upper`, `to_lower`,
`trim` (cut spaces at the edges), `trim_start`, `trim_end`,
`contains`, `starts_with`, `ends_with`, `find` (where a piece starts,
or “nothing”), `replace`, `split`, `chars`, `slice`, `repeat`,
`to_int`, `to_float`.

`slice(start, end)` clamps its indexes instead of erroring, and
`to_int()` / `to_float()` give an `option` because the text may not
be a number.

## Filling in values

Backtick templates and `print`/`format` placeholders are described in
Formatting text:

```ntek
let n: int = 3;
print(`n is ${n}, double is ${n * 2}`);
```

## Simple pattern matching

These are not regular expressions — just small Lua-style patterns.
`%d` is a digit, `+` after something means “one or more”, `(...)`
grabs a piece. The four helpers are:

- `find_pat(p)` — where the first match starts (or nothing)
- `match_pat(p)` — the matched text (or nothing)
- `captures(p)` — the grabbed pieces as a list of strings
- `matches(p)` — true or false

```ntek
let date: str = "2026-12-16";
let parts: vec<str> = date.captures("(%d+)-(%d+)-(%d+)");

print("year={} month={} day={}", parts[0], parts[1], parts[2]);
print("has digits: {}", date.matches("%d"));
```

Prints `year=2026 month=12 day=16` and `has digits: true`.

Pattern matching is step-capped, so a hostile pattern cannot hang the
interpreter.
