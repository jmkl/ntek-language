# Variables and types

`let` makes a variable you can change later. `const` makes one you
cannot. Give the type after the name when you want to be explicit —
you can also leave the type out and let ntek guess it.

```ntek
let name: str = "Ada";
let age = 36;
const MAX_SCORE: int = 100;

age += 1;

print("{name} is {age}, max is {MAX_SCORE}");
```

Prints `Ada is 37, max is 100`.

Shortcuts for changing a number: `+=`, `-=`, `*=`, `/=`. For
example `x += 5` means `x = x + 5`.

## Reusing a name (shadowing)

A new `let` can reuse an existing name, even in the same block. The
newest declaration wins from that line on, with its own type and
mutability — handy for transforming data step by step:

```ntek
let data: vec<int> = [0, 1, 2, 3];
let data: vec<str> = map(data, |x| format("number{}", x));
print(data);
```

Prints `["number0", "number1", "number2", "number3"]`.

It is a *new variable*, not an assignment: an older value that
something already captured stays as it was.

```ntek
let n = 1;
let f = || n;
let n = 2;
print("{} {}", f(), n);
```

Prints `1 2` — the closure kept the `n` from when it was made.
Assignments after a `let` go to the newest one.

Inside `{...}` in a string, ntek fills in the variable's value — see
the Strings chapter for more on that.

## Globals that live across runs

A plain `let` starts over every time the script runs. When a value
must survive — a toggle flipped by key presses, a counter kept
between calls — declare it with `@global`:

```ntek
@global SHOW: bool = false;

fn flip(): bool {
    SHOW = !SHOW;
    return SHOW;
}

print("{}", flip());
print("{}", flip());
```

Prints `true`, then `false`. The value is stored on the engine, so
it also survives when the host program calls `flip()` again later —
the initializer runs only the very first time. `@global` names must
be UPPERCASE, like Rust constants, and `@global` only works at the
top level of a script. It is always changeable; there is no
`@global const`.

## JavaScript snippets with @js

Sometimes the surrounding program is JavaScript — a Photoshop
plugin, say — and ntek needs to hand it code. `@js` declares a
JavaScript function right inside the ntek script. The body between
`{` and `}@` is raw JavaScript: ntek does not look inside it, so
backticks, quotes and `${...}` there are all yours. The parameters
are typed, and calls are checked like other functions:

```ntek
@js toggleLayer(value: bool) {
  if (value) {
    console.log(value);
  }
}@

print("{}", serialize(toggleLayer(true)));
```

Prints:

```js
async function toggleLayer(value) {
if (typeof value !== "boolean") throw new Error("toggleLayer: value must be bool");
  if (value) {
    console.log(value);
  }
}
await toggleLayer(true);
```

Calling `toggleLayer(true)` in ntek does not run JavaScript. It
binds the arguments and makes a `js` value; `serialize` turns that
value into the code above, ready to send to wherever JavaScript
actually runs. The guard line comes from the declared types.
`serialize(toggleLayer)` on the bare name prints just the function
definition. The body may not contain the closing `}@`.
