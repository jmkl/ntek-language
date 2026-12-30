//! `ntek` command-line runner.
//!
//!   ntek run   [options] <file.ntek>   type-check, then execute
//!   ntek check [options] <file.ntek>   type-check only

use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

use ntek::limits::RECOMMENDED_STACK_BYTES;
#[cfg(feature = "terminal")]
use ntek::register_terminal_fns;
use ntek::{Engine, IoOptions, Limits, register_io_fns};

// A faster allocator for the interpreter's many short-lived scopes and
// values (see the `mimalloc` feature in Cargo.toml).
#[cfg(feature = "mimalloc")]
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

/// The wordmark, as braille art of the logo (blue), and its wavy
/// underline (red) - see `print_version`.
const WORDMARK: &[&str] = &[
    "╭───--------------------------------------╮",
    "│               ⢠⣶⡆        ⢠⣾⢿⣷⡀          │",
    "│             ⢀⣀⣼⣿⣧⣤⡀      ⣿⡏ ⣿⡇          │",
    "│    ⣠⣴⣾⣷⣤⣶⣿⣷⡆⠸⠿⣿⣿⠛⠛⠁⣠⣾⠿⣷⣆ ⣿⡇⣼⣟⣠⣤⡀        │",
    "│   ⠰⣿⠏⠈⣿⣿⠁ ⣿⡟  ⣿⣿  ⢸⣿⡇⣠⣿⠏ ⣿⣿⣿⠋⠉⣿⣿        │",
    "│      ⢰⣿⡇  ⣿⣇ ⣰⣿⣿⡄ ⢸⣿⣿⡟⠁⢀⣴⣿⣿⠷⣶⣿⠛⠁ ⢀⣴⡄    │",
    "│      ⠸⣿⠃  ⠻⢿⣿⠟⠉⠻⢿⣿⠿⠛⠿⣿⣿⠿⠛⢿⣿ ⠙⠿⣿⣶⣾⡿⠟⠁    │",
    "│                                         │",
    "╰───--------------------------------------╯",
];

/// `ntek --version`: the wordmark in blue over the red wave, then the
/// version. Colors are only emitted to a terminal, and not when
/// `NO_COLOR` is set.
fn print_version() {
    use std::io::IsTerminal as _;
    let color = std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none();
    let paint = |text: &str, code: &str, x: bool| {
        if color {
            if x {
                println!("\u{1b}[{code}m{text}\u{1b}[0m");
            } else {
                print!("\u{1b}[{code}m{text}\u{1b}[0m");
            }
        } else {
            if x {
                println!("{text}");
            } else {
                print!("{text}");
            }
        }
    };
    for (index, line) in WORDMARK.iter().enumerate() {
        // The logo's azure (truecolor; themes that lack it fall back to
        // their nearest blue).
        if index == WORDMARK.len() - 1 {
            paint(line, "38;2;27;129;245", false);
        } else {
            paint(line, "38;2;27;129;245", true);
        }
    }
    let line = format!(" version: {} ", env!("CARGO_PKG_VERSION"));
    let p = WORDMARK[0].chars().count();
    let p = (p / 2 - line.chars().count() / 2) - 1;
    println!(
        "\r{pad}\u{001b}[38;2;255;38;38m{line}\u{001b}[0m{pad}",
        pad = "\t".repeat(2)
    );
}

const USAGE: &str = "\
ntek - embedded scripting language for JSON

USAGE:
    ntek run   [options] <file> [args...]    type-check and execute a script
ntek fmt   [--check] <file>...           format files in place (--check: fail if any would change)
    ntek check [options] <file>              type-check a script without executing it
    ntek help [category] [--write]           list built-ins and their documentation
    ntek dump-hosts                          print IO host-function declarations as JSON
    ntek associate                           register the .ntek file association (Windows)

Script arguments after the file (or after `--`) are available via args().
The run command registers the full IO host library (files, env, stdin,
exec, exit); see the IO section of the language specification.

OPTIONS (limits; later options override earlier ones):
    --untrusted         small budgets and a 1 second time limit
    --unlimited         no step, time or size limits
    --max-steps <n>     stop after n evaluation steps
    --timeout-ms <n>    stop after n milliseconds";

fn main() -> ExitCode {
    // Scripts recurse on the native stack and Windows gives the main thread
    // only 1 MiB, so run on a thread with room to spare.
    match std::thread::Builder::new()
        .stack_size(RECOMMENDED_STACK_BYTES)
        .spawn(real_main)
    {
        Ok(handle) => handle.join().unwrap_or(ExitCode::from(101)),
        Err(_) => real_main(),
    }
}

fn usage_error(message: &str) -> ExitCode {
    eprintln!("error: {message}\n\n{USAGE}");
    ExitCode::from(2)
}

fn real_main() -> ExitCode {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    // Hoist leading limit flags: an env shebang reaches us as
    // `ntek --unlimited script.ntek`. The run/check parser below
    // consumes the hoisted tokens exactly as if typed after the
    // subcommand.
    let mut hoisted: Vec<String> = Vec::new();
    while let Some(first) = args.first().map(String::as_str) {
        match first {
            "--unlimited" | "--untrusted" => {
                hoisted.push(args.remove(0));
            }
            "--max-steps" | "--timeout-ms" => {
                hoisted.push(args.remove(0));
                if !args.is_empty() {
                    hoisted.push(args.remove(0));
                }
            }
            _ => break,
        }
    }
    // Implicit run: `ntek script.ntek` (also the env-shebang shape
    // once flags are hoisted) runs the file.
    if let Some(first) = args.first().map(String::as_str) {
        if !matches!(
            first,
            "run" | "check" | "fmt" | "help" | "dump-hosts" | "associate" | "--version" | "-V"
        ) && (first.ends_with(".ntek") || Path::new(first).exists())
        {
            args.insert(0, "run".to_string());
        }
    }
    let Some(command) = args.first().map(String::as_str) else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    if command == "--version" || command == "-v" {
        print_version();
        return ExitCode::SUCCESS;
    }
    if command == "dump-hosts" {
        let mut engine = Engine::new();
        register_io_fns(
            &mut engine,
            IoOptions {
                allow_exit: true,
                allow_exec: true,
                ..Default::default()
            },
        );
        #[cfg(feature = "terminal")]
        register_terminal_fns(&mut engine);
        let items: Vec<ntek::Value> = engine
            .host_signatures()
            .iter()
            .map(|hf| {
                let mut pairs = vec![
                    ("name", ntek::Value::Str(hf.name.as_str().into())),
                    (
                        "params",
                        ntek::Value::Vec(
                            hf.params
                                .iter()
                                .map(|t| ntek::Value::Str(t.to_string().into()))
                                .collect(),
                        ),
                    ),
                    ("ret", ntek::Value::Str(hf.ret.to_string().into())),
                ];
                if let Some(doc) = &hf.doc {
                    pairs.push(("doc", ntek::Value::Str(doc.as_str().into())));
                }
                ntek::Value::json_object(pairs)
            })
            .collect();
        return match ntek::Value::Vec(items).to_json_pretty() {
            Ok(text) => {
                println!("{text}");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("dump-hosts: {e}");
                ExitCode::from(1)
            }
        };
    }
    if command == "associate" {
        return associate();
    }
    if command == "help" {
        return help_command(&args[1..]);
    }
    if command == "fmt" {
        return fmt_command(&args[1..]);
    }
    if command != "run" && command != "check" {
        return usage_error(&format!("unknown command `{command}`"));
    }

    let mut limits = Limits::default();
    let mut limit_explicit = false;
    let mut path: Option<&str> = None;
    let mut script_args: Vec<String> = Vec::new();
    let mut rest = hoisted.iter().chain(args[1..].iter());
    while let Some(arg) = rest.next() {
        if path.is_some() {
            // Everything after the script file is a script argument.
            script_args.push(arg.to_string());
            continue;
        }
        match arg.as_str() {
            "--" => {
                script_args.extend(rest.by_ref().map(|s| s.to_string()));
                break;
            }
            "--untrusted" => {
                limits = Limits::untrusted();
                limit_explicit = true;
            }
            "--unlimited" => {
                limits = Limits::unlimited();
                limit_explicit = true;
            }
            "--max-steps" => match rest.next().and_then(|v| v.parse::<u64>().ok()) {
                Some(n) => {
                    limits.max_steps = Some(n);
                    limit_explicit = true;
                }
                None => return usage_error("--max-steps needs a number"),
            },
            "--timeout-ms" => match rest.next().and_then(|v| v.parse::<u64>().ok()) {
                Some(n) => {
                    limits.max_duration = Some(Duration::from_millis(n));
                    limit_explicit = true;
                }
                None => return usage_error("--timeout-ms needs a number"),
            },
            flag if flag.starts_with("--") => {
                return usage_error(&format!("unknown option `{flag}`"));
            }
            file => {
                path = Some(file);
            }
        }
    }
    let Some(path) = path else {
        return usage_error("missing script file");
    };
    let code = run_file(
        path,
        command == "check",
        limits,
        script_args,
        limit_explicit,
    );
    // Explorer double-click launches get a fresh console that vanishes the
    // moment we exit, losing all output — pause there (and only there).
    if command == "run" && pause_on_exit() {
        eprintln!("\nPress Enter to close...");
        let mut line = String::new();
        let _ = std::io::stdin().read_line(&mut line);
    }
    code
}

/// True when this run looks like an Explorer double-click (fresh console,
/// no shell), as opposed to launching from a terminal — where pausing
/// would be wrong and any `cmd /k` handler would hijack the pane.
/// Heuristic: stdin+stdout are terminals, `$NTEK_NO_PAUSE` is unset, and
/// no shell marker variables are present (nushell sets `NU_VERSION`,
/// cmd sets `PROMPT`, PowerShell sets `PSModulePath`, Unix shells `SHELL`).
fn pause_on_exit() -> bool {
    use std::io::IsTerminal;
    if std::env::var_os("NTEK_NO_PAUSE").is_some_and(|v| !v.is_empty()) {
        return false;
    }
    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
        return false;
    }
    !["NU_VERSION", "PROMPT", "PSModulePath", "SHELL"]
        .iter()
        .any(|name| std::env::var_os(name).is_some())
}

// ---- built-in reference (`ntek help`) -------------------------------------

/// `ntek help` categories, in menu order.
const HELP_CATEGORIES: &[(&str, &str)] = &[
    (
        "functions",
        "core built-ins: print, format, math, conversions, serialize",
    ),
    ("methods", "methods on str / vec / json values"),
    ("io", "IO host functions: files, env, stdin, exec, exit"),
    (
        "term",
        "terminal host functions: raw mode, key polling, menus (TUI)",
    ),
];

fn help_menu() -> String {
    let mut out = String::from(
        "ntek - embedded scripting language for JSON\n\n\
         USAGE:\n    ntek help [category] [--write]\n\nCATEGORIES:\n",
    );
    for (name, about) in HELP_CATEGORIES {
        out.push_str(&format!("    {name:<10} {about}\n"));
    }
    out.push_str(
        "    all        every category above\n\n\
         --write dumps the reference to a file (%APPDATA%/ntek/builtins.md) and prints its path.\n",
    );
    out
}

/// An engine with the IO host functions registered, for their docs.
fn io_engine() -> Engine {
    let mut engine = Engine::new();
    register_io_fns(
        &mut engine,
        IoOptions {
            allow_exit: true,
            allow_exec: true,
            ..Default::default()
        },
    );
    engine
}

fn terminal_engine() -> Engine {
    let mut engine = Engine::new();
    #[cfg(feature = "terminal")]
    register_terminal_fns(&mut engine);
    engine
}

/// `name(params): ret` plus its doc, for every host fn on `engine`, sorted.
fn host_entries(engine: &Engine) -> Vec<(String, String)> {
    let mut entries: Vec<(String, String)> = engine
        .host_signatures()
        .iter()
        .map(|hf| {
            let params: Vec<String> = hf.params.iter().map(|t| t.to_string()).collect();
            (
                format!("{}({}): {}", hf.name, params.join(", "), hf.ret),
                hf.doc.clone().unwrap_or_default(),
            )
        })
        .collect();
    entries.sort();
    entries
}

fn doc_entries(items: &[(&str, &str)]) -> Vec<(String, String)> {
    let mut entries: Vec<(String, String)> = items
        .iter()
        .map(|(name, doc)| (name.to_string(), doc.to_string()))
        .collect();
    entries.sort();
    entries
}

/// One section per requested category (`"all"` = every category).
fn help_sections(category: &str) -> Result<Vec<(&'static str, Vec<(String, String)>)>, String> {
    use ntek::builtin_docs::{BUILTIN_FUNCTIONS, METHODS};
    let all = category == "all";
    if !all && !HELP_CATEGORIES.iter().any(|(n, _)| *n == category) {
        return Err(format!("unknown category `{category}`"));
    }
    let mut out = Vec::new();
    let io = io_engine();
    let term = terminal_engine();
    if all || category == "functions" {
        // Host functions (IO, terminal) are documented under their own
        // category; keep `functions` to the core built-ins.
        let core: Vec<(&str, &str)> = BUILTIN_FUNCTIONS
            .iter()
            .copied()
            .filter(|(name, _)| !io.has_fn(name) && !term.has_fn(name))
            .collect();
        out.push(("functions", doc_entries(&core)));
    }
    if all || category == "methods" {
        out.push(("methods", doc_entries(METHODS)));
    }
    if all || category == "io" {
        out.push(("io", host_entries(&io)));
    }
    if all || category == "term" {
        if term.host_signatures().is_empty() {
            out.push((
                "term",
                vec![(
                    "(terminal functions not compiled in)".to_string(),
                    "build with the `terminal` feature".to_string(),
                )],
            ));
        } else {
            out.push(("term", host_entries(&term)));
        }
    }
    Ok(out)
}

/// Plain-text listing: the signature line, then the doc indented below it.
fn render_sections(sections: &[(&str, Vec<(String, String)>)]) -> String {
    let mut out = String::new();
    for (title, entries) in sections {
        out.push_str(&format!("{title}\n\n"));
        for (head, doc) in entries {
            out.push_str(&format!("{head}\n"));
            for line in doc.lines() {
                out.push_str(&format!("    {line}\n"));
            }
            out.push('\n');
        }
    }
    out
}

/// Markdown dump: one bullet per entry.
fn render_markdown(sections: &[(&str, Vec<(String, String)>)]) -> String {
    let mut out =
        String::from("# ntek built-in reference\n\nGenerated by `ntek help --write`.\n\n");
    for (title, entries) in sections {
        out.push_str(&format!("## {title}\n\n"));
        for (head, doc) in entries {
            if doc.is_empty() {
                out.push_str(&format!("- `{head}`\n"));
            } else {
                out.push_str(&format!("- `{head}` - {}\n", doc.replace('\n', " ")));
            }
        }
        out.push('\n');
    }
    out
}

fn help_file_path() -> std::path::PathBuf {
    match std::env::var_os("APPDATA") {
        Some(dir) => std::path::PathBuf::from(dir)
            .join("ntek")
            .join("builtins.md"),
        None => std::env::current_dir()
            .unwrap_or_default()
            .join("ntek-builtins.md"),
    }
}

fn help_command(rest: &[String]) -> ExitCode {
    let write = rest.iter().any(|a| a == "--write");
    let category = rest
        .iter()
        .find(|a| !a.starts_with("--"))
        .map(String::as_str);
    if category.is_none() && !write {
        print!("{}", help_menu());
        return ExitCode::SUCCESS;
    }
    let sections = match help_sections(category.unwrap_or("all")) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("error: {e}\n\n{}", help_menu());
            return ExitCode::from(2);
        }
    };
    if write {
        let path = help_file_path();
        if let Some(parent) = path.parent() {
            if let Err(e) = std::fs::create_dir_all(parent) {
                eprintln!("error: cannot create {}: {e}", parent.display());
                return ExitCode::FAILURE;
            }
        }
        if let Err(e) = std::fs::write(&path, render_markdown(&sections)) {
            eprintln!("error: cannot write {}: {e}", path.display());
            return ExitCode::FAILURE;
        }
        println!("{}", path.display());
    } else {
        print!("{}", render_sections(&sections));
    }
    ExitCode::SUCCESS
}

/// `ntek associate`: make `.ntek` files runnable like a Unix script.
/// Windows has no shebang/`chmod +x`; the equivalent is a per-user file
/// association (double-click / `.\script.ntek`) plus a PATHEXT entry (bare
/// `script` in cmd.exe). The handler is `ntek.exe` directly — no wrapper —
/// so terminal launches run attached and return to the shell cleanly
/// (a `cmd /k` wrapper there hijacks the pane). Double-click output loss
/// is handled by `pause_on_exit` inside `ntek run` itself.
#[cfg(windows)]
fn associate() -> ExitCode {
    let exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("error: cannot locate ntek.exe: {e}");
            return ExitCode::from(1);
        }
    };
    // `%*` forwards any extra words typed after the script name
    // (`hello.ntek your mom` -> args() == ["your", "mom"]) — without it
    // ShellExecute launches drop them.
    let open_cmd = format!("\"{}\" run \"%1\" %*", exe.display());
    let icon_path = format!("{},0", exe.display());
    let steps: [(&str, Option<&str>, String); 4] = [
        (r"HKCU\Software\Classes\.ntek", None, "ntekfile".to_string()),
        (
            r"HKCU\Software\Classes\ntekfile",
            None,
            "ntek script".to_string(),
        ),
        (
            r"HKCU\Software\Classes\ntekfile\DefaultIcon",
            None,
            icon_path.clone(),
        ),
        (
            r"HKCU\Software\Classes\ntekfile\shell\open\command",
            None,
            open_cmd,
        ),
    ];
    for (key, name, value) in &steps {
        if let Err(e) = reg_add(key, *name, value) {
            eprintln!("error: {e}");
            return ExitCode::from(1);
        }
    }
    // PATHEXT so bare `script` (no extension) runs in cmd.exe too; only
    // newly opened terminals pick the change up.
    let pathext = std::env::var("PATHEXT").unwrap_or_default();
    if !pathext.split(';').any(|p| p.eq_ignore_ascii_case(".NTEK")) {
        let new = if pathext.is_empty() {
            ".NTEK".to_string()
        } else {
            format!("{pathext};.NTEK")
        };
        if let Err(e) = reg_add(r"HKCU\Environment", Some("PATHEXT"), &new) {
            eprintln!("error: {e}");
            return ExitCode::from(1);
        }
    }
    println!(
        "registered .ntek -> {} (double-click runs a script; reopen terminals for PATHEXT)",
        exe.display()
    );
    ExitCode::SUCCESS
}

#[cfg(not(windows))]
fn associate() -> ExitCode {
    println!(
        "Nothing to register on this platform: put `#!/usr/bin/env ntek` as the \
         first line of the script and `chmod +x` it."
    );
    ExitCode::SUCCESS
}

#[cfg(windows)]
fn reg_add(key: &str, name: Option<&str>, value: &str) -> Result<(), String> {
    let mut cmd = std::process::Command::new("reg");
    cmd.args(["add", key]);
    match name {
        Some(n) => {
            cmd.args(["/v", n]);
        }
        None => {
            cmd.arg("/ve");
        }
    }
    cmd.args(["/t", "REG_SZ", "/d", value, "/f"]);
    let status = cmd.status().map_err(|e| format!("run `reg`: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("`reg add {key}` failed ({status})"))
    }
}

/// Limit-flag names from leading `#!` lines: tokens like
/// `--unlimited` on the shebang line itself
/// (`#!/usr/bin/env ntek --unlimited`), before any code.
fn shebang_flags(source: &str) -> Vec<String> {
    let mut flags = Vec::new();
    for line in source.lines() {
        let line = line.trim_start();
        if !line.starts_with("#!") {
            break;
        }
        for token in line.split_whitespace() {
            if let Some(flag) = token.strip_prefix("--") {
                flags.push(flag.to_string());
            }
        }
    }
    flags
}

#[cfg(test)]
mod shebang_flag_tests {
    use super::shebang_flags;

    #[test]
    fn env_shebang_flags_are_collected() {
        assert_eq!(
            shebang_flags("#!/usr/bin/env ntek --unlimited\nprint(1);\n"),
            ["unlimited"]
        );
        assert_eq!(
            shebang_flags("#!/usr/bin/env ntek\n#! --untrusted\nx"),
            ["untrusted"]
        );
        assert!(shebang_flags("print(1);\n").is_empty());
        assert_eq!(shebang_flags("#!/usr/bin/env ntek --bogus\n"), ["bogus"]);
    }
}

#[cfg(test)]
mod help_tests {
    use super::{HELP_CATEGORIES, help_menu, help_sections, render_markdown, render_sections};

    #[test]
    fn the_menu_lists_every_category() {
        let menu = help_menu();
        for (name, _) in HELP_CATEGORIES {
            assert!(menu.contains(name), "`{name}` missing from the menu");
        }
    }

    #[test]
    fn every_category_renders_with_documentation() {
        // functions: the doc tables, with the shared BUILTIN_FUNCTIONS text.
        let sections = help_sections("functions").unwrap();
        let print = sections[0]
            .1
            .iter()
            .find(|(head, _)| head == "print")
            .expect("print listed");
        assert!(print.1.contains("prints a line"), "{}", print.1);

        // methods come from the same shared table.
        let sections = help_sections("methods").unwrap();
        assert!(sections[0].1.iter().any(|(head, _)| head == "push"));

        // io: registered host fns, with the docs we attach at registration.
        let sections = help_sections("io").unwrap();
        let read = sections[0]
            .1
            .iter()
            .find(|(head, _)| head.starts_with("read_file"))
            .expect("read_file listed");
        assert!(read.1.contains("whole file"), "{}", read.1);

        // term: compiled in by default now.
        let sections = help_sections("term").unwrap();
        assert!(
            sections[0]
                .1
                .iter()
                .any(|(head, _)| head.starts_with("key_in"))
        );

        assert!(help_sections("bogus").is_err());
    }

    #[test]
    fn renders_plain_and_markdown() {
        let sections = help_sections("all").unwrap();
        let plain = render_sections(&sections);
        assert!(plain.contains("io\n"));
        assert!(plain.contains("    Read a whole file as text."));
        let md = render_markdown(&sections);
        assert!(md.starts_with("# ntek built-in reference"));
        for title in ["## functions", "## methods", "## io", "## term"] {
            assert!(md.contains(title), "{title} missing");
        }
        assert!(md.contains("- `read_file"));
    }
}

/// `ntek fmt [--check] <file>...`: format each file in place with the
/// same token formatter the language server uses (honoring
/// `//#[skip_format]` blocks). `--check` writes nothing and exits 1
/// if any file would change, for CI. All files are attempted;
/// failures are reported per file.
fn fmt_command(args: &[String]) -> ExitCode {
    let mut check = false;
    let mut files: Vec<&str> = Vec::new();
    for arg in args {
        match arg.as_str() {
            "--check" => check = true,
            "--help" | "-h" => {
                println!("Usage: ntek fmt [--check] <file>...");
                return ExitCode::SUCCESS;
            }
            flag if flag.starts_with("--") => {
                return usage_error(&format!("unknown option `{flag}` for fmt"));
            }
            file => files.push(file),
        }
    }
    if files.is_empty() {
        return usage_error("fmt needs at least one file");
    }
    let mut failed = false;
    for path in files {
        let source = match std::fs::read_to_string(path) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("error: cannot read `{path}`: {e}");
                failed = true;
                continue;
            }
        };
        let formatted = match ntek::format::format_source(&source) {
            Ok(f) => f,
            Err(e) => {
                eprintln!("error: cannot format `{path}`: {e}");
                failed = true;
                continue;
            }
        };
        if formatted == source {
            continue;
        }
        if check {
            eprintln!("{path}: would be reformatted");
            failed = true;
        } else if let Err(e) = std::fs::write(path, &formatted) {
            eprintln!("error: cannot write `{path}`: {e}");
            failed = true;
        }
    }
    ExitCode::from(if failed { 1 } else { 0 })
}

fn run_file(
    path: &str,
    check_only: bool,
    mut limits: Limits,
    script_args: Vec<String>,
    limit_explicit: bool,
) -> ExitCode {
    let source = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("error: cannot read `{path}`: {e}");
            return ExitCode::from(1);
        }
    };

    // Limit flags on the shebang line (`#!/usr/bin/env ntek --unlimited`)
    // set the step/time budgets when the user gave no explicit limit
    // options (so bare `doom_tui.ntek` works). Explicit CLI options win.
    if !limit_explicit {
        for flag in shebang_flags(&source) {
            match flag.as_str() {
                "unlimited" => limits = Limits::unlimited(),
                "untrusted" => limits = Limits::untrusted(),
                other => {
                    eprintln!(
                        "error: unknown shebang flag `{other}` (supported: unlimited, untrusted)"
                    );
                    return ExitCode::from(1);
                }
            }
        }
    }

    let mut engine = Engine::new();
    engine.set_limits(limits);
    register_io_fns(
        &mut engine,
        IoOptions {
            args: script_args,
            allow_exit: true,
            allow_exec: true,
            ..Default::default()
        },
    );
    #[cfg(feature = "terminal")]
    register_terminal_fns(&mut engine);
    // `import` finds modules next to the script.
    if check_only {
        // Report every collected error (one per broken declaration),
        // not just the first.
        let errors = engine.check_at(&source, Path::new(path));
        if errors.is_empty() {
            return ExitCode::SUCCESS;
        }
        for e in &errors {
            eprintln!("{}", e.render(&source, path));
        }
        return ExitCode::from(1);
    }
    let result = engine
        .compile_at(&source, Path::new(path))
        .and_then(|script| engine.execute(&script).map(|_| ()));

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{}", e.render(&source, path));
            ExitCode::from(1)
        }
    }
}

#[cfg(test)]
mod fmt_tests {
    use super::fmt_command;
    use std::process::ExitCode;

    fn temp_file(tag: &str, content: &str) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!("ntek-fmt-{tag}-{}.ntek", std::process::id()));
        std::fs::write(&path, content).unwrap();
        path
    }

    #[test]
    fn fmt_check_then_rewrite() {
        let path = temp_file("check", "let x=1;\n");
        let name = path.to_string_lossy().into_owned();
        // --check: fails and leaves the file alone.
        assert_eq!(
            fmt_command(&["--check".into(), name.clone()]),
            ExitCode::from(1)
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "let x=1;\n");
        // Plain fmt: rewrites in place, then --check passes.
        assert_eq!(fmt_command(&[name.clone()]), ExitCode::SUCCESS);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "let x = 1;\n");
        assert_eq!(fmt_command(&["--check".into(), name]), ExitCode::SUCCESS);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn fmt_missing_file_fails() {
        let code = fmt_command(&["definitely-not-there-xyz123.ntek".into()]);
        assert_eq!(code, ExitCode::from(1));
    }
}
