# Limits and safety

Every `Engine` runs scripts under `Limits`, so a bad script becomes a
normal error instead of a hang, a crash or a memory blow-up:

```rust
use ntek::{Engine, Limits};

let mut engine = Engine::new();
engine.set_limits(Limits::untrusted());   // or ::default() / ::unlimited()
engine.set_limits(Limits { max_steps: Some(100_000), ..Limits::default() });
```

| Limit | Default | `untrusted()` |
| --- | --- | --- |
| `max_steps` (statements, expressions, loop iterations) | 10 000 000 | 1 000 000 |
| `max_duration` (wall clock per run) | none | 1 s |
| `max_call_depth` | 128 | 64 |
| `max_string_len` | 16 MiB | 256 KiB |
| `max_collection_len` (vec items, json keys) | 1 000 000 | 10 000 |
| `max_value_depth` | 64 | 32 |
| `max_output_bytes` (total print) | 16 MiB | 64 KiB |
| `max_source_len` | 4 MiB | 256 KiB |
| `max_nesting` (parens, blocks, operator chains) | 200 | 100 |
| `max_threads` (concurrent spawned tasks) | 16 | 4 |

`Limits::unlimited()` drops the step/time/size budgets (stack-protecting
limits stay). The CLI exposes the same knobs as flags (see Running
scripts and the CLI).

The step count is enforced in batches of 1024 steps per thread, so a
script can overshoot `max_steps` by up to ~1000 steps (per thread)
before it is stopped. Time and abort checks happen at the same
cadence.

Cancellation: `engine.abort_handle()` gives a shareable token;
`abort()` makes running evaluations fail at their next tick with
“cancelled by host” (sticky until `reset()`). A host function blocked
in its own work is not interrupted mid-call; `sleep_ms` is interrupted
promptly.

## What limits do not cover

- There is no global memory cap, only per-value limits. For hard
  guarantees on untrusted code, run it in a separate process with OS
  limits too.
- Host functions are trusted: their panics or long work are not
  stopped.
- Scripts use the native stack. Run them on a thread with at least
  `ntek::limits::RECOMMENDED_STACK_BYTES` (64 MiB of address space,
  committed lazily) for deep recursion; the `ntek` binary and tests
  already do. Windows gives the main thread only 1 MiB.
