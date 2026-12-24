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

`exec` waits for the program to finish before giving you its output.
To follow a long-running command (a build log, a downloader), use
`exec_lines(argv, on_line)`: the closure gets separate `out` and `err`
strings for each line as it arrives. The unused stream is empty, and
ANSI color escapes are kept. The result carries the exit status:

```ntek
match exec_lines(["cargo", "build", "--color", "always"], |out, err| {
    if out != "" { print(out); }
    if err != "" { eprint(err); }
}) {
    ok(code) => print("done ({})", code),
    err(e) => print("failed: {}", e),
}
```

To start a program *without* waiting for it (a tray app, a viewer),
use `exec_detached([...])`: it returns the process id, and the program
keeps running after your script ends. `kill_process("name.exe")`
stops running instances by image name (`ok(true)` if one was killed,
`ok(false)` if none was running):

```ntek
let pid: int = exec_detached(["notepad.exe"]).unwrap_or(-1);
sleep_ms(200);
kill_process("notepad.exe");
```

A few more host helpers in the same drawer: `env(name)` →
`option<str>` (an environment variable, or nothing), `cwd()` →
`result<str, str>` (the current folder), `which(program)` →
`option<str>` (finds a program on PATH). For I/O:
`eprint(text)` writes to the error stream, `read_line()` /
`read_stdin()` read input, `sleep_ms(n)` waits (a core builtin,
available even without the IO library), and `now_ms()` is the
current time in milliseconds.

For drawing on the screen and reading real-time keys, see Terminal
UIs. For a turn-based game example, `examples/snake_turns.ntek` is
steered with `read_line()` with no extra feature needed.
