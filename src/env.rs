//! Runtime environment: a stack of lexical scopes (spec §12).
//!
//! Function calls open a *frame*: inside it, lookups see the frame's own
//! scopes plus the global scope, never the caller's locals.

use std::collections::HashMap;

use crate::error::{Error, Result};
use crate::value::Value;

#[derive(Debug, Clone)]
pub struct Binding {
    pub value: Value,
    /// `let` => true, `const` => false.
    pub mutable: bool,
}

#[derive(Debug)]
pub struct Env {
    scopes: Vec<HashMap<String, Binding>>,
    /// Index into `scopes` where each active call frame begins.
    frame_starts: Vec<usize>,
}

impl Default for Env {
    fn default() -> Self {
        Self::new()
    }
}

impl Env {
    pub fn new() -> Self {
        Self {
            scopes: vec![HashMap::new()],
            frame_starts: Vec::new(),
        }
    }

    fn frame_start(&self) -> usize {
        self.frame_starts.last().copied().unwrap_or(0)
    }

    /// Begin a call frame (with one fresh scope for parameters).
    pub fn enter_frame(&mut self) {
        self.frame_starts.push(self.scopes.len());
        self.scopes.push(HashMap::new());
    }

    /// Discard the current call frame and every scope opened inside it.
    pub fn exit_frame(&mut self) {
        if let Some(start) = self.frame_starts.pop() {
            self.scopes.truncate(start);
        }
    }

    /// True when execution is directly at the top level (the single
    /// global scope is innermost): top-level declarations are stored
    /// under their canonical module-qualified key there.
    pub fn at_global(&self) -> bool {
        self.scopes.len() == 1 && self.frame_starts.is_empty()
    }

    pub fn push_scope(&mut self) {
        self.scopes.push(HashMap::new());
    }

    /// Never pops the first scope of the current frame (or the global scope).
    pub fn pop_scope(&mut self) {
        if self.scopes.len() > self.frame_start() + 1 {
            self.scopes.pop();
        }
    }

    /// Declare in the innermost scope. Returns `false` on a duplicate in that
    /// same scope (shadowing outer scopes is allowed).
    pub fn declare(&mut self, name: &str, value: Value, mutable: bool) -> bool {
        let Some(scope) = self.scopes.last_mut() else {
            return false;
        };
        if scope.contains_key(name) {
            return false;
        }
        scope.insert(name.to_string(), Binding { value, mutable });
        true
    }

    /// Declare in the global scope (`scopes[0]`) regardless of the current
    /// frame. Used to seed `@global` bindings. Returns `false` if the
    /// name is already declared globally.
    pub fn declare_global(&mut self, name: &str, value: Value, mutable: bool) -> bool {
        let Some(scope) = self.scopes.first_mut() else {
            return false;
        };
        if scope.contains_key(name) {
            return false;
        }
        scope.insert(name.to_string(), Binding { value, mutable });
        true
    }

    /// Index of the scope that holds `name`, honouring frame boundaries.
    fn find_scope(&self, name: &str) -> Option<usize> {
        let start = self.frame_start();
        for i in (start..self.scopes.len()).rev() {
            if self.scopes[i].contains_key(name) {
                return Some(i);
            }
        }
        if start > 0 && self.scopes[0].contains_key(name) {
            return Some(0);
        }
        None
    }

    pub fn get(&self, name: &str) -> Option<&Value> {
        let i = self.find_scope(name)?;
        self.scopes[i].get(name).map(|b| &b.value)
    }

    /// All currently visible bindings (globals overridden by the current
    /// frame's scopes, innermost last) — a closure capture snapshot.
    pub fn snapshot(&self) -> Vec<(String, Value, bool)> {
        let mut out: Vec<(String, Value, bool)> = Vec::new();
        fn put(out: &mut Vec<(String, Value, bool)>, name: &String, b: &Binding) {
            if let Some(i) = out.iter().position(|(n, _, _)| n == name) {
                out.remove(i);
            }
            out.push((name.clone(), b.value.clone(), b.mutable));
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
        self.scopes[i].get_mut(name)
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
