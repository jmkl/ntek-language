# Files

The `ntek` command-line runner (and other hosts that opt in)
provides file and system functions. They return
`result<..., str>`, so failures come back as `err(...)` instead of
crashing — handle them with `?` or `match` (see Errors).

```ntek
fn main2(): result<str, str> {
    write_file("notes.txt", "hello\n")?;
    let text: str = read_file("notes.txt")?;
    return ok(text);
}

print(main2());
```

This writes `notes.txt`, reads it back, and prints an `ok(...)`
holding `hello`.

The main ones:

- `read_file(path)` → `result<str, str>` — whole file as text
- `write_file(path, text)`, `append_file(path, text)` → `result<void, str>`
- `read_lines(path)` → `result<vec<str>, str>`
- `list_dir(path)` → `result<vec<str>, str>` (names, sorted)
- `file_exists(path)` → `bool`
- `make_dir(path)`, `remove_file(path)`, `remove_dir(path)`,
  `move_path(a, b)`, `copy_file(a, b)`, `copy_dir(a, b)`,
  `touch(path)` → `result<void, str>`
- `is_dir(path)` → `bool`
- `temp_dir()` / `temp_file()` → `result<str, str>` (fresh paths in
  the system temp folder)

String-only path helpers (no disk access): `path_join([parts])`
joins with `/`, `path_dirname(p)`, `path_basename(p)`, `path_ext(p)`
(the part after the last dot, or `""`), and `path_with_ext(p, ext)`
swaps the extension. And `glob(pattern)` finds files by pattern —
`*` and `?` match within one folder, `**` crosses folders — giving
back a sorted list like `["a.txt", "sub/c.txt"]`.

For dates: `now_iso()` is the current time as text like
`2026-12-16T12:34:56.789Z`, `format_iso(ms)` formats epoch
milliseconds the same way, and `parse_iso(text)` turns such a
string back into epoch milliseconds (`option<int>`, `none` when the
text is not a valid date).

For script arguments, environment, and running other programs, see
the next chapter.
