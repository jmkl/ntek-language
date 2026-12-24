# Terminal UIs

Real-time keys (no Enter press) need raw terminal mode, provided by
the `terminal` host library. It is part of the standard `ntek` build
(the `terminal` Cargo feature, on by default), so scripts run with
the normal CLI can use it:

```ntek
term_enter();
// ... draw and read keys ...
term_leave();
```

Functions:

- `term_enter()` / `term_leave()` — raw mode, alternate screen,
  cursor hidden/shown
- `term_clear()` — clear the screen
- `term_at(x, y, text)` — draw text at a position
- `term_size()` → `result<vec<int>, str>` as `[cols, rows]`
- `key_in(ms)` → `option<str>` — wait up to `ms` milliseconds for a
  key: `"w"`, `"up"`, `"enter"`, `"ctrl-c"`, or `none` on timeout
- `menu(title, items)` → `option<str>` and
  `menu_multi(title, items)` → `option<vec<str>>` — ready-made select
  menus: arrows/j/k move, SPACE toggles (multi), Enter confirms, and
  q/Esc/ctrl-c cancels to `none`. A list longer than the screen
  scrolls with the selection (the hint then shows `position/total`).

Always call `term_leave()` on every exit path.

Runnable examples: `examples/menu.ntek` (menus),
`examples/snake.ntek` (real-time Snake), `examples/doom_tui.ntek`
(a raycast maze in block characters), `examples/life.ntek` (Conway's
Game of Life), `examples/donut.ntek` (the rotating 3D donut). Games
loop forever by design, so they carry `--unlimited` on their shebang
line; ntek reads that line itself, so it works through the Windows
file association too, not just Unix.

If you embed ntek yourself, the functions come from
`register_terminal_fns(&mut engine)` with the `terminal` feature.
