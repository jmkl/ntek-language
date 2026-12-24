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
             fn base(): int { return math::BASE; }\n"
        }
        "cycle_a" => "import cycle_b;\nfn a() { }\n",
        "cycle_b" => "import cycle_a;\nfn b() { }\n",
        "noisy" => "print(\"side effect\");\n",
        "broken" => "fn f(): int { return \"s\"; }\n",
        "dup" => "fn double(x: int): int { return x; }\n",
        "shapes" => {
            "json Point = { x: int, y: int };\n\
             fn Point::area(p: Point): int { return p.x * p.y; }\n"
        }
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

        print("{}", math::double(21));
        print(strings::shout("hi"));
        print("{}", math::BASE + 1);
        let p: math::Point = { x: 1, y: 2 };
        print("{} {}", p.x, p.y);
        let op = math::Op::Sub;
        match op { math::Op::Add => print("add"), math::Op::Sub => print("sub") }
        print("{}", strings::base());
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

    // Two modules may define the same name: qualified calls keep
    // them apart, and the unqualified name is simply unknown.
    let out = run_with(
        r#"import math; import dup; print("{} {}", math::double(1), dup::double(2));"#,
        |e| {
            e.set_module_loader(load);
        },
    )
    .unwrap()
    .1;
    assert_eq!(out, ["2 2"]);
    let e = engine().compile("import math; double(1);").unwrap_err();
    assert!(e.message.contains("unknown function `double`"), "{e}");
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
        "import helper;\nimport lib::util;\nprint(\"{} {}\", helper::twice(4), util::util_name());\n",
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
        "import apps::photoshop;\nprint(\"{}\", photoshop::photoshop());\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("apps/photoshop.ntek"),
        "import script;\nfn photoshop(): int { return script::script_val(); }\n",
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

    let write =
        |dir: &PathBuf, name: &str, text: &str| std::fs::write(dir.join(name), text).unwrap();
    write(
        &global_dir,
        "globonly.ntek",
        "fn glob_val(): int { return 7; }\n",
    );
    write(
        &script_dir,
        "shadow.ntek",
        "fn shadow_val(): int { return 1; }\n",
    );
    write(
        &global_dir,
        "shadow.ntek",
        "fn shadow_val(): int { return 2; }\n",
    );
    write(
        &script_dir,
        "main.ntek",
        "import globonly;\nimport shadow;\nprint(\"{} {}\", globonly::glob_val(), shadow::shadow_val());\n",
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
fn selective_import_brings_bare_names() {
    let out = run_with(
        r#"
        import math::{double, BASE};
        import util::strings;

        print("{}", double(21));
        print("{}", BASE);
        print(strings::base());
        "#,
        |e| {
            e.set_module_loader(load);
        },
    )
    .unwrap()
    .1;
    assert_eq!(out, ["42", "10", "10"]);

    // The module alias itself is not bound by a selective import.
    let e = engine()
        .compile("import math::{double}; math::double(1);")
        .unwrap_err();
    assert!(e.message.contains("unknown function"), "{e}");
}

#[test]
fn selective_import_errors_are_reported_at_the_import() {
    // Unknown item in the target module.
    let e = engine().compile("import math::{nope};").unwrap_err();
    assert!(
        e.message.contains("module `math` has no item `nope`"),
        "{e}"
    );
    // A name the importing file declares itself cannot be shadowed.
    let e = engine()
        .compile("import math::{double}; fn double(x: int): int { return x; }")
        .unwrap_err();
    assert!(e.message.contains("already declared in this file"), "{e}");
    // Duplicate module binding (both bind `strings`).
    let e = engine()
        .compile("import util::strings; import util::strings;")
        .unwrap_err();
    assert!(e.message.contains("already imported in this file"), "{e}");
}

#[test]
fn schema_methods_dispatch_across_modules() {
    // The method is declared in the module; the call site is the root,
    // which only knows the schema through `import`. Dispatch goes by the
    // value's canonical type name, so no extra import is needed.
    let out = run_with(
        r#"
        import shapes;
        let p: shapes::Point = { x: 3, y: 4 };
        print(p.area());
        print(shapes::Point::area(p));
        "#,
        |e| {
            e.set_module_loader(load);
        },
    )
    .unwrap()
    .1;
    assert_eq!(out, ["12", "12"]);
}

#[test]
fn selective_import_of_an_already_loaded_module() {
    // A plain import followed by a selective one (or two selective
    // ones) must still see the module's declaration names.
    let out = run_with(
        r#"
        import math;
        import math::{double};
        print("{} {}", math::double(2), double(3));
        "#,
        |e| {
            e.set_module_loader(load);
        },
    )
    .unwrap()
    .1;
    assert_eq!(out, ["4 6"]);
}

#[test]
fn transitive_imports_are_not_visible_to_the_importer() {
    // util::strings imports math internally; main must not see BASE
    // through it (it never imported math itself).
    let e = engine()
        .compile("import util::strings; print(BASE);")
        .unwrap_err();
    assert!(e.message.contains("undefined variable `BASE`"), "{e}");
}

#[test]
fn a_plain_script_still_needs_no_loader() {
    let out = lines("let x = 1; print(\"{x}\");");
    assert_eq!(out, ["1"]);
}
