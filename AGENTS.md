# Notes for agents working on ntek

## When you implement or refactor something

Keep the three descriptions of the language in sync in the same change:

1. **The code** (`src/`, `crates/`).
2. **The book** (`book/src/`) when the change is user-visible: new
   syntax, builtins, methods, CLI flags, host API, or changed
   behavior. Update the affected chapter in `book/src/`, and add or
   split a page when a chapter would pass ~300 lines. Keep
   `book/src/SUMMARY.md` in sync, verify every code example by
   actually running it, and run `mdbook build book` at the end.
3. **The tree-sitter grammar** (`tree-sitter-ntek/`) when the token
   stream or syntax changes: `grammar.js`, `queries/highlights.scm`
   (and friends), plus a corpus case in `test/corpus/`. Regenerate
   with `tree-sitter generate` and run `tree-sitter test`. The
   editor copies under `generate/` are rebuilt with
   `ntek run generate.ntek` from that directory.

The spec (`docs/language-specification.md`) follows the same rule:
a feature change updates it in the same change (see `TODO.md`).

## Before calling work done

- `cargo test` passes (the test suite includes the fuzz/hardening
  tests; new behavior gets a test).
- No panics for bad input: errors are structured `ntek::Error`s.
- The interpreter core stays dependency-free; optional features go
  behind Cargo features.

## Layout reminders

- `src/` is the language crate (`ntek`), `crates/ntek-derive` the
  proc-macro crate, `crates/ntek-lsp` the language server.
- `tree-sitter-ntek/` is a submodule with its own git history.
- The book is an mdBook rooted at `book/` (`book.toml` there,
  sources in `book/src/`).
