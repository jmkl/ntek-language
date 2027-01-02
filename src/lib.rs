//! # ntek
//!
//! A small, statically typed, Rust-inspired scripting language for embedding
//! in Rust applications. See `docs/language-specification.md`.
//!
//! Pipeline: `source -> Lexer -> Parser -> type checker -> tree-walking interpreter`.
//!
//! ```no_run
//! use ntek::Engine;
//!
//! let mut engine = Engine::new();
//! engine.register_fn("add", |a: i64, b: i64| a + b);
//! let result = engine.run("let x: int = add(1, 2); print(\"{}\", x);");
//! ```

// So generated derive code can use `::ntek::...` paths even inside this crate.
extern crate self as ntek;

pub mod ast;
pub mod builtin_docs;
pub mod check;
pub mod convert;
pub mod engine;
pub mod env;
pub mod error;
pub mod format;
pub mod host;
pub mod host_io;
#[cfg(feature = "terminal")]
pub mod host_term;
pub mod interp;
pub mod json;
pub mod lexer;
pub mod limits;
pub mod parser;
pub mod span;
pub mod stdlib;
pub mod token;
pub mod types;
pub mod value;

pub use convert::{FromValue, IntoValue, Typed};
pub use engine::{AbortHandle, Engine, GlobalsHandle, Script, ScriptInner};
pub use error::{Error, ErrorKind, Frame, Result};
pub use host_io::{IoOptions, register_io_fns};
#[cfg(feature = "terminal")]
pub use host_term::register_terminal_fns;
#[doc(hidden)]
pub use json::wrap_field_error;
pub use json::{FromJsonValue, ToJsonValue};
pub use limits::Limits;
#[cfg(feature = "derive")]
pub use ntek_derive::{FromJsonValue, IntoValue, ToJsonValue, ntek_fn, reg, register_all};
pub use types::Type;
pub use value::{Closure, EnumPayload, HostValue, JsValue, TaskInner, Value};
