//! # ntek
//!
//! A small, statically typed, Rust-inspired scripting language for embedding
//! in Rust applications. See `docs/language-specification-v0_2.md`.
//!
//! Pipeline: `source -> Lexer -> Parser -> type checker -> tree-walking interpreter`.
//!
//! ```no_run
//! use ntek::Engine;
//!
//! let mut engine = Engine::new();
//! engine.register_fn("add", |a: i64, b: i64| a + b);
//! let result = engine.run("let x: int = add(1, 2); print(\"%\", x);");
//! ```

pub mod ast;
pub mod check;
pub mod convert;
pub mod engine;
pub mod env;
pub mod error;
pub mod host;
pub mod interp;
pub mod json;
pub mod lexer;
pub mod limits;
pub mod lsp;
pub mod parser;
pub mod span;
pub mod stdlib;
pub mod token;
pub mod types;
pub mod value;

pub use convert::{FromValue, IntoValue, Typed};
pub use engine::{Engine, Script};
pub use error::{Error, ErrorKind, Result};
pub use limits::Limits;
pub use types::Type;
pub use value::Value;
