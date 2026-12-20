//! Resource limits for running scripts.
//!
//! Every limit turns "script misbehaves" into a normal [`Error`](crate::Error)
//! instead of a hang, a crash or an out-of-memory kill.
//!
//! Not covered: there is no global memory cap. The per-value limits below
//! bound each string, collection and nesting level, but a script can still
//! allocate many of them. For hard guarantees on untrusted code also run it in
//! a separate process with OS limits.
//!
//! Native stack: deep script recursion and deeply nested source use the
//! native stack. The defaults assume a stack of at least
//! [`RECOMMENDED_STACK_BYTES`]; the `ntek` and `ntek-lsp` binaries and the
//! tests run on a thread of that size.

use std::time::Duration;

/// Stack size to give the thread that runs scripts (virtual memory, committed lazily).
pub const RECOMMENDED_STACK_BYTES: usize = 64 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Limits {
    /// Statements + expressions evaluated (also counts every loop iteration).
    pub max_steps: Option<u64>,
    /// Wall-clock time per `run` / `call_fn`, checked every 1024 steps.
    pub max_duration: Option<Duration>,
    /// Nested script function calls.
    pub max_call_depth: usize,
    /// Bytes in any string a script builds (concatenation, templates, serialize).
    pub max_string_len: usize,
    /// Items in a vec (via `push`) and keys in a json object.
    pub max_collection_len: usize,
    /// Nesting of arrays / objects / options inside each other.
    pub max_value_depth: usize,
    /// Total bytes passed to `print` during one run.
    pub max_output_bytes: usize,
    /// Size of the script source.
    pub max_source_len: usize,
    /// Nesting of the source (parentheses, blocks, long operator chains, ...).
    pub max_nesting: usize,
    /// Maximum number of concurrently running spawned tasks
    /// (`spawn` / `thread::spawn`) per run, across all nesting levels.
    pub max_threads: usize,
}

impl Default for Limits {
    /// Safe for scripts you wrote yourself: stops runaway loops and
    /// recursion, with generous room for real work.
    fn default() -> Self {
        Self {
            max_steps: Some(10_000_000),
            max_duration: None,
            max_call_depth: 128,
            max_string_len: 16 * 1024 * 1024,
            max_collection_len: 1_000_000,
            max_value_depth: 64,
            max_output_bytes: 16 * 1024 * 1024,
            max_source_len: 4 * 1024 * 1024,
            max_nesting: 200,
            max_threads: 16,
        }
    }
}

impl Limits {
    /// For scripts you do not control: small budgets and a time limit.
    pub fn untrusted() -> Self {
        Self {
            max_steps: Some(1_000_000),
            max_duration: Some(Duration::from_secs(1)),
            max_call_depth: 64,
            max_string_len: 256 * 1024,
            max_collection_len: 10_000,
            max_value_depth: 32,
            max_output_bytes: 64 * 1024,
            max_source_len: 256 * 1024,
            max_nesting: 100,
            max_threads: 4,
        }
    }

    /// No step or time budget and very large data limits. The limits that
    /// protect the native stack (call depth, nesting, value depth) stay.
    pub fn unlimited() -> Self {
        Self {
            max_steps: None,
            max_duration: None,
            max_string_len: usize::MAX,
            max_collection_len: usize::MAX,
            max_output_bytes: usize::MAX,
            max_source_len: usize::MAX,
            max_threads: usize::MAX,
            ..Self::default()
        }
    }
}
