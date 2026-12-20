# Built-in reference

The reference for every built-in function and value method lives in
the binary itself:

```text
ntek help              everything, with documentation
ntek help functions    just the functions
ntek help methods      methods on str / vec / json
ntek help io           the IO host functions
ntek help term         the terminal host functions
ntek help all          same as no argument
ntek help --write      write it to %APPDATA%/ntek/builtins.md
```

The text comes from the same table the language server uses for
hover and completion, so the CLI reference and your editor always
agree. The host functions an embedding app registers are listed by
`ntek::Engine::host_signatures()`.
