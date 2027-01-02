//! Documentation text for ntek's built-in functions and value methods,
//! shared by the language server (hover / completion) and the `ntek help`
//! command. One table per family; entries are `(name, markdown)`.

pub const BUILTIN_FUNCTIONS: &[(&str, &str)] = &[
    (
        "print",
        "`print(\"text {x} {}\", value)` prints a line. `{x}` / `{user.name}` embed variables, `{}` takes the next argument, `{{` and `}}` are literal braces. `print(value)` prints any single value as is.",
    ),
    (
        "flush",
        "`flush()` flushes the output stream, so text written with `write(..)` (no newline) appears immediately instead of waiting for a newline or exit.",
    ),
    (
        "write",
        "`write(\"text {x} {}\", value)` writes a line. `{x}` / `{user.name}` embed variables, `{}` takes the next argument, `{{` and `}}` are literal braces. `write(value)` writes any single value as is.",
    ),
    (
        "format",
        "`format(\"text {x} {}\", value): str` builds a string like `print` but returns it.",
    ),
    ("fmt", "`fmt(...)` short alias of `format(...)`."),
    (
        "typeof",
        "`typeof(value)` the type of a value; compare it with `int`, `float`, `bool`, `str`.",
    ),
    (
        "int",
        "`int(number): int` converts a float to an int (truncates).",
    ),
    (
        "float",
        "`float(number): float` converts an int to a float.",
    ),
    ("serialize", "`serialize(value): str` compact JSON text."),
    (
        "serialize_pretty",
        "`serialize_pretty(value): str` indented JSON text.",
    ),
    (
        "json_parse",
        "`json_parse(text): result<json, str>` parses JSON text into a json value.",
    ),
    ("str", "`str(value): str` converts any value to text."),
    ("abs", "`abs(n)` absolute value (int stays int)."),
    ("min", "`min(a, b)` the smaller number."),
    ("max", "`max(a, b)` the larger number."),
    ("floor", "`floor(x): int`"),
    ("ceil", "`ceil(x): int`"),
    ("round", "`round(x): int` halves round away from zero."),
    ("sqrt", "`sqrt(x): float`"),
    ("pow", "`pow(base, exp): float`"),
    ("sin", "`sin(x): float`"),
    ("cos", "`cos(x): float`"),
    ("atan2", "`atan2(y, x): float` angle of (x, y) in radians."),
    ("rand", "`rand(): float` uniform in [0, 1)."),
    ("rand_int", "`rand_int(n): int` uniform in [0, n)."),
    (
        "rand_range",
        "`rand_range(min, max): int` uniform in [min, max); needs min < max.",
    ),
    (
        "rand_float",
        "`rand_float(min, max): float` uniform in [min, max); needs min < max.",
    ),
    (
        "base64_encode",
        "`base64_encode(text): str` standard base64 with padding.",
    ),
    (
        "base64_decode",
        "`base64_decode(text): result<str, str>` decodes base64 (whitespace ignored; the bytes must be valid UTF-8).",
    ),
    (
        "hex_encode",
        "`hex_encode(text): str` lowercase hex of the text's UTF-8 bytes.",
    ),
    (
        "hex_decode",
        "`hex_decode(text): result<str, str>` decodes hex (whitespace ignored; the bytes must be valid UTF-8).",
    ),
    (
        "utf8_bytes",
        "`utf8_bytes(text): vec<int>` the UTF-8 bytes of the text.",
    ),
    (
        "utf8_from_bytes",
        "`utf8_from_bytes(bytes): result<str, str>` text from UTF-8 bytes (each 0-255).",
    ),
    (
        "ord",
        "`ord(c): int` the Unicode code point of a one-character string.",
    ),
    (
        "chr",
        "`chr(n): option<str>` the character for a code point (`none` when not a valid scalar value).",
    ),
    (
        "map",
        "`map(vec, |x| f(x))` applies a lambda to every element, returning a new vec.",
    ),
    (
        "filter",
        "`filter(vec, |x| pred(x))` keeps the elements where the predicate returns `true`.",
    ),
    (
        "fold",
        "`fold(vec, init, |acc, x| f(acc, x))` reduces a vec to a single value, left to right.",
    ),
    (
        "sort_by",
        "`sort_by(vec, |x| key(x))` returns the vec sorted ascending by the lambda's key (int, float, str or bool).",
    ),
    (
        "decode",
        "`decode<T>(json): result<T, str>` checks a json value against a type or schema.",
    ),
    (
        "deserialize",
        "`deserialize<T>(text): result<T, str>` parses JSON text into a typed value.",
    ),
    (
        "read_file",
        "`read_file(path): result<str, str>` whole file as UTF-8 text (IO host fn).",
    ),
    (
        "write_file",
        "`write_file(path, content): result<void, str>` creates parent dirs (IO host fn).",
    ),
    (
        "append_file",
        "`append_file(path, content): result<void, str>` (IO host fn).",
    ),
    (
        "read_lines",
        "`read_lines(path): result<vec<str>, str>` lines without terminators (IO host fn).",
    ),
    (
        "list_dir",
        "`list_dir(path): result<vec<str>, str>` sorted entry names (IO host fn).",
    ),
    ("file_exists", "`file_exists(path): bool` (IO host fn)."),
    ("is_dir", "`is_dir(path): bool` (IO host fn)."),
    (
        "make_dir",
        "`make_dir(path): result<void, str>` recursive mkdir (IO host fn).",
    ),
    (
        "remove_file",
        "`remove_file(path): result<void, str>` (IO host fn).",
    ),
    (
        "remove_dir",
        "`remove_dir(path): result<void, str>` recursive delete (IO host fn).",
    ),
    (
        "move_path",
        "`move_path(src, dst): result<void, str>` rename a file or directory (IO host fn).",
    ),
    (
        "copy_file",
        "`copy_file(src, dst): result<void, str>` binary-safe file copy (IO host fn).",
    ),
    (
        "copy_dir",
        "`copy_dir(src, dst): result<void, str>` recursive binary-safe directory copy (IO host fn).",
    ),
    (
        "file_info",
        "`file_info(path): result<json, str>` `{size, modified_ms, is_dir}` (IO host fn).",
    ),
    (
        "touch",
        "`touch(path): result<void, str>` create if missing and update times (IO host fn).",
    ),
    (
        "temp_dir",
        "`temp_dir(): result<str, str>` new unique empty directory (IO host fn).",
    ),
    (
        "temp_file",
        "`temp_file(): result<str, str>` new unique empty file (IO host fn).",
    ),
    (
        "which",
        "`which(program): option<str>` resolve a program via PATH (IO host fn).",
    ),
    (
        "env",
        "`env(name): option<str>` environment variable, `none` when unset (IO host fn).",
    ),
    (
        "cwd",
        "`cwd(): result<str, str>` current working directory (IO host fn).",
    ),
    ("args", "`args(): vec<str>` script arguments (IO host fn)."),
    (
        "read_stdin",
        "`read_stdin(): str` all of stdin (IO host fn).",
    ),
    (
        "read_line",
        "`read_line(): option<str>` one line or `none` at EOF (IO host fn).",
    ),
    (
        "eprint",
        "`eprint(text)` write text plus a newline to stderr (IO host fn).",
    ),
    ("now_ms", "`now_ms(): int` epoch milliseconds (IO host fn)."),
    (
        "spawn",
        "`spawn(|| f(x)): task<T>` runs the closure on a new thread (or `thread::spawn`). `task.join(): result<T, str>` waits for it. Captures are by value; spawned tasks are joined implicitly at the end of the run.",
    ),
    (
        "sleep_ms",
        "`sleep_ms(ms: int)` sleeps for `ms` milliseconds (or `thread::sleep_ms(ms)`). Interruptible by host abort and the run's time limit; negative values sleep zero times.",
    ),
    (
        "exec",
        "`exec(argv): result<str, str>` run a program, capturing stdout (IO host fn, opt-in).",
    ),
    (
        "exec_detached",
        "`exec_detached(argv): result<int, str>` starts a program without waiting for it; gives its process id (IO host fn, opt-in).",
    ),
    (
        "kill_process",
        "`kill_process(image): result<bool, str>` kills running processes by image name, e.g. `\"shotr.exe\"`: `ok(true)` if one was killed, `ok(false)` if none ran (IO host fn, opt-in).",
    ),
    (
        "exec_lines",
        "`exec_lines(argv, on_line): result<int, str>` runs a program and calls `on_line(out, err)` for each stdout or stderr line as it arrives. The unused stream is an empty string; ANSI color escapes are preserved. The error carries the exit code and stderr.",
    ),
    (
        "exit",
        "`exit(code)` terminates the process (IO host fn, opt-in).",
    ),
];

pub const METHODS: &[(&str, &str)] = &[
    (
        "len",
        "`len(): int` characters of a str, items of a vec or json array, keys of a json object.",
    ),
    ("is_empty", "`is_empty(): bool`"),
    ("push", "`push(value)` appends to a vec or json array."),
    (
        "pop",
        "`pop(): option<T>` removes and returns the last item.",
    ),
    (
        "insert",
        "`insert(index: int, value)` inserts before `index`.",
    ),
    (
        "remove",
        "`remove(index: int): T` on a vec; `remove(key: str): option<json>` on a json object.",
    ),
    ("reverse", "`reverse()` reverses a vec in place."),
    ("shuffle", "`shuffle()` shuffles a vec in place."),
    (
        "choice",
        "`choice(): option<T>` a random element (none when empty).",
    ),
    (
        "sort",
        "`sort()` sorts a vec of numbers or strings in place.",
    ),
    (
        "extend",
        "`extend(other: vec<T>)` appends all items of another vec.",
    ),
    ("clear", "`clear()` removes all items."),
    (
        "contains",
        "`contains(x): bool` for a vec item or a substring.",
    ),
    ("index_of", "`index_of(x): option<int>`"),
    ("first", "`first(): option<T>`"),
    ("last", "`last(): option<T>`"),
    (
        "get",
        "`get(key or index): option<..>` safe lookup that never fails.",
    ),
    (
        "slice",
        "`slice(start: int, end: int)` a sub-vec or substring; indexes are clamped.",
    ),
    (
        "join",
        "`join(sep: str): str` joins the items of a vec; `task.join(): result<T, str>` waits for a spawned thread.",
    ),
    (
        "join_timeout",
        "`task.join_timeout(ms: int): option<result<T, str>>` waits at most `ms`; `none` means the task is still running.",
    ),
    (
        "cancel",
        "`task.cancel()` asks a task, and the tasks it spawned, to stop.",
    ),
    (
        "map",
        "`map(|x| f(x)): vec<U>` applies a lambda to every item, returning a new vec (same as `map(v, f)`).",
    ),
    (
        "filter",
        "`filter(|x| pred(x)): vec<T>` keeps the items where the predicate returns `true` (same as `filter(v, f)`).",
    ),
    (
        "fold",
        "`fold(init, |acc, x| f(acc, x)): U` reduces a vec to one value, left to right (same as `fold(v, init, f)`).",
    ),
    (
        "sort_by",
        "`sort_by(|x| key(x)): vec<T>` returns the vec sorted ascending by the lambda's key (same as `sort_by(v, f)`).",
    ),
    (
        "keys",
        "`keys(): vec<str>` the keys of a json object (sorted).",
    ),
    (
        "values",
        "`values(): vec<json>` the values of a json object.",
    ),
    (
        "has",
        "`has(key: str): bool` whether a json object has the key.",
    ),
    ("as_int", "`as_int(): option<int>`"),
    ("as_float", "`as_float(): option<float>` (accepts ints)"),
    ("as_str", "`as_str(): option<str>`"),
    ("as_bool", "`as_bool(): option<bool>`"),
    ("as_vec", "`as_vec(): option<vec<json>>`"),
    ("is_null", "`is_null(): bool`"),
    (
        "unwrap_or",
        "`unwrap_or(fallback)` the inner value of an `option`/`result`, or `fallback` when it is `none`/`err`.",
    ),
    ("to_upper", "`to_upper(): str`"),
    ("to_lower", "`to_lower(): str`"),
    ("trim", "`trim(): str` removes whitespace at both ends."),
    ("trim_start", "`trim_start(): str`"),
    ("trim_end", "`trim_end(): str`"),
    ("starts_with", "`starts_with(prefix: str): bool`"),
    ("ends_with", "`ends_with(suffix: str): bool`"),
    (
        "find",
        "`find(text: str): option<int>` character index of the first match.",
    ),
    (
        "replace",
        "`replace(from: str, to: str): str` replaces every match.",
    ),
    ("split", "`split(sep: str): vec<str>`"),
    ("chars", "`chars(): vec<str>` one string per character."),
    (
        "is_digit",
        "`is_digit(): bool` true when the string is exactly one ASCII digit (0-9, matching the `%d` pattern class; false for empty or multi-character strings).",
    ),
    (
        "is_alphabet",
        "`is_alphabet(): bool` true when the string is exactly one alphabetic character (Unicode-aware).",
    ),
    (
        "is_alnum",
        "`is_alnum(): bool` true when the string is exactly one alphanumeric character.",
    ),
    (
        "is_whitespace",
        "`is_whitespace(): bool` true when the string is exactly one whitespace character.",
    ),
    (
        "is_upper",
        "`is_upper(): bool` true when the string is exactly one uppercase letter.",
    ),
    (
        "is_lower",
        "`is_lower(): bool` true when the string is exactly one lowercase letter.",
    ),
    ("repeat", "`repeat(n: int): str`"),
    ("to_int", "`to_int(): option<int>` parses a str."),
    ("to_float", "`to_float(): option<float>` parses a str."),
];
