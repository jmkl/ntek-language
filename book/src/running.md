# Running scripts and the CLI

A script is a text file ending in `.ntek`:

```text
ntek run hello.ntek
```

`run` type-checks the file first, then executes it. `check` does only
the first half and prints nothing on success:

```text
ntek check hello.ntek
```

Anything after the file name is a script argument, available through
`args()` (see Arguments):

```text
ntek run hello.ntek your mom
```

## Limits on the command line

The runner applies the language's execution limits (see Limits and
safety in the embedding section). Later options override earlier
ones:

```text
--untrusted       small budgets and a 1 second time limit
--unlimited       no step, time or size limits
--max-steps <n>   stop after n evaluation steps
--timeout-ms <n>  stop after n milliseconds
```

`ntek run --untrusted script.ntek` is the right choice for a script
you did not write. The same flags may sit on the shebang line, and
ntek honours them from the file itself:

```text
#!/usr/bin/env ntek --unlimited
```

## The built-in reference

```text
ntek help              every built-in and host function, with docs
ntek help functions    one category: functions | methods | io | term | all
ntek help --write      dump the reference to %APPDATA%/ntek/builtins.md
```

The same documentation feeds the editor's hover and completion, so
`ntek help` and the language server never disagree.

## Other commands

```text
ntek dump-hosts   print the IO host-function declarations as JSON
ntek associate    register the .ntek file association (Windows)
ntek --version    print the version
```

`associate` is what makes double-clicking a `.ntek` file run it on
Windows; see Start here.
