use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use ntek::{Engine, IoOptions, Value, register_io_fns};

fn temp_root(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ntek-host-io-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn engine(root: &Path) -> Engine {
    let mut e = Engine::new();
    register_io_fns(
        &mut e,
        IoOptions {
            fs_root: Some(root.to_path_buf()),
            args: vec!["hello".into(), "world".into()],
            allow_exec: true,
            ..Default::default()
        },
    );
    e
}

fn run_with_io(root: &Path, src: &str) -> Result<Value, ntek::Error> {
    engine(root).run(src)
}

#[test]
fn files_roundtrip_with_question_mark() {
    let root = temp_root("files");
    let v = run_with_io(
        &root,
        r#"
            fn go(): result<vec<str>, str> {
                write_file("a.txt", "one\ntwo\n")?;
                append_file("a.txt", "three\n")?;
                return read_lines("a.txt")?;
            }
            return go();
        "#,
    )
    .unwrap();
    assert_eq!(
        v,
        Value::Result(Ok(Box::new(Value::Vec(vec![
            Value::Str("one".into()),
            Value::Str("two".into()),
            Value::Str("three".into()),
        ]))))
    );

    // Top-level `?` is a type error; the roundtrip above already proved reads.
    assert!(run_with_io(&root, r#"return read_file("a.txt")?;"#).is_err());
    let text = std::fs::read_to_string(root.join("a.txt")).unwrap();
    assert_eq!(text, "one\ntwo\nthree\n");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn dirs_listing_and_removal() {
    let root = temp_root("dirs");
    let mut e = engine(&root);
    let v = e
        .run(
            r#"
            fn go(): result<bool, str> {
                make_dir("sub/deep")?;
                write_file("b.txt", "b")?;
                write_file("a.txt", "a")?;
                return is_dir("sub/deep");
            }
            return go();
            "#,
        )
        .unwrap();
    assert_eq!(v, Value::Result(Ok(Box::new(Value::Bool(true)))));

    let v = e.run(r#"return list_dir(".")?;"#);
    assert!(v.is_err(), "top-level `?` must be rejected: {v:?}");

    let v = e
        .run(
            r#"
            fn go(): result<vec<str>, str> { return list_dir("."); }
            return go();
            "#,
        )
        .unwrap();
    assert_eq!(
        v,
        Value::Result(Ok(Box::new(Value::Vec(vec![
            Value::Str("a.txt".into()),
            Value::Str("b.txt".into()),
            Value::Str("sub".into()),
        ]))))
    );

    let v = e.run(r#"remove_file("a.txt")?; return file_exists("a.txt");"#);
    // (top-level `?` rejected, so this also errors — assert via fn below)
    assert!(v.is_err());
    let v = e
        .run(
            r#"
            fn go(): result<bool, str> { remove_file("a.txt")?; return file_exists("a.txt"); }
            return go();
            "#,
        )
        .unwrap();
    assert_eq!(v, Value::Result(Ok(Box::new(Value::Bool(false)))));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn sandbox_escape_is_rejected() {
    let root = temp_root("sandbox");
    let v = run_with_io(&root, r#"return write_file("../escape.txt", "x");"#).unwrap();
    match v {
        Value::Result(Err(m)) => match *m {
            Value::Str(s) => assert!(s.contains("escapes the IO root"), "{s}"),
            other => panic!("expected string error, got {other:?}"),
        },
        other => panic!("expected Err result, got {other:?}"),
    }
    assert!(!root.parent().unwrap().join("escape.txt").exists());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn env_args_and_clock() {
    let root = temp_root("env");
    let mut e = engine(&root);
    let v = e.run(r#"return args();"#).unwrap();
    assert_eq!(
        v,
        Value::Vec(vec![Value::Str("hello".into()), Value::Str("world".into())])
    );
    let v = e
        .run(r#"return env("NTEK_TEST_DEFINITELY_UNSET_VAR");"#)
        .unwrap();
    assert_eq!(v, Value::Option(None));
    // cwd() is the process working directory, unwrapped via `?`.
    let v = e
        .run(r#"fn go(): result<str, str> { return cwd(); } return go();"#)
        .unwrap();
    let expect = std::env::current_dir()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    assert_eq!(v, Value::Result(Ok(Box::new(Value::Str(expect.into())))));
    let v = e
        .run(r#"if let some(p) = env("PATH") { return p.len() > 0; } return false;"#)
        .unwrap();
    assert_eq!(v, Value::Bool(true));
    let v = e
        .run(r#"let t0: int = now_ms(); sleep_ms(1); return now_ms() >= t0;"#)
        .unwrap();
    assert_eq!(v, Value::Bool(true));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn exec_failures_are_result_errors() {
    let root = temp_root("exec");
    let mut e = engine(&root);
    let v = e
        .run(r#"fn go(): result<str, str> { return exec(["definitely-not-a-real-program-xyz123"]); } return go();"#)
        .unwrap();
    match v {
        Value::Result(Err(m)) => match *m {
            Value::Str(s) => assert!(s.contains("exec"), "{s}"),
            other => panic!("expected string error, got {other:?}"),
        },
        other => panic!("expected Err result, got {other:?}"),
    }
    let v = e
        .run(r#"fn go(): result<str, str> { return exec([]); } return go();"#)
        .unwrap();
    match v {
        Value::Result(Err(m)) => match *m {
            Value::Str(s) => assert!(s.contains("empty command"), "{s}"),
            other => panic!("expected string error, got {other:?}"),
        },
        other => panic!("expected Err result, got {other:?}"),
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[cfg(windows)]
#[test]
fn exec_success_captures_stdout() {
    let root = temp_root("execok");
    let mut e = engine(&root);
    let v = e
        .run(r#"fn go(): result<str, str> { return exec(["cmd", "/c", "echo", "hello-io"]); } return go();"#)
        .unwrap();
    match v {
        Value::Result(Ok(s)) => match *s {
            Value::Str(s) => assert!(s.contains("hello-io"), "{s}"),
            other => panic!("expected string, got {other:?}"),
        },
        other => panic!("expected Ok result, got {other:?}"),
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[cfg(windows)]
#[test]
fn exec_lines_streams_output() {
    use std::sync::{Arc, Mutex};
    let root = temp_root("execlines");
    let mut e = engine(&root);
    let printed = Arc::new(Mutex::new(Vec::<String>::new()));
    let sink = printed.clone();
    e.on_print(move |line| sink.lock().unwrap().push(line.to_string()));
    // Three lines, delivered to the script closure one by one.
    let code = e
        .run(r#"return exec_lines(["cmd", "/c", "echo alpha & echo beta & echo gamma"], |out, err| print(str(out).trim()));"#)
        .unwrap();
    assert_eq!(code, Value::Result(Ok(Box::new(Value::Int(0)))));
    assert_eq!(*printed.lock().unwrap(), ["alpha", "beta", "gamma"]);

    // ANSI escapes are passed through unchanged for callers that want
    // colored child output (for Cargo, opt into it with `--color always`).
    printed.lock().unwrap().clear();
    e.run(r#"return exec_lines(["cmd", "/c", "echo \e[31mred\e[0m"], |out, err| print(out));"#)
        .unwrap();
    assert_eq!(*printed.lock().unwrap(), ["\u{1b}[31mred\u{1b}[0m"]);

    // A failing program reports its exit code and stderr.
    let v = e
        .run(r#"return exec_lines(["cmd", "/c", "exit", "3"], |out, err| {});"#)
        .unwrap();
    match v {
        Value::Result(Err(m)) => match *m {
            Value::Str(s) => assert!(s.contains("exit code 3"), "{s}"),
            other => panic!("expected string error, got {other:?}"),
        },
        other => panic!("expected Err result, got {other:?}"),
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[cfg(windows)]
#[test]
fn exec_lines_streams_stderr_too() {
    use std::sync::{Arc, Mutex};
    let root = temp_root("execlines-stderr");
    let mut e = engine(&root);
    let printed = Arc::new(Mutex::new(Vec::<String>::new()));
    let sink = printed.clone();
    e.on_print(move |line| sink.lock().unwrap().push(line.to_string()));

    // Cargo writes much of its progress to stderr. Keep the child alive
    // after writing so this exercises the streaming path, not exit-time output.
    e.run(
        r#"return exec_lines(["cmd", "/c", "echo cargo-progress 1>&2 & ping -n 3 127.0.0.1 >nul"], |out, err| print("out=[{}] err=[{}]", str(out).trim(), str(err).trim()));"#,
    )
    .unwrap();
    assert_eq!(*printed.lock().unwrap(), ["out=[] err=[cargo-progress]"]);
    let _ = std::fs::remove_dir_all(&root);
}

#[cfg(windows)]
#[test]
fn exec_detached_and_kill_process() {
    let root = temp_root("detached");
    let mut e = engine(&root);
    // A detached child returns its pid immediately and keeps running
    // (ping.exe: a harmless target that nothing else in the test needs).
    let v = e
        .run(r#"return exec_detached(["ping", "-n", "20", "127.0.0.1"]);"#)
        .unwrap();
    let Value::Result(Ok(pid)) = v else {
        panic!("expected ok pid, got {v:?}");
    };
    let Value::Int(pid) = *pid else {
        panic!("expected int pid");
    };
    assert!(pid > 0);
    // Killing by image name finds it, and a second kill finds nothing.
    let v = e.run(r#"return kill_process("ping.exe");"#).unwrap();
    assert_eq!(v, Value::Result(Ok(Box::new(Value::Bool(true)))));
    let v = e.run(r#"return kill_process("ping.exe");"#).unwrap();
    assert_eq!(v, Value::Result(Ok(Box::new(Value::Bool(false)))));
    // Errors are result errors, not panics.
    let v = e.run(r#"return exec_detached([]);"#).unwrap();
    match v {
        Value::Result(Err(m)) => match *m {
            Value::Str(s) => assert!(s.contains("empty command"), "{s}"),
            other => panic!("expected string error, got {other:?}"),
        },
        other => panic!("expected Err result, got {other:?}"),
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn copy_move_info_touch_and_temp_paths() {
    let root = temp_root("fastops");
    std::fs::write(root.join("bin.dat"), [0u8, 255, 254, 10]).unwrap();
    std::fs::create_dir_all(root.join("src/nested")).unwrap();
    std::fs::write(root.join("src/top.txt"), "top").unwrap();
    std::fs::write(root.join("src/nested/deep.bin"), [9u8, 8, 7]).unwrap();

    let mut e = engine(&root);
    let v = e
        .run(
            r#"
            fn go(): result<json, str> {
                copy_file("bin.dat", "copy.dat")?;
                copy_dir("src", "dst")?;
                move_path("copy.dat", "moved.dat")?;
                return file_info("moved.dat")?;
            }
            return go();
            "#,
        )
        .unwrap();
    let info = match v {
        Value::Result(Ok(info)) => info,
        other => panic!("expected Ok file_info, got {other:?}"),
    };
    let Value::Object(info) = *info else {
        panic!("expected file_info object");
    };
    assert_eq!(info.fields.get("size"), Some(&Value::Int(4)));
    assert_eq!(info.fields.get("is_dir"), Some(&Value::Bool(false)));
    assert!(matches!(
        info.fields.get("modified_ms"),
        Some(Value::Int(ms)) if *ms > 0
    ));
    assert_eq!(
        std::fs::read(root.join("moved.dat")).unwrap(),
        [0, 255, 254, 10]
    );
    assert!(!root.join("copy.dat").exists());
    assert_eq!(std::fs::read(root.join("dst/top.txt")).unwrap(), b"top");
    assert_eq!(
        std::fs::read(root.join("dst/nested/deep.bin")).unwrap(),
        [9, 8, 7]
    );

    let v = e
        .run(
            r#"
            fn go(): result<bool, str> {
                touch("src/top.txt")?;
                touch("created.txt")?;
                return file_exists("created.txt") && !is_dir("created.txt");
            }
            return go();
            "#,
        )
        .unwrap();
    assert_eq!(v, Value::Result(Ok(Box::new(Value::Bool(true)))));
    assert_eq!(std::fs::read(root.join("src/top.txt")).unwrap(), b"top");
    assert_eq!(std::fs::read(root.join("created.txt")).unwrap(), b"");

    let v = e
        .run(
            r#"
            fn go(): result<bool, str> {
                let a: str = temp_dir()?;
                let b: str = temp_dir()?;
                let f: str = temp_file()?;
                return a != b && is_dir(a) && is_dir(b) && file_exists(f) && !is_dir(f);
            }
            return go();
            "#,
        )
        .unwrap();
    assert_eq!(v, Value::Result(Ok(Box::new(Value::Bool(true)))));

    let v = e
        .run(
            r#"
            fn go(): result<bool, str> {
                if let some(p) = which("git") {
                    return p.len() > 0;
                }
                return false;
            }
            return go();
            "#,
        )
        .unwrap();
    assert_eq!(v, Value::Result(Ok(Box::new(Value::Bool(true)))));
    let v = e
        .run(r#"return which("definitely-not-a-real-program-xyz123");"#)
        .unwrap();
    assert_eq!(v, Value::Option(None));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn exit_is_opt_in() {
    // A plain engine knows no `exit` (and no other IO fn either).
    let e = Engine::new().run("exit(1);").unwrap_err();
    assert!(e.message.contains("unknown function `exit`"), "{e}");
}

#[test]
fn cli_binary_runs_io_scripts_with_args_and_stdin() {
    let root = temp_root("cli");
    let out_file = root.join("out.txt");
    let script_path = root.join("script.ntek");
    let target_lit = format!("{:?}", out_file.to_string_lossy());
    let source = format!(
        r#"
fn go(): result<bool, str> {{
    write_file({target_lit}, "from-cli")?;
    print("file: {{}}", read_file({target_lit})?);
    eprint("warn-line");
    print("arg: {{}}", args()[0]);
    if let some(line) = read_line() {{ print("line: {{}}", line); }}
    return true;
}}
return go();
"#
    );
    std::fs::write(&script_path, source).unwrap();

    let mut child = Command::new(env!("CARGO_BIN_EXE_ntek"))
        .args(["run", script_path.to_str().unwrap(), "hello"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    {
        use std::io::Write;
        let stdin = child.stdin.as_mut().unwrap();
        let _ = stdin.write_all(b"typed-line\n");
    }
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stderr).contains("warn-line"));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("file: from-cli"), "{stdout}");
    assert!(stdout.contains("arg: hello"), "{stdout}");
    assert!(stdout.contains("line: typed-line"), "{stdout}");
    assert_eq!(std::fs::read_to_string(&out_file).unwrap(), "from-cli");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn cli_dump_hosts_prints_io_declarations() {
    let output = Command::new(env!("CARGO_BIN_EXE_ntek"))
        .arg("dump-hosts")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = String::from_utf8_lossy(&output.stdout);
    let v = Value::from_json(&text).unwrap();
    let Value::Vec(items) = v else {
        panic!("expected declaration array, got {text}");
    };
    let find = |name: &str| {
        items
            .iter()
            .find(|it| it.get("name").and_then(Value::as_str) == Some(name))
            .unwrap_or_else(|| panic!("`{name}` missing from dump-hosts output: {text}"))
    };
    assert_eq!(
        find("read_file").get("ret").and_then(Value::as_str),
        Some("result<str, str>")
    );
    assert_eq!(
        find("exec").get("ret").and_then(Value::as_str),
        Some("result<str, str>")
    );
    assert!(find("exit").get("ret").and_then(Value::as_str) == Some("void"));
    assert!(
        find("write_file")
            .get("params")
            .and_then(Value::as_array)
            .is_some_and(|p| p.len() == 2)
    );
}

#[test]
fn cli_check_prints_all_errors() {
    let root = temp_root("cli-check-all");
    let script = root.join("bad.ntek");
    std::fs::write(
        &script,
        "fn a(): int { return \"x\"; }\nfn b(): int { return \"y\"; }\n",
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_ntek"))
        .args(["check", script.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(stderr.matches("type error").count(), 2, "{stderr}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn cli_shebang_limit_flag_applies_without_cli_options() {
    // `--untrusted` on the shebang line tightens the step budget:
    // this loop fits the default limits but not the untrusted ones.
    let root = temp_root("shebang-flag");
    let body = "let i: int = 0;\nwhile i < 400000 { i += 1; }\nprint(\"done\");\n";

    let flagged = root.join("flagged.ntek");
    std::fs::write(&flagged, format!("#!/usr/bin/env ntek --untrusted\n{body}")).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_ntek"))
        .args(["run", flagged.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        !out.status.success(),
        "untrusted step limit should stop the loop, stdout: {}",
        String::from_utf8_lossy(&out.stdout)
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("step"),
        "stderr should name the step limit: {stderr}"
    );

    let plain = root.join("plain.ntek");
    std::fs::write(&plain, body).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_ntek"))
        .args(["run", plain.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stdout).contains("done"));

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn exec_with_stdin_cwd_and_env() {
    let root = temp_root("exec-with");
    let child = root.join("child.ntek");
    std::fs::write(
        &child,
        "fn go(): result<str, str> {\n\
         let line: str = match read_line() { some(s) => s, none => \"<eof>\", };\n\
         let here: str = cwd()?;\n\
         let marker: str = match env(\"NTK_TEST_X\") { some(v) => v, none => \"<unset>\", };\n\
         return ok(format(\"in={line} cwd={here} env={marker}\"));\n\
         }\n\
         print(go());\n",
    )
    .unwrap();
    let exe_lit = format!("{:?}", env!("CARGO_BIN_EXE_ntek"));
    let child_lit = format!("{:?}", child.to_string_lossy());
    let v = run_with_io(
        &root,
        &format!(
            "return exec_with([{exe_lit}, \"run\", {child_lit}], \
             {{stdin: \"hello\\n\", cwd: \".\", env: {{NTK_TEST_X: \"yes42\"}}}});"
        ),
    )
    .unwrap();
    let out = match v {
        Value::Result(Ok(s)) => match *s {
            Value::Str(s) => s,
            other => panic!("expected stdout string, got {other:?}"),
        },
        other => panic!("expected ok(stdout), got {other:?}"),
    };
    assert!(out.contains("in=hello"), "{out}");
    assert!(out.contains("env=yes42"), "{out}");
    let norm = |s: &str| s.replace('\\', "/");
    assert!(
        norm(&out).contains(&norm(&root.to_string_lossy())),
        "cwd should be the IO root: {out} vs {root:?}"
    );

    // Empty opts and null opts behave like plain exec.
    for opts in ["{}", "null"] {
        let v = run_with_io(
            &root,
            &format!("return exec_with([\"git\", \"--version\"], {opts});"),
        )
        .unwrap();
        assert!(matches!(v, Value::Result(Ok(_))), "{opts}: {v:?}");
    }

    // Unknown option keys are rejected (as an err value).
    let v = run_with_io(
        &root,
        "return exec_with([\"git\", \"--version\"], {bogus: 1});",
    )
    .unwrap();
    match v {
        Value::Result(Err(m)) => match *m {
            Value::Str(msg) => {
                assert!(msg.contains("unknown option `bogus`"), "{msg}")
            }
            other => panic!("expected err string, got {other:?}"),
        },
        other => panic!("expected err value, got {other:?}"),
    }

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn path_helpers() {
    let root = temp_root("paths");
    let v = run_with_io(
        &root,
        "fn go(): result<str, str> { return ok(format(\"{}|{}|{}|{}|{}|{}\", \
         path_join([\"a\", \"b\", \"c.txt\"]), path_dirname(\"a/b/c.txt\"), \
         path_basename(\"a/b/c.txt\"), path_ext(\"archive.tar.gz\"), \
         path_with_ext(\"a/b.txt\", \"md\"), path_with_ext(\"a/b\", \".txt\"))); }\n\
         return go();",
    )
    .unwrap();
    assert_eq!(
        v,
        Value::Result(Ok(Box::new(Value::Str(
            "a/b/c.txt|a/b|c.txt|gz|a/b.md|a/b.txt".into()
        ))))
    );

    let v = run_with_io(
        &root,
        "fn go(): result<str, str> { return ok(format(\"{}|{}|{}|\", \
         path_dirname(\"c.txt\"), path_basename(\"\"), path_ext(\".hidden\"))); }\n\
         return go();",
    )
    .unwrap();
    assert_eq!(v, Value::Result(Ok(Box::new(Value::Str("|||".into())))));

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn glob_patterns() {
    let root = temp_root("glob");
    for (rel, text) in [
        ("a.txt", "a"),
        ("b.md", "b"),
        ("sub/c.txt", "c"),
        ("sub/deep/d.txt", "d"),
    ] {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, text).unwrap();
    }
    let glob = |pat: &str| {
        let v = run_with_io(&root, &format!("return glob(\"{pat}\");")).unwrap();
        match v {
            Value::Result(Ok(list)) => match *list {
                Value::Vec(items) => items
                    .iter()
                    .map(|it| match it {
                        Value::Str(s) => s.clone(),
                        other => panic!("expected str path, got {other:?}"),
                    })
                    .collect::<Vec<_>>(),
                other => panic!("expected vec, got {other:?}"),
            },
            other => panic!("glob failed: {other:?}"),
        }
    };
    assert_eq!(glob("*.txt"), ["a.txt"]);
    assert_eq!(glob("?.txt"), ["a.txt"]);
    assert_eq!(glob("**/*.txt"), ["a.txt", "sub/c.txt", "sub/deep/d.txt"]);
    assert_eq!(glob("sub/*.txt"), ["sub/c.txt"]);
    assert_eq!(glob("sub/**"), ["sub", "sub/deep"]);
    assert!(glob("none*.xyz").is_empty());

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn iso_date_helpers() {
    let root = temp_root("iso");
    let run_str = |src: &str| match run_with_io(&root, src).unwrap() {
        Value::Str(s) => s,
        other => panic!("expected str, got {other:?}"),
    };
    let run_opt = |src: &str| match run_with_io(&root, src).unwrap() {
        Value::Option(o) => o.map(|b| match *b {
            Value::Int(n) => n,
            other => panic!("expected int, got {other:?}"),
        }),
        other => panic!("expected option, got {other:?}"),
    };

    assert_eq!(run_str("return format_iso(0);"), "1970-01-01T00:00:00.000Z");
    assert_eq!(
        run_opt("return parse_iso(\"2026-01-01T00:00:00Z\");"),
        Some(1767225600000)
    );
    assert_eq!(
        run_opt("return parse_iso(\"1970-01-01T01:00:00+01:00\");"),
        Some(0)
    );
    assert_eq!(
        run_opt("return parse_iso(\"2024-02-29T12:00:00.5Z\");"),
        Some(1709208000500)
    );
    assert_eq!(run_opt("return parse_iso(\"2023-02-29T00:00:00Z\");"), None);
    assert_eq!(run_opt("return parse_iso(\"garbage\");"), None);
    assert_eq!(
        run_opt("return parse_iso(format_iso(1767225600123));"),
        Some(1767225600123)
    );
    // now_iso shape: YYYY-MM-DDTHH:MM:SS.sssZ (24 chars)
    assert_eq!(
        run_str("return format(\"{}\", now_iso().len() == 24 && now_iso().ends_with(\"Z\"));"),
        "true"
    );
    let _ = std::fs::remove_dir_all(&root);
}
