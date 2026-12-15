# Arguments and commands

Everything typed after the script's name arrives in `args()` as a
list of strings:

```text
hello.ntek your mom
```

```ntek
let a: vec<str> = args();

if a.len() > 0 {
    print("hello {}", a[0]);
}
```

Run as above, this prints `hello your`.

Run another program with `exec([...])` — one list whose first item
is the program and the rest are its arguments. It returns a
`result<str, str>` holding the program's output (or `err(...)`
with its error text if it fails). `exec_with(argv, opts)` takes an
options object too: `{stdin: "text to feed it", cwd: "folder",
env: {NAME: "value"}}` — every field optional, unknown fields are
an error:

```ntek
fn show(): result<str, str> {
    let out: str = exec(["git", "--version"])?;
    return ok(out);
}

print(show());
```

A few more host helpers in the same drawer: `env(name)` →
`option<str>` (an environment variable, or nothing), `cwd()` →
`result<str, str>` (the current folder), `which(program)` →
`option<str>` (finds a program on PATH). For the terminal itself:
`eprint(text)` writes to the error stream, `read_line()` /
`read_stdin()` read input, `sleep_ms(n)` waits, and `now_ms()` is
the current time in milliseconds.

For bigger runnable examples, see `examples/snake.ntek` (a
real-time Snake using the optional terminal extra below) and
`examples/snake_turns.ntek` (the same game turn-based, steered with
`read_line()`, one move per line — no extra feature needed).

## Text-mode screens (optional extra)

Real-time keys (no Enter press) need raw terminal mode, which lives
in an optional extra that is off by default. Build the CLI with it:

```text
cargo build --release --features terminal --bin ntek
```

Then scripts can call `term_enter()` / `term_leave()` (raw mode,
alternate screen, cursor hidden/shown), `term_clear()`,
`term_at(x, y, text)` (draw text at a position), `term_size()`
(window size as `[cols, rows]`), and `key_in(ms)` (wait up to `ms`
milliseconds for a key, giving e.g. `"w"`, `"up"`, `"enter"`,
`"ctrl-c"`, or nothing), plus ready-made select menus:
`menu(title, items)` picks one item (`option<str>`), and
`menu_multi(title, items)` toggles many with SPACE and confirms
with Enter (`option<vec<str>>`); q/Esc cancels to `none`. Always
call `term_leave()` before exiting, on every path. Runnable
examples use this: `examples/menu.ntek` (single- and multi-select
menus), `examples/snake.ntek` (real-time Snake),
`examples/doom_tui.ntek` (a raycast maze drawn with block
characters), `examples/life.ntek` (Conway's Game of Life,
evolving full-screen in block characters), and
`examples/donut.ntek` (the classic rotating 3D donut). Games loop forever by design, so the example scripts
carry `--unlimited` on their shebang line
(`#!/usr/bin/env ntek --unlimited`) to raise the interpreter's
step limit — ntek reads that line itself, so it works through the
Windows file association too, not just Unix.
