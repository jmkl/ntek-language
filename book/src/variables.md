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

Inside `{...}` in a string, ntek fills in the variable's value — see
the Strings chapter for more on that.
