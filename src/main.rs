//! `ntek` command-line runner.
//!
//!   ntek run   [options] <file.ntek>   type-check, then execute
//!   ntek check [options] <file.ntek>   type-check only

use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

use ntek::limits::RECOMMENDED_STACK_BYTES;
use ntek::{Engine, Limits};

const USAGE: &str = "\
ntek - embedded scripting language for JSON

USAGE:
    ntek run   [options] <file>    type-check and execute a script
    ntek check [options] <file>    type-check a script without executing it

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
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(command) = args.first().map(String::as_str) else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    if command == "--version" || command == "-V" {
        println!("ntek {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    if command != "run" && command != "check" {
        return usage_error(&format!("unknown command `{command}`"));
    }

    let mut limits = Limits::default();
    let mut path: Option<&str> = None;
    let mut rest = args[1..].iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--untrusted" => limits = Limits::untrusted(),
            "--unlimited" => limits = Limits::unlimited(),
            "--max-steps" => match rest.next().and_then(|v| v.parse::<u64>().ok()) {
                Some(n) => limits.max_steps = Some(n),
                None => return usage_error("--max-steps needs a number"),
            },
            "--timeout-ms" => match rest.next().and_then(|v| v.parse::<u64>().ok()) {
                Some(n) => limits.max_duration = Some(Duration::from_millis(n)),
                None => return usage_error("--timeout-ms needs a number"),
            },
            flag if flag.starts_with("--") => {
                return usage_error(&format!("unknown option `{flag}`"));
            }
            file => {
                if path.is_some() {
                    return usage_error("expected a single script file");
                }
                path = Some(file);
            }
        }
    }
    let Some(path) = path else {
        return usage_error("missing script file");
    };
    run_file(path, command == "check", limits)
}

fn run_file(path: &str, check_only: bool, limits: Limits) -> ExitCode {
    let source = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("error: cannot read `{path}`: {e}");
            return ExitCode::from(1);
        }
    };

    let mut engine = Engine::new();
    engine.set_limits(limits);
    // `import` finds modules next to the script.
    let result = engine
        .compile_at(&source, Path::new(path))
        .and_then(|script| {
            if check_only {
                Ok(())
            } else {
                engine.execute(&script).map(|_| ())
            }
        });

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{}", e.render(&source, path));
            ExitCode::from(1)
        }
    }
}
