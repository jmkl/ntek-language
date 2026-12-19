mod common;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use common::{lines, run_with};
use ntek::{Engine, ErrorKind};

fn load(name: &str, _importer: &str) -> Result<String, String> {
    let source = match name {
        "math" => {
            "const BASE = 10;\n\
             fn double(x: int): int { return x * 2; }\n\
             enum Op { Add, Sub }\n\
             json Point = { x: int, y: int };\n"
        }
        "util::strings" => {
            "import math;\n\
             fn shout(s: str): str { return format(\"{s}!\"); }\n\
             fn base(): int { return BASE; }\n"
        }
        "cycle_a" => "import cycle_b;\nfn a() { }\n",
        "cycle_b" => "import cycle_a;\nfn b() { }\n",
        "noisy" => "print(\"side effect\");\n",
        "broken" => "fn f(): int { return \"s\"; }\n",
        "dup" => "fn double(x: int): int { return x; }\n",
        other => return Err(format!("no module `{other}`")),
    };
    Ok(source.to_string())
}

fn engine() -> Engine {
    let mut engine = Engine::new();
    engine.set_module_loader(load);
    engine
}

#[test]
fn modules_share_functions_types_enums_and_constants() {
    let out = run_with(
        r#"
        import math;
        import util::strings;

        print("{}", double(21));
        print(shout("hi"));
        print("{}", BASE + 1);
        let p: Point = { x: 1, y: 2 };
        print("{} {}", p.x, p.y);
        let op = Op::Sub;
        match op { Op::Add => print("add"), Op::Sub => print("sub") }
        print("{}", base());
        "#,
        |e| {
            e.set_module_loader(load);
        },
    )
    .unwrap()
    .1;
    // `math` is imported twice (directly and through util::strings) but loaded once
    assert_eq!(out, ["42", "hi!", "11", "1 2", "sub", "10"]);
}

#[test]
fn import_problems_are_errors() {
    let e = engine().compile("import cycle_a;").unwrap_err();
    assert_eq!(e.kind, ErrorKind::Parse);
    assert!(
        e.message
            .contains("import cycle: cycle_a -> cycle_b -> cycle_a"),
        "{e}"
    );

    let e = engine().compile("import nope;").unwrap_err();
    assert!(
        e.message.contains("cannot import `nope`: no module `nope`"),
        "{e}"
    );

    let e = Engine::new().compile("import x;").unwrap_err();
    assert!(e.message.contains("no module loader"), "{e}");

    let e = engine().compile("fn f() { import math; }").unwrap_err();
    assert_eq!(e.kind, ErrorKind::Type);
    assert!(e.message.contains("top level"), "{e}");
}

#[test]
fn modules_can_only_contain_declarations() {
    let e = engine().compile("import noisy;").unwrap_err();
    assert_eq!(e.kind, ErrorKind::Parse);
    assert!(e.message.contains("a module can only contain"), "{e}");
    assert_eq!(e.module.as_ref().map(|m| m.0.as_str()), Some("noisy"));
}

#[test]
fn errors_inside_a_module_name_the_module() {
    let e = engine().compile("import broken;").unwrap_err();
    assert_eq!(e.kind, ErrorKind::Type);
    let (name, text) = e.module.clone().expect("the error should carry its module");
    assert_eq!(name, "broken");
    assert!(text.contains("return"));
    let shown = e.render("import broken;", "main.ntek");
    assert!(shown.starts_with("broken:1:"), "{shown}");

    // a clash between two modules is reported where the second one defines it
    let e = engine().compile("import math; import dup;").unwrap_err();
    assert!(e.message.contains("`double` is already declared"), "{e}");
    assert_eq!(e.module.as_ref().map(|m| m.0.as_str()), Some("dup"));
}

#[test]
fn errors_in_the_main_script_are_unaffected() {
    let src = "import math;\nlet x: str = double(1);";
    let e = engine().compile(src).unwrap_err();
    assert!(e.module.is_none());
    let shown = e.render(src, "main.ntek");
    assert!(shown.starts_with("main.ntek:2:"), "{shown}");
}

#[test]
fn import_works_with_files_next_to_the_script() {
    let dir: PathBuf =
        std::env::temp_dir().join(format!("ntek-import-test-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("lib")).unwrap();
    let write = |name: &str, text: &str| std::fs::write(dir.join(name), text).unwrap();
    write(
        "main.ntek",
        "import helper;\nimport lib::util;\nprint(\"{} {}\", twice(4), util_name());\n",
    );
    write("helper.ntek", "fn twice(x: int): int { return x * 2; }\n");
    write(
        "lib/util.ntek",
        "fn util_name(): str { return \"util\"; }\n",
    );
    write("bad_main.ntek", "import bad;\n");
    write("bad.ntek", "fn f(): int { return \"x\"; }\n");
    write("ghost_main.ntek", "import ghost;\n");

    let out = Arc::new(Mutex::new(Vec::<String>::new()));
    let sink = Arc::clone(&out);
    let mut engine = Engine::new();
    engine.on_print(move |line| sink.lock().unwrap().push(line.to_string()));
    engine.run_file(&dir.join("main.ntek")).unwrap();
    assert_eq!(*out.lock().unwrap(), ["8 util"]);

    let e = engine.compile_file(&dir.join("bad_main.ntek")).unwrap_err();
    assert_eq!(e.module.as_ref().map(|m| m.0.as_str()), Some("bad"));

    let e = engine
        .compile_file(&dir.join("ghost_main.ntek"))
        .unwrap_err();
    assert!(e.message.contains("cannot import `ghost`"), "{e}");

    let e = engine
        .compile_file(&dir.join("does_not_exist.ntek"))
        .unwrap_err();
    assert!(e.message.contains("cannot read"), "{e}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn nested_imports_resolve_next_to_the_importing_module() {
    // main.ntek -> apps::photoshop -> script: `script.ntek` sits next to
    // `photoshop.ntek`, not next to the root script.
    let dir: PathBuf =
        std::env::temp_dir().join(format!("ntek-nested-import-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("apps")).unwrap();
    std::fs::write(
        dir.join("main.ntek"),
        "import apps::photoshop;\nprint(\"{}\", photoshop());\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("apps/photoshop.ntek"),
        "import script;\nfn photoshop(): int { return script_val(); }\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("apps/script.ntek"),
        "fn script_val(): int { return 7; }\n",
    )
    .unwrap();

    let out = Arc::new(Mutex::new(Vec::<String>::new()));
    let sink = Arc::clone(&out);
    let mut engine = Engine::new();
    engine.set_module_fallback_dirs(vec![]);
    engine.on_print(move |line| sink.lock().unwrap().push(line.to_string()));
    engine.run_file(&dir.join("main.ntek")).unwrap();
    assert_eq!(*out.lock().unwrap(), ["7"]);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn global_module_dir_is_the_fallback_after_the_script_dir() {
    let base = std::env::temp_dir().join(format!("ntek-global-test-{}", std::process::id()));
    let script_dir = base.join("scripts");
    let global_dir = base.join("global");
    std::fs::create_dir_all(&script_dir).unwrap();
    std::fs::create_dir_all(&global_dir).unwrap();

    let write = |dir: &PathBuf, name: &str, text: &str| {
        std::fs::write(dir.join(name), text).unwrap()
    };
    write(&global_dir, "globonly.ntek", "fn glob_val(): int { return 7; }\n");
    write(&script_dir, "shadow.ntek", "fn shadow_val(): int { return 1; }\n");
    write(&global_dir, "shadow.ntek", "fn shadow_val(): int { return 2; }\n");
    write(
        &script_dir,
        "main.ntek",
        "import globonly;\nimport shadow;\nprint(\"{} {}\", glob_val(), shadow_val());\n",
    );

    let out = Arc::new(Mutex::new(Vec::<String>::new()));
    let sink = Arc::clone(&out);
    let mut engine = Engine::new();
    engine.set_module_fallback_dirs(vec![global_dir]);
    engine.on_print(move |line| sink.lock().unwrap().push(line.to_string()));
    engine.run_file(&script_dir.join("main.ntek")).unwrap();
    // Global-only module resolves; next-to-script module shadows global.
    assert_eq!(*out.lock().unwrap(), ["7 1"]);

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn a_plain_script_still_needs_no_loader() {
    let out = lines("let x = 1; print(\"{x}\");");
    assert_eq!(out, ["1"]);
}
