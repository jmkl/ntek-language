# Host types and IO libraries

## Opaque host types

A host value is a Rust value handed to scripts without exposing its
internals. Declare the type name once, then pass values:

```rust
engine.register_host_type("Window");
engine.register_fn("open_window", |w: i64, h: i64| -> Window { ... });
```

In scripts it appears nominally in annotations (`let w: Window = ...`)
and compares by identity. Values cross the boundary with
`Value::host(name, rust_value)` (return) and `Value::downcast_host`
(receive). Cloning a host value is cheap: it is an `Arc` behind the
scenes, never deep-copied like vectors and objects.

## The IO library

The file, environment and process functions are a host library, not
part of the interpreter core:

```rust
use ntek::{register_io_fns, IoOptions};

register_io_fns(&mut engine, IoOptions {
    fs_root: None,        // optional sandbox root for file paths
    args: std::env::args().skip(2).collect(),
    allow_exit: true,
    allow_exec: true,
});
```

That registers `read_file`, `write_file`, `append_file`, `read_lines`,
`list_dir`, `file_exists`, `is_dir`, `make_dir`, `remove_file`,
`remove_dir`, `move_path`, `copy_file`, `copy_dir`, `file_info`,
`touch`, `temp_dir`, `temp_file`, `which`, `env`, `cwd`, `args`,
`read_stdin`, `read_line`, `eprint`, `now_ms`, the `path_*` helpers,
`glob`, `now_iso` / `format_iso` / `parse_iso`, and
`exit` / `exec` / `exec_with` when allowed. See Files.

`fs_root` confines file access to one directory; exit and exec are
opt-in so an embedding app decides what a script may do.

## Terminal functions

With the `terminal` feature:
`register_terminal_fns(&mut engine)` adds `term_*`, `key_in` and the
menu helpers (see Terminal UIs).
