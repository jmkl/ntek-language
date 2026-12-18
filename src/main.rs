//! `ntek` command-line runner.
//!
//!   ntek run   [options] <file.ntek>   type-check, then execute
//!   ntek check [options] <file.ntek>   type-check only

use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

use ntek::limits::RECOMMENDED_STACK_BYTES;
use ntek::{Engine, IoOptions, Limits, register_io_fns};
#[cfg(feature = "terminal")]
use ntek::register_terminal_fns;

const USAGE: &str = "\
ntek - embedded scripting language for JSON

USAGE:
    ntek run   [options] <file> [args...]    type-check and execute a script
    ntek check [options] <file>              type-check a script without executing it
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
        if !matches!(first, "run" | "check" | "dump-hosts" | "associate" | "--version" | "-V")
            && (first.ends_with(".ntek") || Path::new(first).exists())
        {
            args.insert(0, "run".to_string());
        }
    }
    let Some(command) = args.first().map(String::as_str) else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    if command == "--version" || command == "-V" {
        println!("ntek {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    if command == "dump-hosts" {
        let mut engine = Engine::new();
        register_io_fns(&mut engine, IoOptions {
            allow_exit: true,
            allow_exec: true,
            ..Default::default()
        });
        #[cfg(feature = "terminal")]
        register_terminal_fns(&mut engine);
        let items: Vec<ntek::Value> = engine
            .host_signatures()
            .iter()
            .map(|hf| {
                let mut pairs = vec![
                    ("name", ntek::Value::Str(hf.name.clone())),
                    (
                        "params",
                        ntek::Value::Vec(
                            hf.params.iter().map(|t| ntek::Value::Str(t.to_string())).collect(),
                        ),
                    ),
                    ("ret", ntek::Value::Str(hf.ret.to_string())),
                ];
                if let Some(doc) = &hf.doc {
                    pairs.push(("doc", ntek::Value::Str(doc.clone())));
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
    let code = run_file(path, command == "check", limits, script_args, limit_explicit);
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
    let steps: [(&str, Option<&str>, String); 3] = [
        (r"HKCU\Software\Classes\.ntek", None, "ntekfile".to_string()),
        (r"HKCU\Software\Classes\ntekfile", None, "ntek script".to_string()),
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
    register_io_fns(&mut engine, IoOptions {
        args: script_args,
        allow_exit: true,
        allow_exec: true,
        ..Default::default()
    });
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
