//! Runtime environment: a stack of lexical scopes (spec §12).
//!
//! Function calls open a *frame*: inside it, lookups see the frame's own
//! scopes plus the global scope, never the caller's locals.
//!
//! Each scope is a flat `Vec` of bindings, scanned from the end. Scopes
//! hold a handful of names in practice (parameters, one `let` or two),
//! so a linear scan over contiguous memory beats hashing a string on
//! every lookup.

use crate::error::{Error, Result};
use crate::value::Value;

#[derive(Debug, Clone)]
pub struct Binding {
    pub value: Value,
    /// `let` => true, `const` => false.
    pub mutable: bool,
}

type Scope = Vec<(String, Binding)>;

fn scope_get<'a>(scope: &'a Scope, name: &str) -> Option<&'a Binding> {
    scope.iter().rev().find(|(n, _)| n == name).map(|(_, b)| b)
}

fn scope_get_mut<'a>(scope: &'a mut Scope, name: &str) -> Option<&'a mut Binding> {
    scope
        .iter_mut()
        .rev()
        .find(|(n, _)| n == name)
        .map(|(_, b)| b)
}

/// How many cleared scopes to keep for reuse.
const SPARE_MAX: usize = 32;

#[derive(Debug)]
pub struct Env {
    scopes: Vec<Scope>,
    /// Index into `scopes` where each active call frame begins.
    frame_starts: Vec<usize>,
    /// Cleared scopes kept for reuse: loop bodies and calls push/pop one
    /// scope constantly, and reusing the allocation avoids an
    /// alloc/free pair each time.
    spare: Vec<Scope>,
}

impl Default for Env {
    fn default() -> Self {
        Self::new()
    }
}

impl Env {
    pub fn new() -> Self {
        Self {
            scopes: vec![Vec::new()],
            frame_starts: Vec::new(),
            spare: Vec::new(),
        }
    }

    /// Keep a finished scope's allocation for reuse (its bindings are
    /// dropped now, as they must be).
    fn recycle(&mut self, mut scope: Scope) {
        scope.clear();
        if self.spare.len() < SPARE_MAX {
            self.spare.push(scope);
        }
    }

    fn frame_start(&self) -> usize {
        self.frame_starts.last().copied().unwrap_or(0)
    }

    /// Begin a call frame (with one fresh scope for parameters).
    pub fn enter_frame(&mut self) {
        self.frame_starts.push(self.scopes.len());
        self.scopes.push(Vec::new());
    }

    /// Discard the current call frame and every scope opened inside it.
    pub fn exit_frame(&mut self) {
        if let Some(start) = self.frame_starts.pop() {
            while self.scopes.len() > start {
                if let Some(scope) = self.scopes.pop() {
                    self.recycle(scope);
                }
            }
        }
    }

    /// True when execution is directly at the top level (the single
    /// global scope is innermost): top-level declarations are stored
    /// under their canonical module-qualified key there.
    pub fn at_global(&self) -> bool {
        self.scopes.len() == 1 && self.frame_starts.is_empty()
    }

    pub fn push_scope(&mut self) {
        let scope = self.spare.pop().unwrap_or_default();
        self.scopes.push(scope);
    }

    /// Drop all but the first `keep` bindings of the innermost scope, so a
    /// loop can reuse its variables' slots on the next pass.
    pub fn truncate_scope(&mut self, keep: usize) {
        if let Some(scope) = self.scopes.last_mut() {
            scope.truncate(keep);
        }
    }

    /// Never pops the first scope of the current frame (or the global scope).
    pub fn pop_scope(&mut self) {
        if self.scopes.len() > self.frame_start() + 1 {
            if let Some(scope) = self.scopes.pop() {
                self.recycle(scope);
            }
        }
    }

    /// Declare in the innermost scope. A duplicate name in the same
    /// scope shadows the earlier binding (Rust-style `let` shadowing);
    /// the newest binding wins from here on.
    pub fn declare(&mut self, name: &str, value: Value, mutable: bool) {
        if let Some(scope) = self.scopes.last_mut() {
            match scope_get_mut(scope, name) {
                Some(b) => {
                    b.value = value;
                    b.mutable = mutable;
                }
                None => scope.push((name.to_string(), Binding { value, mutable })),
            }
        }
    }

    /// Declare in the global scope (`scopes[0]`) regardless of the current
    /// frame. Used to seed `@global` bindings. Returns `false` if the
    /// name is already declared globally.
    pub fn declare_global(&mut self, name: &str, value: Value, mutable: bool) -> bool {
        let Some(scope) = self.scopes.first_mut() else {
            return false;
        };
        if scope_get(scope, name).is_some() {
            return false;
        }
        scope.push((name.to_string(), Binding { value, mutable }));
        true
    }

    /// Index of the scope that holds `name`, honouring frame boundaries.
    fn find_scope(&self, name: &str) -> Option<usize> {
        let start = self.frame_start();
        for i in (start..self.scopes.len()).rev() {
            if scope_get(&self.scopes[i], name).is_some() {
                return Some(i);
            }
        }
        if start > 0 && scope_get(&self.scopes[0], name).is_some() {
            return Some(0);
        }
        None
    }

    pub fn get(&self, name: &str) -> Option<&Value> {
        let i = self.find_scope(name)?;
        scope_get(&self.scopes[i], name).map(|b| &b.value)
    }

    /// All currently visible bindings (globals overridden by the current
    /// frame's scopes, innermost last) — a closure capture snapshot.
    pub fn snapshot(&self) -> Vec<(String, Value, bool)> {
        let mut out: Vec<(String, Value, bool)> = Vec::new();
        fn put(out: &mut Vec<(String, Value, bool)>, name: &str, b: &Binding) {
            if let Some(i) = out.iter().position(|(n, _, _)| n == name) {
                out.remove(i);
            }
            out.push((name.to_string(), b.value.clone(), b.mutable));
        }
        let start = self.frame_start();
        if start > 0 {
            for (name, b) in &self.scopes[0] {
                put(&mut out, name, b);
            }
        }
        for scope in &self.scopes[start..] {
            for (name, b) in scope {
                put(&mut out, name, b);
            }
        }
        out
    }

    pub fn get_binding_mut(&mut self, name: &str) -> Option<&mut Binding> {
        let i = self.find_scope(name)?;
        scope_get_mut(&mut self.scopes[i], name)
    }

    pub fn assign(&mut self, name: &str, value: Value) -> Result<()> {
        match self.get_binding_mut(name) {
            Some(binding) if binding.mutable => {
                binding.value = value;
                Ok(())
            }
            Some(_) => Err(Error::runtime(
                format!("cannot assign to constant `{name}`"),
                None,
            )),
            None => Err(Error::runtime(format!("undefined variable `{name}`"), None)),
        }
    }
}
