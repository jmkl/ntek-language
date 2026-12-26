use ntek::{Engine, IoOptions, Value, host::Callback, ntek_fn, reg, register_io_fns};
use std::io::{self, Write};
use std::path::Path;

/// Calls the script closure `f` for every item.
#[ntek_fn]
fn for_each(items: Vec<Value>, mut f: Callback) -> Result<(), ntek::Error> {
    for item in items {
        f.call(vec![item])?;
    }
    Ok(())
}

/// Calls the script closure `f` for every item.
#[ntek_fn]
fn lprint(str: String) {
    print!("\r\x1B[2K{}", str);
    _ = io::stdout().flush();
}

fn main() -> Result<(), ntek::Error> {
    let mut engine = Engine::new();
    engine.register_fn("config", |_: String, payload: Value| {
        println!("payload {}", payload.to_json().unwrap_or_default());
    });
    engine.register(reg![for_each, lprint]);
    _ = engine.write_host_manifest(Path::new("examples/hello_embed/ntek-lsp.json"));
    register_io_fns(
        &mut engine,
        IoOptions {
            fs_root: None,
            args: std::env::args().skip(2).collect(),
            allow_exit: true,
            allow_exec: true,
        },
    );
    engine.run(include_str!("hello_embed.ntek"))?;
    Ok(())
}
