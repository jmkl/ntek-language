# Threads: `spawn`, `join`, `sleep_ms`

`spawn(closure)` runs a small function on a new thread and hands back
a `task<T>` handle, where `T` is what the closure returns:

```ntek
let t = spawn(|| 21 * 2);
print("{}", t.join());
```

`join()` waits for the thread to finish and returns its result as
`result<T, str>`: `ok(value)` on success, `err(message)` if the task
failed.

```ntek
let t = spawn(|| { let x: int = 1 / 0; return x; });

match t.join() {
    ok(v) => print("got {}", v),
    err(e) => print("failed: {e}"),
}
```

Prints `failed: division by zero` (the exact message from the runtime
error). `thread::spawn` and `thread::sleep_ms` are the same things
spelled with the built-in `thread` module.

## Running in parallel

Spawn every task first, join afterwards. Each `spawn` starts its
thread immediately, so the work overlaps:

```ntek
fn slow(n: int): int { sleep_ms(200); return n; }

fn value(t: task<int>): int {
    if let ok(v) = t.join() {
        return v;
    }
    return -1;
}

let a = spawn(|| slow(1));
let b = spawn(|| slow(2));
let c = spawn(|| slow(3));

print("{} {} {}", value(a), value(b), value(c));
```

This takes about 200 ms, not 600. Results stay in order because each
one is read through its own handle.

## The rules

- **Captures are copies.** A closure captures its variables by value
  when it is created, so a task shares no mutable data with its
  parent: `v.push(4)` inside the task never changes the outer `v`.
  Nothing can race.
- **Tasks never outlive the run.** A task you never join is joined
  automatically when the script (or the task that spawned it)
  finishes. If such a task failed, the run fails with an error
  naming where it was spawned.
- **One budget for all.** Every task shares the run's step count,
  time limit and output limit, and the number of tasks running at
  once is capped (`Limits::max_threads`, 16 by default). Spawning
  past the cap is a runtime error.
- **`@global` is the one shared thing.** A task starts from a copy of
  the globals, and its `@global` changes are written back when it
  finishes; `join()` refreshes the parent's copy. Two sibling tasks
  writing the same global race on who finishes last.
- Host functions run on worker threads too, so they should be
  thread-safe.

## Sleeping

`sleep_ms(ms)` (or `thread::sleep_ms(ms)`) pauses the current thread
for that many milliseconds; negative numbers sleep zero. It sleeps in
short slices, so a host cancel or the time limit stops it promptly
instead of waiting out the full sleep:

```ntek
print("waiting...");
sleep_ms(500);
print("done");
```
