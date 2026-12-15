# Modules and your own library

Split a program across files with `import`. `import a::b;` loads
`a/b.ntek` (looked up next to your script first). Everything the
file declares — functions, types, constants — joins your program;
declaring the same name twice is an error, so there is never doubt
about where a name came from. In the editor, go-to-definition jumps
straight to the file that defines it.

For bits you reuse everywhere, keep a personal library in the
per-user folder:

- Windows: `%APPDATA%\ntek\`
- Linux/macOS: `~/.config/ntek/` (or `$XDG_CONFIG_HOME/ntek`)

Put `fancylib.ntek` there and any script, anywhere, can use it:

```ntek
import fancylib;

print(greet("Ada"));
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
