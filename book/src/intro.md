# Start here

ntek is a small scripting language. You write a text file ending in
`.ntek`, then run it:

```text
ntek run hello.ntek
```

A first program:

```ntek
print("Hello, ntek!");
```

That prints `Hello, ntek!` to the screen. Comments start with `//`
(or wrap between `/*` and `*/`) and every statement ends with `;`.

There are only a few basic types: `int`, `float`, `bool` (true/false),
`str` (text), `void` (nothing), `vec<...>` (a list), `option<...>`
(a value that might be missing), `result<...>` (success or error),
`task<...>` (a running thread), and `json` (flexible data). The other
chapters explain each one.

## Making a script executable

On Linux/macOS, put this as the very first line, then `chmod +x`:

```text
#!/usr/bin/env ntek
```

Limit flags can ride on the same line — `#!/usr/bin/env ntek
--unlimited` — and ntek reads them from the file itself, so the
same first line works on Windows too (see below).

On Windows there is no shebang execution. Run this once instead:

```text
ntek associate
```

After that, double-clicking a `.ntek` file (or typing `.\script.ntek`
in PowerShell, or bare `script` in cmd) runs it.
