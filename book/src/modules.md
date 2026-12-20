# Modules and your own library

Split a program across files with `import`. `import a::b;` loads
`a/b.ntek` (looked up next to your script first) as a module named
`b`:

```ntek
import utils::strings;

print(strings::shout("hi"));
```

with `utils/strings.ntek` containing:

```ntek
fn shout(s: str): str {
    return s.to_upper() + "!";
}
```

Each file is its own namespace. You reach its functions, constants,
types and enum variants through the module name and `::`:

```ntek
import myutils;

myutils::do_task();                 // a function
let p: myutils::Point = { x: 1 };   // a type
let op = myutils::Op::Add;          // an enum variant
print("{}", myutils::BASE);         // a constant
```

## Inside a module

A module file refers to its own declarations plainly (`do_task()`,
`Point`, `Op::Add`) and to what it imported through those modules'
names. Imports are *not* re-exported: if `strings.ntek` imports
`math`, your script does not see `math` through it.

Two modules may declare the same name — `apps::photoshop` and
`apps::script` can both have a `blur_me()`; qualified calls keep them
apart. Declaring one name twice *within* one file is still an error.

## Bringing names in directly

`import myutils::{do_task, Point};` imports just those items into
your file's plain scope:

```ntek
import myutils::{do_task};

do_task();          // no prefix
```

The braces matter: `myutils::do_task` (no braces) is a *file path*,
`myutils/do_task.ntek`. Selective names last only in the file that
imported them, and may not collide with that file's own declarations
or another import.

## Your personal library

For bits you reuse everywhere, keep them in the per-user folder:

- Windows: `%APPDATA%\ntek\`
- Linux/macOS: `~/.config/ntek/` (or `$XDG_CONFIG_HOME/ntek`)

Put `fancylib.ntek` there and any script, anywhere, can use it:

```ntek
import fancylib;

print(fancylib::greet("Ada"));
```

with `fancylib.ntek` containing:

```ntek
fn greet(name: str): str {
    return "hi " + name;
}
```

(The `$NTEK_MODULE_DIR` environment variable overrides that folder.
Apps that embed ntek with their own loader, like QuickRestore, are
not affected by the global folder.)

In the editor, go-to-definition jumps to the file that defines an
imported name (member completion after `mod::` is still on the
way).
