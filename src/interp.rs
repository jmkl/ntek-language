//! Tree-walking interpreter (spec §1, §4-§12).
//!
//! The checker has already validated the program, so type errors here would
//! be interpreter bugs; they are still reported as runtime errors rather than
//! panics. Real runtime failures: division by zero, integer overflow,
//! out-of-range index, missing dynamic-json field, call-stack overflow.
//!
//! Values are copied on assignment and when passed to functions (no aliasing).

use std::collections::{BTreeMap, HashMap};

use crate::ast::{
    ArmBody, AssignOp, BinaryOp, Block, ElseBranch, Expr, ExprKind, FnDecl, IfCond, IfStmt,
    MatchArm, Pat, PatKind, Pattern, Stmt, StmtKind, TemplatePiece, UnaryOp,
};
use crate::check::{SOFT_BUILTINS, expr_key};
use crate::env::Env;
use crate::error::{Error, Result};
use crate::host::HostRegistry;
use crate::json;
use crate::limits::Limits;
use crate::stdlib;
use std::time::Instant;

use crate::Script;
use crate::span::Span;
use crate::types::Type;
use crate::value::{Object, Value};

/// Control-flow signal from executing a statement.
#[derive(Debug)]
pub enum Flow {
    Normal,
    Return(Value),
}

/// Binding introduced for the duration of a block: (name, value, mutable).
type Binding = (String, Value, bool);

pub struct Interpreter<'a> {
    host: &'a HostRegistry,
    print: &'a dyn Fn(&str),
    script: &'a Script,
    fns: HashMap<&'a str, &'a FnDecl>,
    env: Env,
    depth: usize,
    limits: Limits,
    steps: u64,
    output_bytes: usize,
    started: Option<Instant>,
}

impl<'a> Interpreter<'a> {
    pub fn new(
        host: &'a HostRegistry,
        print: &'a dyn Fn(&str),
        script: &'a Script,
        limits: Limits,
    ) -> Self {
        let mut fns = HashMap::new();
        for stmt in &script.program.items {
            if let StmtKind::Fn(f) = &stmt.kind {
                fns.insert(f.name.name.as_str(), f);
            }
        }
        Self {
            host,
            print,
            script,
            fns,
            env: Env::new(),
            depth: 0,
            limits,
            steps: 0,
            output_bytes: 0,
            started: limits.max_duration.map(|_| Instant::now()),
        }
    }

    // ---- limits -------------------------------------------------------------------

    /// Count one unit of work; fails when the step or time budget is spent.
    fn tick(&mut self, span: Span) -> Result<()> {
        self.steps += 1;
        if let Some(max) = self.limits.max_steps {
            if self.steps > max {
                return Err(Error::runtime(
                    format!("step limit exceeded ({max} steps)"),
                    Some(span),
                ));
            }
        }
        if self.steps % 1024 == 0 {
            if let (Some(limit), Some(started)) = (self.limits.max_duration, self.started) {
                if started.elapsed() > limit {
                    return Err(Error::runtime(
                        format!("time limit exceeded ({} ms)", limit.as_millis()),
                        Some(span),
                    ));
                }
            }
        }
        Ok(())
    }

    fn check_str_len(&self, len: usize, span: Span) -> Result<()> {
        if len > self.limits.max_string_len {
            return Err(Error::runtime(
                format!("string is longer than {} bytes", self.limits.max_string_len),
                Some(span),
            ));
        }
        Ok(())
    }

    fn check_depth(&self, v: &Value, span: Span) -> Result<()> {
        if v.nesting_exceeds(self.limits.max_value_depth) {
            return Err(Error::runtime(
                format!(
                    "value is nested more than {} levels deep",
                    self.limits.max_value_depth
                ),
                Some(span),
            ));
        }
        Ok(())
    }

    /// Run top-level items in order. Function and type declarations are
    /// hoisted. A top-level `return expr;` becomes the script's result.
    pub fn run(&mut self) -> Result<Value> {
        let script = self.script;
        for stmt in &script.program.items {
            if matches!(
                stmt.kind,
                StmtKind::Fn(_) | StmtKind::Object(_) | StmtKind::Enum(_) | StmtKind::Import(_)
            ) {
                continue;
            }
            if let Flow::Return(v) = self.exec_stmt(stmt)? {
                return Ok(v);
            }
        }
        Ok(Value::Void)
    }

    /// Call a script function from the host. Only top-level `let`/`const`
    /// declarations are (re)initialised first; other top-level statements
    /// do not run.
    pub fn call_fn(&mut self, name: &str, args: Vec<Value>) -> Result<Value> {
        let script = self.script;
        let Some(decl) = self.fns.get(name).copied() else {
            return Err(Error::runtime(format!("no function named `{name}`"), None));
        };
        let Some(sig) = script.info.functions.get(name) else {
            return Err(Error::runtime(format!("no signature for `{name}`"), None));
        };
        if args.len() < sig.required_params() || args.len() > sig.params.len() {
            return Err(Error::runtime(
                format!(
                    "`{name}` expects {} argument(s), got {}",
                    sig.params.len(),
                    args.len()
                ),
                None,
            ));
        }
        let mut checked = Vec::with_capacity(args.len());
        for (i, (v, p)) in args.into_iter().zip(&sig.params).enumerate() {
            let v = match (v, &p.ty) {
                (Value::Int(n), Type::Float) => Value::Float(n as f64),
                (v, _) => v,
            };
            if !value_conforms(&v, &p.ty) {
                return Err(Error::runtime(
                    format!(
                        "argument {} of `{name}` must be `{}`, got `{}`",
                        i + 1,
                        p.ty,
                        v.type_of()
                    ),
                    None,
                ));
            }
            checked.push(v);
        }

        for stmt in &script.program.items {
            if matches!(stmt.kind, StmtKind::Var(_)) {
                self.exec_stmt(stmt)?;
            }
        }
        self.call_user(decl, checked, None)
    }

    // ---- statements -----------------------------------------------------------

    fn exec_stmt(&mut self, stmt: &Stmt) -> Result<Flow> {
        self.tick(stmt.span)?;
        match &stmt.kind {
            StmtKind::Var(v) => {
                let value = self.eval_expr(&v.init)?;
                if !self.env.declare(&v.name.name, value, v.mutable) {
                    return Err(Error::runtime(
                        format!("`{}` is already declared in this scope", v.name.name),
                        Some(v.name.span),
                    ));
                }
                Ok(Flow::Normal)
            }
            // Declarations are hoisted / compile-time only.
            StmtKind::Object(_) | StmtKind::Fn(_) | StmtKind::Enum(_) | StmtKind::Import(_) => {
                Ok(Flow::Normal)
            }
            StmtKind::Match { scrutinee, arms } => self.exec_match(scrutinee, arms, stmt.span),
            StmtKind::Expr(e) => {
                self.eval_expr(e)?;
                Ok(Flow::Normal)
            }
            StmtKind::Return(e) => {
                let v = match e {
                    Some(e) => self.eval_expr(e)?,
                    None => Value::Void,
                };
                Ok(Flow::Return(v))
            }
            StmtKind::Block(b) => self.exec_block(b),
            StmtKind::If(i) => self.exec_if(i),
            StmtKind::While { cond, body } => {
                while self.eval_bool(cond)? {
                    if let Flow::Return(v) = self.exec_block(body)? {
                        return Ok(Flow::Return(v));
                    }
                }
                Ok(Flow::Normal)
            }
            StmtKind::For { var, range, body } => {
                let start = self.eval_int(&range.start)?;
                let end = self.eval_int(&range.end)?;
                let mut i = start;
                loop {
                    if range.inclusive {
                        if i > end {
                            break;
                        }
                    } else if i >= end {
                        break;
                    }
                    self.tick(body.span)?;
                    let bindings = vec![(var.name.clone(), Value::Int(i), false)];
                    if let Flow::Return(v) = self.exec_block_with(body, bindings)? {
                        return Ok(Flow::Return(v));
                    }
                    if i == i64::MAX {
                        break;
                    }
                    i += 1;
                }
                Ok(Flow::Normal)
            }
            StmtKind::ForEach { vars, iter, body } => {
                // The collection is evaluated once; the loop sees a snapshot.
                let value = self.eval_expr(iter)?;
                let indexed = self
                    .script
                    .info
                    .foreach_indexed
                    .contains(&(stmt.span.start, stmt.span.end));
                let rows: Vec<Vec<Binding>> = match (vars.len(), value) {
                    (1, Value::Vec(items)) => items
                        .into_iter()
                        .map(|v| vec![(vars[0].name.clone(), v, false)])
                        .collect(),
                    (2, Value::Vec(items)) if indexed => items
                        .into_iter()
                        .enumerate()
                        .map(|(i, v)| {
                            vec![
                                (vars[0].name.clone(), Value::Int(i as i64), false),
                                (vars[1].name.clone(), v, false),
                            ]
                        })
                        .collect(),
                    (2, Value::Object(obj)) if !indexed => obj
                        .fields
                        .into_iter()
                        .map(|(k, v)| {
                            vec![
                                (vars[0].name.clone(), Value::Str(k), false),
                                (vars[1].name.clone(), v, false),
                            ]
                        })
                        .collect(),
                    (_, other) => {
                        return Err(Error::runtime(
                            format!(
                                "cannot loop over a `{}` this way (objects need `for key, value in`, arrays `for item in` or `for index, item in`)",
                                other.type_of()
                            ),
                            Some(iter.span),
                        ));
                    }
                };
                for row in rows {
                    self.tick(body.span)?;
                    if let Flow::Return(v) = self.exec_block_with(body, row)? {
                        return Ok(Flow::Return(v));
                    }
                }
                Ok(Flow::Normal)
            }
        }
    }

    fn exec_block(&mut self, block: &Block) -> Result<Flow> {
        self.exec_block_with(block, Vec::new())
    }

    fn exec_block_with(&mut self, block: &Block, bindings: Vec<Binding>) -> Result<Flow> {
        self.env.push_scope();
        for (name, value, mutable) in bindings {
            self.env.declare(&name, value, mutable);
        }
        let mut flow = Flow::Normal;
        for stmt in &block.stmts {
            match self.exec_stmt(stmt) {
                Ok(Flow::Normal) => {}
                Ok(ret) => {
                    flow = ret;
                    break;
                }
                Err(e) => {
                    self.env.pop_scope();
                    return Err(e);
                }
            }
        }
        self.env.pop_scope();
        Ok(flow)
    }

    fn exec_if(&mut self, i: &IfStmt) -> Result<Flow> {
        // Outer `None`: branch not taken. Inner: optional pattern binding.
        let outcome: Option<Option<(String, Value)>> = match &i.cond {
            IfCond::Expr(c) => {
                if self.eval_bool(c)? {
                    Some(None)
                } else {
                    None
                }
            }
            IfCond::Let { pattern, value } => {
                let v = self.eval_expr(value)?;
                match_pattern(pattern, v)
            }
        };
        match outcome {
            Some(binding) => {
                let bindings: Vec<Binding> =
                    binding.into_iter().map(|(n, v)| (n, v, false)).collect();
                self.exec_block_with(&i.then_block, bindings)
            }
            None => match i.else_branch.as_deref() {
                Some(ElseBranch::Block(b)) => self.exec_block(b),
                Some(ElseBranch::If(inner)) => self.exec_if(inner),
                None => Ok(Flow::Normal),
            },
        }
    }

    // ---- expressions -------------------------------------------------------------

    /// Evaluate, applying the checker's recorded `int -> float` conversion.
    fn eval_expr(&mut self, expr: &Expr) -> Result<Value> {
        let value = self.eval_inner(expr)?;
        let info = &self.script.info;
        let key = expr_key(expr);
        let value = match value {
            Value::Int(n) if info.float_coercions.contains(&key) => Value::Float(n as f64),
            Value::Null if info.null_as_none.contains(&key) => return Ok(Value::Option(None)),
            other => other,
        };
        if info.wrap_some.contains(&key) {
            if is_container(&value) {
                self.check_depth(&value, expr.span)?;
            }
            return Ok(Value::Option(Some(Box::new(value))));
        }
        Ok(value)
    }

    fn eval_bool(&mut self, expr: &Expr) -> Result<bool> {
        match self.eval_expr(expr)? {
            Value::Bool(b) => Ok(b),
            other => Err(Error::runtime(
                format!("expected `bool`, got `{}`", other.type_of()),
                Some(expr.span),
            )),
        }
    }

    fn eval_int(&mut self, expr: &Expr) -> Result<i64> {
        match self.eval_expr(expr)? {
            Value::Int(n) => Ok(n),
            other => Err(Error::runtime(
                format!("expected `int`, got `{}`", other.type_of()),
                Some(expr.span),
            )),
        }
    }

    fn eval_inner(&mut self, e: &Expr) -> Result<Value> {
        self.tick(e.span)?;
        match &e.kind {
            ExprKind::Int(n) => Ok(Value::Int(*n)),
            ExprKind::Float(x) => Ok(Value::Float(*x)),
            ExprKind::Str(s) => Ok(Value::Str(s.clone())),
            ExprKind::Bool(b) => Ok(Value::Bool(*b)),
            ExprKind::Ident(name) => {
                if let Some(v) = self.env.get(name) {
                    return Ok(v.clone());
                }
                match name.as_str() {
                    "null" => Ok(Value::Null),
                    "int" => Ok(Value::Type(Type::Int)),
                    "float" => Ok(Value::Type(Type::Float)),
                    "bool" => Ok(Value::Type(Type::Bool)),
                    "str" => Ok(Value::Type(Type::Str)),
                    _ => Err(Error::runtime(
                        format!("undefined variable `{name}`"),
                        Some(e.span),
                    )),
                }
            }
            ExprKind::Array(items) => {
                let mut values = Vec::with_capacity(items.len());
                for item in items {
                    values.push(self.eval_expr(item)?);
                }
                let nested = values.iter().any(is_container);
                let result = Value::Vec(values);
                if nested {
                    self.check_depth(&result, e.span)?;
                }
                Ok(result)
            }
            ExprKind::Object(fields) => {
                let mut map = BTreeMap::new();
                for f in fields {
                    let v = self.eval_expr(&f.value)?;
                    map.insert(f.name.name.clone(), v);
                }
                let type_name = self.script.info.object_types.get(&expr_key(e)).cloned();
                let nested = map.values().any(is_container);
                let result = Value::Object(Object {
                    type_name,
                    fields: map,
                });
                if nested {
                    self.check_depth(&result, e.span)?;
                }
                Ok(result)
            }
            ExprKind::Unary { op, expr } => {
                let v = self.eval_expr(expr)?;
                match (op, v) {
                    (UnaryOp::Not, Value::Bool(b)) => Ok(Value::Bool(!b)),
                    (UnaryOp::Neg, Value::Int(n)) => n
                        .checked_neg()
                        .map(Value::Int)
                        .ok_or_else(|| Error::runtime("integer overflow", Some(e.span))),
                    (UnaryOp::Neg, Value::Float(x)) => Ok(Value::Float(-x)),
                    (_, other) => Err(Error::runtime(
                        format!("invalid operand of type `{}`", other.type_of()),
                        Some(e.span),
                    )),
                }
            }
            ExprKind::Binary { op, lhs, rhs } => match op {
                BinaryOp::And => {
                    if !self.eval_bool(lhs)? {
                        return Ok(Value::Bool(false));
                    }
                    Ok(Value::Bool(self.eval_bool(rhs)?))
                }
                BinaryOp::Or => {
                    if self.eval_bool(lhs)? {
                        return Ok(Value::Bool(true));
                    }
                    Ok(Value::Bool(self.eval_bool(rhs)?))
                }
                _ => {
                    let l = self.eval_expr(lhs)?;
                    let r = self.eval_expr(rhs)?;
                    let result = binary_op(*op, l, r, e.span)?;
                    if let Value::Str(s) = &result {
                        self.check_str_len(s.len(), e.span)?;
                    }
                    Ok(result)
                }
            },
            ExprKind::Assign { op, target, value } => {
                let rhs = self.eval_expr(value)?;
                let new = match compound(*op) {
                    None => rhs,
                    Some(bop) => {
                        let current = self.eval_expr(target)?;
                        binary_op(bop, current, rhs, e.span)?
                    }
                };
                if let Value::Str(s) = &new {
                    self.check_str_len(s.len(), e.span)?;
                }
                if is_container(&new) {
                    self.check_depth(&new, e.span)?;
                }
                let slot = self.place_mut(target, true)?;
                *slot = new.clone();
                Ok(new)
            }
            ExprKind::Ternary {
                cond,
                then,
                otherwise,
            } => {
                if self.eval_bool(cond)? {
                    self.eval_expr(then)
                } else {
                    self.eval_expr(otherwise)
                }
            }
            ExprKind::Path { enum_name, variant } => {
                Ok(Value::Enum(enum_name.name.clone(), variant.name.clone()))
            }
            ExprKind::Match { scrutinee, arms } => self.eval_match(scrutinee, arms, e.span),
            ExprKind::Template(pieces) => {
                let mut out = String::new();
                for piece in pieces {
                    match piece {
                        TemplatePiece::Text(t) => out.push_str(t),
                        TemplatePiece::Expr(inner) => match self.eval_expr(inner)? {
                            Value::Str(s) => out.push_str(&s),
                            other => out.push_str(&other.to_string()),
                        },
                    }
                    self.check_str_len(out.len(), e.span)?;
                }
                Ok(Value::Str(out))
            }
            ExprKind::Decode { from_text, arg, .. } => {
                let script = self.script;
                let Some(ty) = script.info.decode_types.get(&expr_key(e)) else {
                    return Err(Error::runtime(
                        "internal error: missing decode type",
                        Some(e.span),
                    ));
                };
                let input = self.eval_expr(arg)?;
                let tree = if *from_text {
                    let Value::Str(text) = &input else {
                        return Err(Error::runtime("deserialize expects a string", Some(e.span)));
                    };
                    match json::parse(text) {
                        Ok(v) => v,
                        Err(err) => {
                            return Ok(Value::Result(Err(Box::new(Value::Str(err.message)))));
                        }
                    }
                } else {
                    input
                };
                Ok(match json::decode(&tree, ty, &script.info) {
                    Ok(v) => Value::Result(Ok(Box::new(v))),
                    Err(msg) => Value::Result(Err(Box::new(Value::Str(msg)))),
                })
            }
            ExprKind::Call { callee, args } => match &callee.kind {
                ExprKind::Ident(name) => self.eval_named_call(e, name, args),
                ExprKind::Field { target, name } => {
                    self.eval_method_call(e, target, &name.name, args)
                }
                _ => Err(Error::runtime("value is not callable", Some(callee.span))),
            },
            ExprKind::Index { target, index } => {
                if is_place(e) {
                    return Ok(self.place_ref(e)?.clone());
                }
                let t = self.eval_expr(target)?;
                let i = self.eval_expr(index)?;
                Ok(index_ref(&t, &i, e.span)?.clone())
            }
            ExprKind::Field { target, name } => {
                if is_place(e) {
                    return Ok(self.place_ref(e)?.clone());
                }
                let t = self.eval_expr(target)?;
                Ok(field_ref(&t, &name.name, e.span)?.clone())
            }
        }
    }

    // ---- places (assignable locations) -------------------------------------------

    /// Read-only access to a variable / field / index chain without cloning
    /// the containers along the way.
    fn place_ref(&mut self, expr: &Expr) -> Result<&Value> {
        match &expr.kind {
            ExprKind::Ident(name) => self.env.get(name).ok_or_else(|| {
                Error::runtime(format!("undefined variable `{name}`"), Some(expr.span))
            }),
            ExprKind::Field { target, name } => {
                let base = self.place_ref(target)?;
                field_ref(base, &name.name, expr.span)
            }
            ExprKind::Index { target, index } => {
                let idx = self.eval_expr(index)?;
                let base = self.place_ref(target)?;
                index_ref(base, &idx, expr.span)
            }
            _ => Err(Error::runtime("expression is not a place", Some(expr.span))),
        }
    }

    /// Mutable access to a variable / field / index chain. With `create`,
    /// the *last* segment may be a new key of a dynamic json object (plain
    /// assignment); intermediate segments must already exist.
    fn place_mut(&mut self, expr: &Expr, create: bool) -> Result<&mut Value> {
        let max_len = self.limits.max_collection_len;
        match &expr.kind {
            ExprKind::Ident(name) => match self.env.get_binding_mut(name) {
                Some(b) if b.mutable => Ok(&mut b.value),
                Some(_) => Err(Error::runtime(
                    format!("cannot modify constant `{name}`"),
                    Some(expr.span),
                )),
                None => Err(Error::runtime(
                    format!("undefined variable `{name}`"),
                    Some(expr.span),
                )),
            },
            ExprKind::Field { target, name } => {
                let span = expr.span;
                let base = self.place_mut(target, false)?;
                match base {
                    Value::Object(obj) => object_slot_mut(obj, &name.name, create, max_len, span),
                    other => Err(Error::runtime(
                        format!(
                            "cannot access field `{}` on `{}`",
                            name.name,
                            other.type_of()
                        ),
                        Some(span),
                    )),
                }
            }
            ExprKind::Index { target, index } => {
                let span = expr.span;
                let idx = self.eval_expr(index)?;
                let base = self.place_mut(target, false)?;
                match (base, idx) {
                    (Value::Object(obj), Value::Str(key)) => {
                        object_slot_mut(obj, &key, create, max_len, span)
                    }
                    (Value::Vec(items), Value::Int(i)) => {
                        let len = items.len();
                        if i < 0 || (i as usize) >= len {
                            Err(Error::runtime(
                                format!("index {i} out of range (length {len})"),
                                Some(span),
                            ))
                        } else {
                            Ok(&mut items[i as usize])
                        }
                    }
                    _ => Err(Error::runtime("invalid index operation", Some(span))),
                }
            }
            _ => Err(Error::runtime(
                "expression is not assignable",
                Some(expr.span),
            )),
        }
    }

    // ---- calls ---------------------------------------------------------------------

    fn eval_named_call(&mut self, e: &Expr, name: &str, args: &[Expr]) -> Result<Value> {
        let mut values = Vec::with_capacity(args.len());
        for a in args {
            values.push(self.eval_expr(a)?);
        }

        let overridden = SOFT_BUILTINS.contains(&name)
            && (self.fns.contains_key(name) || self.host.get(name).is_some());

        match name {
            "abs" | "min" | "max" | "floor" | "ceil" | "round" | "sqrt" | "pow" if !overridden => {
                return stdlib::math(name, &values, e.span, &self.limits);
            }
            "str" => return stdlib::math("str", &values, e.span, &self.limits),
            "print" => {
                // String literals with `{}` placeholders were already turned
                // into one template string by the parser.
                let Some(value) = values.into_iter().next() else {
                    return Err(Error::runtime("print expects a value", Some(e.span)));
                };
                let line = match value {
                    Value::Str(text) => text,
                    other => other.to_string(),
                };
                self.output_bytes = self.output_bytes.saturating_add(line.len() + 1);
                if self.output_bytes > self.limits.max_output_bytes {
                    return Err(Error::runtime(
                        format!(
                            "script printed more than {} bytes",
                            self.limits.max_output_bytes
                        ),
                        Some(e.span),
                    ));
                }
                (self.print)(&line);
                return Ok(Value::Void);
            }
            "typeof" => {
                return match values.first() {
                    Some(v) => Ok(Value::Type(v.type_of())),
                    None => Err(Error::runtime("typeof expects an argument", Some(e.span))),
                };
            }
            "json_parse" => {
                return match values.first() {
                    Some(Value::Str(text)) => Ok(match json::parse(text) {
                        Ok(v) => Value::Result(Ok(Box::new(v))),
                        Err(err) => Value::Result(Err(Box::new(Value::Str(err.message)))),
                    }),
                    _ => Err(Error::runtime("json_parse expects a string", Some(e.span))),
                };
            }
            "serialize" | "serialize_pretty" => {
                return match values.first() {
                    Some(v) => {
                        let text = if name == "serialize" {
                            json::stringify(v)
                        } else {
                            json::stringify_pretty(v)
                        };
                        let text = text.map_err(|err| at(err, e.span))?;
                        self.check_str_len(text.len(), e.span)?;
                        Ok(Value::Str(text))
                    }
                    None => Err(Error::runtime("serialize expects a value", Some(e.span))),
                };
            }
            "int" => return to_int(values.into_iter().next(), e.span),
            "float" => {
                return match values.into_iter().next() {
                    Some(Value::Int(n)) => Ok(Value::Float(n as f64)),
                    Some(Value::Float(x)) => Ok(Value::Float(x)),
                    _ => Err(Error::runtime("float expects a number", Some(e.span))),
                };
            }
            _ => {}
        }

        if let Some(decl) = self.fns.get(name).copied() {
            return self.call_user(decl, values, Some(e.span));
        }
        let host: &'a HostRegistry = self.host;
        if let Some(f) = host.get(name) {
            return f.call(&values).map_err(|err| at(err, e.span));
        }
        Err(Error::runtime(
            format!("unknown function `{name}`"),
            Some(e.span),
        ))
    }

    // ---- match ------------------------------------------------------------------

    /// Evaluate the scrutinee and find the first arm whose pattern matches.
    fn select_arm<'m>(
        &mut self,
        scrutinee: &Expr,
        arms: &'m [MatchArm],
        span: Span,
    ) -> Result<(&'m MatchArm, Vec<Binding>)> {
        let value = self.eval_expr(scrutinee)?;
        for arm in arms {
            let mut binds: Vec<(String, Value)> = Vec::new();
            if self.match_pat(&arm.pattern, &value, &mut binds) {
                let bindings = binds.into_iter().map(|(n, v)| (n, v, false)).collect();
                return Ok((arm, bindings));
            }
        }
        Err(Error::runtime(
            "no arm of the `match` matched the value",
            Some(span),
        ))
    }

    fn exec_match(&mut self, scrutinee: &Expr, arms: &[MatchArm], span: Span) -> Result<Flow> {
        let (arm, bindings) = self.select_arm(scrutinee, arms, span)?;
        match &arm.body {
            ArmBody::Block(b) => self.exec_block_with(b, bindings),
            ArmBody::Expr(body) => {
                self.env.push_scope();
                for (name, value, mutable) in bindings {
                    self.env.declare(&name, value, mutable);
                }
                let result = self.eval_expr(body);
                self.env.pop_scope();
                result.map(|_| Flow::Normal)
            }
        }
    }

    fn eval_match(&mut self, scrutinee: &Expr, arms: &[MatchArm], span: Span) -> Result<Value> {
        let (arm, bindings) = self.select_arm(scrutinee, arms, span)?;
        match &arm.body {
            ArmBody::Expr(body) => {
                self.env.push_scope();
                for (name, value, mutable) in bindings {
                    self.env.declare(&name, value, mutable);
                }
                let result = self.eval_expr(body);
                self.env.pop_scope();
                result
            }
            ArmBody::Block(_) => Err(Error::runtime(
                "a block arm cannot be used in a `match` that produces a value",
                Some(arm.span),
            )),
        }
    }

    fn match_pat(&self, pat: &Pat, v: &Value, binds: &mut Vec<(String, Value)>) -> bool {
        match (&pat.kind, v) {
            (PatKind::Wildcard, _) => true,
            (PatKind::Ident(name), v) => {
                if self
                    .script
                    .info
                    .variant_patterns
                    .contains(&(pat.span.start, pat.span.end))
                {
                    matches!(v, Value::Enum(_, variant) if variant == name)
                } else {
                    binds.push((name.clone(), v.clone()));
                    true
                }
            }
            (PatKind::Variant { enum_name, variant }, Value::Enum(en, vn)) => {
                en == enum_name && vn == variant
            }
            (PatKind::Int(a), Value::Int(b)) => a == b,
            (PatKind::Str(a), Value::Str(b)) => a == b,
            (PatKind::Bool(a), Value::Bool(b)) => a == b,
            (PatKind::None, Value::Option(None)) => true,
            (PatKind::Some(p), Value::Option(Some(b))) => self.match_pat(p, b, binds),
            (PatKind::Ok(p), Value::Result(Ok(b))) => self.match_pat(p, b, binds),
            (PatKind::Err(p), Value::Result(Err(b))) => self.match_pat(p, b, binds),
            (PatKind::Or(alts), v) => alts.iter().any(|alt| self.match_pat(alt, v, binds)),
            _ => false,
        }
    }

    fn eval_method_call(
        &mut self,
        e: &Expr,
        target: &Expr,
        name: &str,
        args: &[Expr],
    ) -> Result<Value> {
        let mut values = Vec::with_capacity(args.len());
        for a in args {
            values.push(self.eval_expr(a)?);
        }
        let limits = self.limits;
        match name {
            // Methods that change the receiver (see `stdlib::mutate`).
            "push" | "pop" | "insert" | "remove" | "reverse" | "sort" | "extend" | "clear" => {
                for v in &values {
                    if is_container(v) {
                        self.check_depth(v, e.span)?;
                    }
                }
                let place = self.place_mut(target, false)?;
                stdlib::mutate(name, place, values, e.span, &limits)
            }
            // Everything else only reads (see `stdlib::call_method`).
            _ => {
                if is_place(target) {
                    let recv = self.place_ref(target)?;
                    stdlib::call_method(name, recv, &values, e.span, &limits)
                } else {
                    let recv = self.eval_expr(target)?;
                    stdlib::call_method(name, &recv, &values, e.span, &limits)
                }
            }
        }
    }

    fn call_user(&mut self, decl: &FnDecl, args: Vec<Value>, span: Option<Span>) -> Result<Value> {
        if self.depth >= self.limits.max_call_depth {
            return Err(Error::runtime(
                format!(
                    "call stack overflow (more than {} nested calls)",
                    self.limits.max_call_depth
                ),
                span,
            ));
        }
        self.depth += 1;
        self.env.enter_frame();
        let result = self.run_fn(decl, args, span);
        self.env.exit_frame();
        self.depth -= 1;
        result
    }

    fn run_fn(&mut self, decl: &FnDecl, args: Vec<Value>, span: Option<Span>) -> Result<Value> {
        // Defaults are evaluated now (call time), before any parameter is
        // visible, so they only see globals.
        let mut supplied = args.into_iter();
        let mut bound = Vec::with_capacity(decl.params.len());
        for p in &decl.params {
            let v = match supplied.next() {
                Some(v) => v,
                None => match &p.default {
                    Some(d) => self.eval_expr(d)?,
                    None => {
                        return Err(Error::runtime(
                            format!("missing argument `{}`", p.name.name),
                            span,
                        ));
                    }
                },
            };
            bound.push((p.name.name.as_str(), v));
        }
        for (name, v) in bound {
            self.env.declare(name, v, true);
        }
        match self.exec_block(&decl.body)? {
            Flow::Return(v) => Ok(v),
            Flow::Normal => Ok(Value::Void),
        }
    }
}

// ---- helpers --------------------------------------------------------------------

fn is_container(v: &Value) -> bool {
    matches!(
        v,
        Value::Vec(_) | Value::Object(_) | Value::Option(_) | Value::Result(_)
    )
}

fn at(mut err: Error, span: Span) -> Error {
    if err.span.is_none() {
        err.span = Some(span);
    }
    err
}

fn compound(op: AssignOp) -> Option<BinaryOp> {
    match op {
        AssignOp::Assign => None,
        AssignOp::Add => Some(BinaryOp::Add),
        AssignOp::Sub => Some(BinaryOp::Sub),
        AssignOp::Mul => Some(BinaryOp::Mul),
        AssignOp::Div => Some(BinaryOp::Div),
    }
}

fn is_place(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Ident(_) => true,
        ExprKind::Field { target, .. } | ExprKind::Index { target, .. } => is_place(target),
        _ => false,
    }
}

fn field_ref<'v>(base: &'v Value, name: &str, span: Span) -> Result<&'v Value> {
    match base {
        Value::Object(obj) => obj
            .fields
            .get(name)
            .ok_or_else(|| Error::runtime(format!("no field `{name}`"), Some(span))),
        other => Err(Error::runtime(
            format!("cannot access field `{name}` on `{}`", other.type_of()),
            Some(span),
        )),
    }
}

fn index_ref<'v>(base: &'v Value, idx: &Value, span: Span) -> Result<&'v Value> {
    match (base, idx) {
        (Value::Object(obj), Value::Str(key)) => obj
            .fields
            .get(key)
            .ok_or_else(|| Error::runtime(format!("no field `{key}`"), Some(span))),
        (Value::Vec(items), Value::Int(i)) => {
            if *i < 0 || (*i as usize) >= items.len() {
                Err(Error::runtime(
                    format!("index {i} out of range (length {})", items.len()),
                    Some(span),
                ))
            } else {
                Ok(&items[*i as usize])
            }
        }
        _ => Err(Error::runtime("invalid index operation", Some(span))),
    }
}

fn to_int(v: Option<Value>, span: Span) -> Result<Value> {
    match v {
        Some(Value::Int(n)) => Ok(Value::Int(n)),
        Some(Value::Float(x)) => {
            let lo = i64::MIN as f64;
            if x.is_finite() && x >= lo && x < -lo {
                Ok(Value::Int(x as i64))
            } else {
                Err(Error::runtime(
                    "float is out of range for `int`",
                    Some(span),
                ))
            }
        }
        _ => Err(Error::runtime("int expects a number", Some(span))),
    }
}

/// `Some(None)` = matched without a binding, `Some(Some(..))` = matched and
/// bound, `None` = no match.
fn match_pattern(p: &Pattern, v: Value) -> Option<Option<(String, Value)>> {
    match (p, v) {
        (Pattern::Binding(id), v) => Some(Some((id.name.clone(), v))),
        (Pattern::None, Value::Option(None)) => Some(None),
        (Pattern::Some(id), Value::Option(Some(inner))) => Some(Some((id.name.clone(), *inner))),
        (Pattern::Ok(id), Value::Result(Ok(inner))) => Some(Some((id.name.clone(), *inner))),
        (Pattern::Err(id), Value::Result(Err(inner))) => Some(Some((id.name.clone(), *inner))),
        _ => None,
    }
}

fn to_f64(v: &Value) -> Option<f64> {
    match v {
        Value::Int(n) => Some(*n as f64),
        Value::Float(x) => Some(*x),
        _ => None,
    }
}

fn values_equal(l: &Value, r: &Value) -> bool {
    stdlib::values_equal(l, r)
}

fn binary_op(op: BinaryOp, l: Value, r: Value, span: Span) -> Result<Value> {
    match op {
        BinaryOp::Eq => return Ok(Value::Bool(values_equal(&l, &r))),
        BinaryOp::Ne => return Ok(Value::Bool(!values_equal(&l, &r))),
        _ => {}
    }
    let bad = |l: &Value, r: &Value| {
        Error::runtime(
            format!(
                "cannot apply operator to `{}` and `{}`",
                l.type_of(),
                r.type_of()
            ),
            Some(span),
        )
    };
    match (&l, &r) {
        (Value::Int(a), Value::Int(b)) => int_op(op, *a, *b, span),
        (Value::Str(a), Value::Str(b)) => match op {
            BinaryOp::Add => Ok(Value::Str(format!("{a}{b}"))),
            BinaryOp::Lt => Ok(Value::Bool(a < b)),
            BinaryOp::Gt => Ok(Value::Bool(a > b)),
            BinaryOp::Le => Ok(Value::Bool(a <= b)),
            BinaryOp::Ge => Ok(Value::Bool(a >= b)),
            _ => Err(bad(&l, &r)),
        },
        _ => match (to_f64(&l), to_f64(&r)) {
            (Some(a), Some(b)) => float_op(op, a, b, span),
            _ => Err(bad(&l, &r)),
        },
    }
}

fn int_op(op: BinaryOp, a: i64, b: i64, span: Span) -> Result<Value> {
    let overflow = || Error::runtime("integer overflow", Some(span));
    let div_zero = || Error::runtime("division by zero", Some(span));
    Ok(match op {
        BinaryOp::Add => Value::Int(a.checked_add(b).ok_or_else(overflow)?),
        BinaryOp::Sub => Value::Int(a.checked_sub(b).ok_or_else(overflow)?),
        BinaryOp::Mul => Value::Int(a.checked_mul(b).ok_or_else(overflow)?),
        BinaryOp::Div => {
            if b == 0 {
                return Err(div_zero());
            }
            Value::Int(a.checked_div(b).ok_or_else(overflow)?)
        }
        BinaryOp::Rem => {
            if b == 0 {
                return Err(div_zero());
            }
            Value::Int(a.checked_rem(b).ok_or_else(overflow)?)
        }
        BinaryOp::Lt => Value::Bool(a < b),
        BinaryOp::Gt => Value::Bool(a > b),
        BinaryOp::Le => Value::Bool(a <= b),
        BinaryOp::Ge => Value::Bool(a >= b),
        _ => return Err(Error::runtime("invalid integer operator", Some(span))),
    })
}

fn float_op(op: BinaryOp, a: f64, b: f64, span: Span) -> Result<Value> {
    let div_zero = || Error::runtime("division by zero", Some(span));
    Ok(match op {
        BinaryOp::Add => Value::Float(a + b),
        BinaryOp::Sub => Value::Float(a - b),
        BinaryOp::Mul => Value::Float(a * b),
        BinaryOp::Div => {
            if b == 0.0 {
                return Err(div_zero());
            }
            Value::Float(a / b)
        }
        BinaryOp::Rem => {
            if b == 0.0 {
                return Err(div_zero());
            }
            Value::Float(a % b)
        }
        BinaryOp::Lt => Value::Bool(a < b),
        BinaryOp::Gt => Value::Bool(a > b),
        BinaryOp::Le => Value::Bool(a <= b),
        BinaryOp::Ge => Value::Bool(a >= b),
        _ => return Err(Error::runtime("invalid float operator", Some(span))),
    })
}

/// Does a runtime value fit a declared type? (`int` is *not* accepted for
/// `float` here; callers convert the top level first.)
pub fn value_conforms(v: &Value, t: &Type) -> bool {
    match (v, t) {
        (Value::Void, _) => false,
        (_, Type::Json) => true,
        (Value::Int(_), Type::Int) => true,
        (Value::Float(_), Type::Float) => true,
        (Value::Bool(_), Type::Bool) => true,
        (Value::Str(_), Type::Str) => true,
        (Value::Vec(items), Type::Vec(inner)) => items.iter().all(|x| value_conforms(x, inner)),
        (Value::Object(o), Type::Object(name)) => o.type_name.as_deref() == Some(name.as_str()),
        (Value::Option(None), Type::Option(_)) => true,
        (Value::Option(Some(x)), Type::Option(inner)) => value_conforms(x, inner),
        (Value::Result(Ok(x)), Type::Result(ok, _)) => value_conforms(x, ok),
        (Value::Result(Err(x)), Type::Result(_, err)) => value_conforms(x, err),
        (Value::Type(_), Type::Descriptor) => true,
        (Value::Enum(e, _), Type::Enum(n)) => e == n,
        _ => false,
    }
}

/// Slot for `key` in an object. Only plain assignment (`create`) may add a
/// new key, and only to dynamic json objects.
fn object_slot_mut<'v>(
    obj: &'v mut Object,
    key: &str,
    create: bool,
    max_len: usize,
    span: Span,
) -> Result<&'v mut Value> {
    if create && obj.type_name.is_none() {
        if !obj.fields.contains_key(key) && obj.fields.len() >= max_len {
            return Err(Error::runtime(
                format!("object has more than {max_len} keys"),
                Some(span),
            ));
        }
        Ok(obj.fields.entry(key.to_string()).or_insert(Value::Void))
    } else {
        obj.fields
            .get_mut(key)
            .ok_or_else(|| Error::runtime(format!("no field `{key}`"), Some(span)))
    }
}
