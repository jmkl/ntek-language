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

## Escapes

Inside `"..."` / `'...'`: `\n` `\t` `\r` `\0` `\\` `\"` `\'`, plus
`\e` (ESC), `\xNN` (two hex digits) and `\uNNNN` (four hex digits).
Anything else is an error. Useful for terminal colour codes:

```ntek
const RESET = "\u001B[0m";
const RED = "\u001B[31m";
print(RED + "red" + RESET);       // same as "\e[31m" or "\x1b[31m"
```

Backtick templates process no escapes at all.

Useful string methods: `len`, `is_empty`, `to_upper`, `to_lower`,
`trim` (cut spaces at the edges), `trim_start`, `trim_end`,
`contains`, `starts_with`, `ends_with`, `find` (where a piece starts,
or “nothing”), `replace`, `split`, `chars`, `slice`, `repeat`,
`to_int`, `to_float`, and the one-character class checks
`is_digit`, `is_alphabet`, `is_alnum`, `is_whitespace`, `is_upper`,
`is_lower` (see below).

`slice(start, end)` clamps its indexes instead of erroring, and
`to_int()` / `to_float()` give an `option` because the text may not
be a number.

## One character at a time

`s[i]` is the i-th character as a string (indexes count characters,
like `len` and `slice`); out of range is an error. Strings are
immutable, so `s[i] = ..` is a type error — build new text with `+`.

For character checks there are single-character class methods:
`is_digit` (ASCII 0–9, the same range as the `%d` pattern class),
`is_alphabet`, `is_alnum`, `is_whitespace`, `is_upper`, `is_lower`.
All are Unicode-aware except `is_digit`, and all answer `false`
unless the string is exactly one character of the class:

```ntek
let word: str = "Gr0up 7";
let digits: str = "";
for i in 0..word.len() {
    let c: str = word[i];
    if c.is_digit() {
        digits += c;
    }
}
print(digits);                          // 07
```

`ord(c)` gives a character's Unicode code point; `chr(n)` goes back
and gives an `option`, because not every number is a character —
handy when you need code-point ranges or to build characters:

```ntek
print("A={} {}", ord('A'), chr(65));    // A=65 some(A)
```

The class methods plus `ord`/`chr` are the whole toolkit for
hand-written lexers and parsers.

## Filling in values

Backtick templates and `print`/`format` placeholders are described in
Formatting text:

```ntek
let n: int = 3;
print(`n is ${n}, double is ${n * 2}`);
```

## Encoding

- `base64_encode(text)` / `base64_decode(text)` (the latter a `result`)
- `hex_encode(text)` / `hex_decode(text)` (lowercase hex of UTF-8 bytes)
- `utf8_bytes(text)` → `vec<int>` of the UTF-8 bytes, and
  `utf8_from_bytes(bytes)` → `result<str, str>`

```ntek
print(base64_encode("hello"));     // aGVsbG8=
print(hex_encode("hi"));           // 6869
print(utf8_bytes("hé"));           // [104, 195, 169]
```

Decoding gives a `result`: invalid text comes back as `err(...)`
instead of crashing, and the decoded bytes must be valid UTF-8.

## Simple pattern matching

These are not regular expressions — just small Lua-style patterns.
The four helpers are:

- `find_pat(p)` — where the first match starts (or nothing)
- `match_pat(p)` — the matched text (or nothing)
- `captures(p)` — the grabbed pieces as a list of strings (the whole
  match when the pattern has no `(...)` groups, empty when nothing matches)
- `matches(p)` — true or false

```ntek
let date: str = "2026-12-16";
let parts: vec<str> = date.captures("(%d+)-(%d+)-(%d+)");

print("year={} month={} day={}", parts[0], parts[1], parts[2]);
print("has digits: {}", date.matches("%d"));
```

Prints `year=2026 month=12 day=16` and `has digits: true`.

### The pattern language

| Pattern | Matches |
| --- | --- |
| `.` | any character (newlines included) |
| `%a` `%d` `%l` `%u` `%w` `%p` `%s` `%c` `%x` `%z` | letter, digit, lowercase, uppercase, alphanumeric, punctuation, whitespace, control, hex digit, NUL |
| `%A` `%D` `%S` … | the uppercase code negates: `%D` is “not a digit” |
| `%%` `%.` `%(` … | `%` before a non-letter matches that character literally |
| `[abc]` `[a-z]` `[^"]` `[%d%s]` | character set: ranges, classes, `^` negation |
| `x*` `x+` `x-` `x?` | zero or more, one or more, zero or more (lazy), optional |
| `(...)` | a capture group (may nest) |
| `^` … `$` | anchor at the start / end of the matched string |

There is no alternation (`a|b`), no `{n,m}` repetition, no
backreferences and no balanced-match/frontier patterns (`%b`, `%f`).
A quantifier with nothing before it is a literal character. Matching
is step-capped, so a hostile pattern cannot hang the interpreter.

### Match and replace

`replace(from, to)` is literal, not a pattern. To replace what a
pattern matched, find it and splice:

```ntek
fn replace_first(text: str, pat: str, replacement: str): str {
    if let some(i) = text.find_pat(pat) {
        if let some(m) = text.match_pat(pat) {
            return text.slice(0, i) + replacement + text.slice(i + m.len(), text.len());
        }
    }
    return text;
}

let toml = "name = \"ntek\"\nversion = \"0.0.1\"\n";
print(replace_first(toml, "version%s*=%s*\"[^\"]+\"", "version = \"0.1.0\""));
```

Prints the file text with the version line bumped. `find_pat` gives the
start, `match_pat` the matched text, and `slice` uses character indexes,
so the pieces line up.

To read the current version instead of replacing it:

```ntek
let caps: vec<str> = toml.captures("version%s*=%s*\"([^\"]+)\"");
if caps.len() > 0 {
    print("current version: {}", caps[0]);
}
```
