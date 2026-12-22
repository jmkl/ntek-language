//! WezTerm-style configuration, embedded with ntek.
//!
//! Run with: `cargo run --example config`
//!
//! WezTerm loads a Lua file that hands back a config table; the terminal
//! then reads fields, filling in defaults for the ones a user omitted, and
//! falls back to built-in defaults (with a warning) if the config is broken.
//! This is the same pattern with ntek as the config language:
//!
//! 1. the host registers a few helper functions (`log`),
//! 2. it compiles `init.ntek` — a type error or unknown name in the user's
//!     config fails here, before anything runs,
//! 3. it calls the script's `config()` function and decodes the returned
//!     JSON object into a Rust `Config`, defaulting missing fields,
//! 4. on any error it keeps `Config::default()` and reports the problem
//!     instead of panicking — a terminal must still start.
//!
//! A real terminal emulator would then hand the `Config` to its window /
//! font / keybinding machinery where this demo just prints it.

use ntek::{Engine, Error, Value};

#[derive(Debug)]
struct Colors {
    foreground: String,
    background: String,
    cursor: String,
}

#[derive(Debug)]
struct KeyBinding {
    key: String,
    mods: String,
    action: String,
}

#[derive(Debug)]
struct Config {
    font: String,
    font_size: f64,
    color_scheme: String,
    cols: i64,
    rows: i64,
    enable_tab_bar: bool,
    keys: Vec<KeyBinding>,
    colors: Colors,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            font: "monospace".into(),
            font_size: 12.0,
            color_scheme: "default".into(),
            cols: 80,
            rows: 24,
            enable_tab_bar: true,
            keys: Vec::new(),
            colors: Colors {
                foreground: "#ffffff".into(),
                background: "#000000".into(),
                cursor: "#ffffff".into(),
            },
        }
    }
}

// ---- decoding: JSON object -> Config, with per-field defaults -----------

fn str_field(o: &ntek::value::Object, name: &str) -> Result<Option<String>, Error> {
    match o.fields.get(name) {
        None => Ok(None),
        Some(Value::Str(s)) => Ok(Some(s.to_string())),
        Some(other) => Err(Error::host(format!(
            "config field `{name}`: expected str, got {}",
            other.type_of()
        ))),
    }
}

fn f64_field(o: &ntek::value::Object, name: &str) -> Result<Option<f64>, Error> {
    match o.fields.get(name) {
        None => Ok(None),
        Some(Value::Float(x)) => Ok(Some(*x)),
        Some(Value::Int(n)) => Ok(Some(*n as f64)),
        Some(other) => Err(Error::host(format!(
            "config field `{name}`: expected a number, got {}",
            other.type_of()
        ))),
    }
}

fn i64_field(o: &ntek::value::Object, name: &str) -> Result<Option<i64>, Error> {
    match o.fields.get(name) {
        None => Ok(None),
        Some(Value::Int(n)) => Ok(Some(*n)),
        Some(other) => Err(Error::host(format!(
            "config field `{name}`: expected int, got {}",
            other.type_of()
        ))),
    }
}

fn bool_field(o: &ntek::value::Object, name: &str) -> Result<Option<bool>, Error> {
    match o.fields.get(name) {
        None => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(other) => Err(Error::host(format!(
            "config field `{name}`: expected bool, got {}",
            other.type_of()
        ))),
    }
}

fn config_from_value(value: Value) -> Result<Config, Error> {
    let Value::Object(o) = value else {
        return Err(Error::host(format!(
            "config() must return an object, got {}",
            value.type_of()
        )));
    };
    let d = Config::default();

    let mut colors = Colors {
        ..Config::default().colors
    };
    if let Some(Value::Object(c)) = o.fields.get("colors") {
        if let Some(s) = str_field(c, "foreground")? {
            colors.foreground = s;
        }
        if let Some(s) = str_field(c, "background")? {
            colors.background = s;
        }
        if let Some(s) = str_field(c, "cursor")? {
            colors.cursor = s;
        }
    }

    let mut keys = Vec::new();
    if let Some(Value::Vec(items)) = o.fields.get("keys") {
        for item in items {
            let Value::Object(k) = item else { continue };
            keys.push(KeyBinding {
                key: str_field(k, "key")?.unwrap_or_default(),
                mods: str_field(k, "mods")?.unwrap_or_default(),
                action: str_field(k, "action")?.unwrap_or_default(),
            });
        }
    }

    Ok(Config {
        font: str_field(&o, "font")?.unwrap_or(d.font),
        font_size: f64_field(&o, "font_size")?.unwrap_or(d.font_size),
        color_scheme: str_field(&o, "color_scheme")?.unwrap_or(d.color_scheme),
        cols: i64_field(&o, "cols")?.unwrap_or(d.cols),
        rows: i64_field(&o, "rows")?.unwrap_or(d.rows),
        enable_tab_bar: bool_field(&o, "enable_tab_bar")?.unwrap_or(d.enable_tab_bar),
        keys,
        colors,
    })
}

// ---- main ------------------------------------------------------------------

fn load_config() -> Result<Config, Error> {
    let mut engine = Engine::new();

    // Script -> app: a helper the config script may call while evaluating.
    engine.register_fn("log", |msg: String| {
        eprintln!("[config] {msg}");
    });

    // Compile first: type errors in the user's config surface here.
    let script = engine.compile(include_str!("init.ntek"))?;

    // Then evaluate: call the script's `config()` and decode its JSON.
    let value = engine.call_fn(&script, "config", vec![])?;
    config_from_value(value)
}

fn main() -> Result<(), Error> {
    let config = match load_config() {
        Ok(c) => c,
        Err(e) => {
            // Like WezTerm: a broken config must not stop the terminal.
            eprintln!("config error, using defaults: {e}");
            Config::default()
        }
    };
    println!("{config:#?}");
    for k in &config.keys {
        println!("keybinding: {} {} -> {}", k.mods, k.key, k.action);
    }
    Ok(())
}
