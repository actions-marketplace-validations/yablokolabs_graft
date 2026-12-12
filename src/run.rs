//! The interpreter. It runs a unit on real inputs and enforces at run time
//! what the checker proves ahead of time, so a project that skipped
//! `graft check`, or a host that misbehaves, still cannot get past it:
//!
//! - inputs, every host result and every output are checked against the
//!   declared types (a host that returns a plain value where `Uncertain<T>`
//!   was declared is an error);
//! - a call is refused if the callee needs an effect the caller does not
//!   declare, and only `unwraps` units may call `unwraps` host functions;
//! - an open hole stops the run unless a value is supplied for it;
//! - contract clauses are evaluated on every call;
//! - money is metered: a call that would take the run past `budget_usd` is
//!   refused before it starts, and a unit that declares `cost.usd` may not
//!   spend more than that, counting what it calls;
//! - a wall-clock deadline is checked between steps, and a process host
//!   call still running when it passes is stopped.

use std::collections::BTreeMap;
use std::fmt;
use std::time::Instant;

use crate::expr;
use crate::host::{conform_args, Host, HostError};
use crate::model::{step_base, step_field, Expr, Unit};
use crate::project::Project;
use crate::types::Value;

/// How deep units may call units before the run stops. Cycles are a
/// checker error; this guards projects that were never checked.
pub const MAX_DEPTH: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    /// the caller passed something the unit does not accept
    Input,
    /// a hole was reached with no value supplied
    OpenHole,
    /// a callee needs an effect the caller does not declare
    Effect,
    /// a non-`unwraps` unit reached an `unwraps` host function
    Unwrap,
    /// the money budget would be or was exceeded
    Budget,
    /// the deadline passed
    Timeout,
    /// no implementation for a host function
    MissingHost,
    /// a host function failed or broke its signature
    Host,
    /// the unit or a callee is not in the project, or a reference is broken
    Resolve,
    /// an output is missing or of the wrong type
    Output,
    /// a contract clause is false or cannot be evaluated
    Contract,
    /// units called units more than [`MAX_DEPTH`] deep
    Depth,
}

impl fmt::Display for ErrorKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = match self {
            ErrorKind::Input => "input",
            ErrorKind::OpenHole => "open hole",
            ErrorKind::Effect => "effect",
            ErrorKind::Unwrap => "unwrap",
            ErrorKind::Budget => "budget",
            ErrorKind::Timeout => "timeout",
            ErrorKind::MissingHost => "missing host",
            ErrorKind::Host => "host",
            ErrorKind::Resolve => "resolve",
            ErrorKind::Output => "output",
            ErrorKind::Contract => "contract",
            ErrorKind::Depth => "depth",
        };
        write!(f, "{s}")
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct RunError {
    pub kind: ErrorKind,
    /// the call path, outermost first, such as `yabloko/a > yabloko/b`
    pub at: String,
    pub msg: String,
}

impl fmt::Display for RunError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} error in {}: {}", self.kind, self.at, self.msg)
    }
}

impl std::error::Error for RunError {}

/// One host call, for `--trace`.
#[derive(Debug, Clone, PartialEq)]
pub struct HostCall {
    pub at: String,
    pub name: String,
    pub args: BTreeMap<String, Value>,
    pub out: Value,
    pub usd: f64,
}

/// Limits on a run.
#[derive(Debug, Clone, Default)]
pub struct Limits {
    /// refuse any call that would take total spend past this
    pub budget_usd: Option<f64>,
    /// stop between steps once this passes
    pub deadline: Option<Instant>,
}

/// The result of a successful run.
#[derive(Debug, Clone, PartialEq)]
pub struct Outcome {
    pub outputs: BTreeMap<String, Value>,
    pub spent_usd: f64,
    pub calls: Vec<HostCall>,
}

pub struct Runtime<'a> {
    project: &'a Project,
    host: &'a mut dyn Host,
    /// hole values by `unit#hole`
    holes: BTreeMap<String, Value>,
    limits: Limits,
    spent: f64,
    calls: Vec<HostCall>,
    path: Vec<String>,
}

impl<'a> Runtime<'a> {
    pub fn new(project: &'a Project, host: &'a mut dyn Host) -> Runtime<'a> {
        Runtime {
            project,
            host,
            holes: BTreeMap::new(),
            limits: Limits::default(),
            spent: 0.0,
            calls: Vec::new(),
            path: Vec::new(),
        }
    }

    pub fn limits(mut self, l: Limits) -> Self {
        self.limits = l;
        self
    }

    /// Supply a value for hole `unit#hole`. It is checked against the
    /// hole's type when the hole is reached.
    pub fn hole(mut self, key: &str, v: Value) -> Self {
        self.holes.insert(key.to_string(), v);
        self
    }

    pub fn holes(mut self, h: BTreeMap<String, Value>) -> Self {
        self.holes.extend(h);
        self
    }

    /// Run unit `id` on `inputs`.
    pub fn run(mut self, id: &str, inputs: &BTreeMap<String, Value>) -> Result<Outcome, RunError> {
        let u = self.project.unit(id).ok_or_else(|| RunError {
            kind: ErrorKind::Resolve,
            at: id.to_string(),
            msg: format!("no unit `{id}` in the project"),
        })?;
        let outputs = self.call_unit(u, inputs)?;
        Ok(Outcome {
            outputs,
            spent_usd: self.spent,
            calls: self.calls,
        })
    }

    fn err(&self, kind: ErrorKind, msg: impl Into<String>) -> RunError {
        RunError {
            kind,
            at: self.path.join(" > "),
            msg: msg.into(),
        }
    }

    fn tick(&self) -> Result<(), RunError> {
        if let Some(d) = self.limits.deadline {
            if Instant::now() > d {
                return Err(self.err(ErrorKind::Timeout, "the run passed its deadline"));
            }
        }
        Ok(())
    }

    fn call_unit(
        &mut self,
        u: &Unit,
        inputs: &BTreeMap<String, Value>,
    ) -> Result<BTreeMap<String, Value>, RunError> {
        self.path.push(u.id.clone());
        let r = self.call_unit_inner(u, inputs);
        if r.is_ok() {
            self.path.pop();
        }
        r
    }

    fn call_unit_inner(
        &mut self,
        u: &Unit,
        inputs: &BTreeMap<String, Value>,
    ) -> Result<BTreeMap<String, Value>, RunError> {
        if self.path.len() > MAX_DEPTH {
            return Err(self.err(
                ErrorKind::Depth,
                format!("units called units more than {MAX_DEPTH} deep; is there a cycle?"),
            ));
        }
        self.tick()?;
        let inputs = conform_args(inputs, &u.inputs).map_err(|e| self.err(ErrorKind::Input, e))?;
        let start_spent = self.spent;
        let mut env: BTreeMap<String, Value> = BTreeMap::new();
        let mut last = None;
        for (i, s) in u.body.iter().enumerate() {
            self.tick()?;
            let at = format!("step {} ({})", i + 1, s.call);
            let mut args = BTreeMap::new();
            for (k, e) in &s.args {
                let v = match e {
                    Expr::Input(f) => inputs.get(f).cloned().ok_or_else(|| {
                        self.err(ErrorKind::Resolve, format!("{at}: no input `{f}`"))
                    })?,
                    Expr::Step(n) => {
                        let base = env.get(step_base(n)).ok_or_else(|| {
                            self.err(
                                ErrorKind::Resolve,
                                format!("{at}: no earlier step binds `{}`", step_base(n)),
                            )
                        })?;
                        match (step_field(n), base) {
                            (None, v) => v.clone(),
                            (Some(f), Value::Map(m)) if m.contains_key(f) => m[f].clone(),
                            (Some(f), _) => {
                                return Err(self.err(
                                    ErrorKind::Resolve,
                                    format!("{at}: `{}` has no field `{f}`", step_base(n)),
                                ))
                            }
                        }
                    }
                    Expr::Hole(h) => self.hole_value(u, h, &at)?,
                    Expr::Lit(v) => v.clone(),
                };
                args.insert(k.clone(), v);
            }
            let out = if s.call.starts_with("host/") {
                self.call_host(u, &s.call, &args, &at)?
            } else {
                let callee = self.project.unit(&s.call).ok_or_else(|| {
                    self.err(ErrorKind::Resolve, format!("{at}: no unit `{}`", s.call))
                })?;
                let excess = callee.effects.excess_over(&u.effects);
                if !excess.is_empty() {
                    return Err(self.err(
                        ErrorKind::Effect,
                        format!(
                            "{at}: `{}` needs {}, which `{}` does not declare",
                            s.call,
                            excess.join(", "),
                            u.id
                        ),
                    ));
                }
                let mut outs = self.call_unit(callee, &args)?;
                if outs.len() == 1 {
                    outs.pop_first().map(|(_, v)| v).unwrap_or(Value::Null)
                } else {
                    Value::Map(outs)
                }
            };
            if let Some(b) = &s.bind {
                env.insert(b.clone(), out.clone());
            }
            last = Some(out);
        }

        let implicit = u.body.len() == 1 && u.body[0].bind.is_none() && u.outputs.len() == 1;
        let mut outputs = BTreeMap::new();
        for (o, t) in &u.outputs {
            let v = if implicit {
                last.clone()
            } else {
                env.get(o).cloned()
            }
            .ok_or_else(|| self.err(ErrorKind::Output, format!("output `{o}` was never bound")))?;
            let v = v
                .conform(t)
                .map_err(|e| self.err(ErrorKind::Output, format!("output `{o}`: {e}")))?;
            outputs.insert(o.clone(), v);
        }

        if let Some(cap) = u.effects.cost.usd {
            let used = self.spent - start_spent;
            if used > cap + 1e-12 {
                return Err(self.err(
                    ErrorKind::Budget,
                    format!("spent ${used} but declares cost.usd {cap}"),
                ));
            }
        }

        let mut scope = inputs.clone();
        scope.extend(outputs.iter().map(|(k, v)| (k.clone(), v.clone())));
        for clause in &u.contract {
            let e = expr::parse(clause).map_err(|e| {
                self.err(
                    ErrorKind::Contract,
                    format!("contract `{clause}` does not parse: {e}"),
                )
            })?;
            match expr::eval(&e, &scope) {
                Ok(true) => {}
                Ok(false) => {
                    return Err(self.err(
                        ErrorKind::Contract,
                        format!("contract `{clause}` is false for {}", show_scope(&scope)),
                    ))
                }
                Err(m) => {
                    return Err(self.err(
                        ErrorKind::Contract,
                        format!("contract `{clause}` cannot be evaluated: {m}"),
                    ))
                }
            }
        }
        Ok(outputs)
    }

    fn hole_value(&self, u: &Unit, h: &str, at: &str) -> Result<Value, RunError> {
        let key = format!("{}#{h}", u.id);
        let decl = u.holes.iter().find(|x| x.id == h).ok_or_else(|| {
            self.err(
                ErrorKind::Resolve,
                format!("{at}: hole `{h}` is not declared"),
            )
        })?;
        match self.holes.get(&key) {
            Some(v) => v.conform(&decl.ty).map_err(|e| {
                self.err(ErrorKind::OpenHole, format!("{at}: value for `{key}`: {e}"))
            }),
            None => {
                let opts: Vec<String> = decl.options.iter().map(show).collect();
                Err(self.err(
                    ErrorKind::OpenHole,
                    format!(
                        "{at}: hole `{key}` is open ({}). Fill it with --hole {key}=VALUE{}",
                        decl.reason,
                        if opts.is_empty() {
                            String::new()
                        } else {
                            format!("; options: {}", opts.join(", "))
                        }
                    ),
                ))
            }
        }
    }

    fn call_host(
        &mut self,
        u: &Unit,
        name: &str,
        args: &BTreeMap<String, Value>,
        at: &str,
    ) -> Result<Value, RunError> {
        let p = self.project;
        let decl = p.hosts.get(name).ok_or_else(|| {
            self.err(
                ErrorKind::Resolve,
                format!("{at}: `{name}` is not declared in host.yaml"),
            )
        })?;
        let excess = decl.effects.excess_over(&u.effects);
        if !excess.is_empty() {
            return Err(self.err(
                ErrorKind::Effect,
                format!(
                    "{at}: `{name}` needs {}, which `{}` does not declare",
                    excess.join(", "),
                    u.id
                ),
            ));
        }
        if decl.unwraps && !u.unwraps {
            return Err(self.err(
                ErrorKind::Unwrap,
                format!("{at}: `{name}` unwraps Uncertain<T>; only a unit marked `unwraps: true` may call it"),
            ));
        }
        let args = conform_args(args, &decl.inputs)
            .map_err(|e| self.err(ErrorKind::Input, format!("{at}: arguments: {e}")))?;
        let estimate = decl.effects.cost.usd.unwrap_or(0.0);
        if let Some(b) = self.limits.budget_usd {
            if self.spent + estimate > b + 1e-12 {
                return Err(self.err(
                    ErrorKind::Budget,
                    format!(
                        "{at}: `{name}` costs about ${estimate}; ${} of the ${b} budget is spent, so it was not called",
                        self.spent
                    ),
                ));
            }
        }
        let reply = self.host.call(decl, &args).map_err(|e| match e {
            HostError::Missing => self.err(
                ErrorKind::MissingHost,
                format!(
                    "{at}: no implementation for `{name}`. Add a record to fixtures.yaml, use a built-in, or pass --host-cmd"
                ),
            ),
            HostError::Failed(m) => self.err(ErrorKind::Host, format!("{at}: `{name}` failed: {m}")),
        })?;
        let usd = reply.usd.unwrap_or(estimate);
        self.spent += usd;
        let out = reply.out.conform(&decl.out).map_err(|e| {
            self.err(
                ErrorKind::Host,
                format!("{at}: `{name}` broke its signature: {e}"),
            )
        })?;
        self.calls.push(HostCall {
            at: self.path.join(" > "),
            name: name.to_string(),
            args,
            out: out.clone(),
            usd,
        });
        if let Some(b) = self.limits.budget_usd {
            if self.spent > b + 1e-12 {
                return Err(self.err(
                    ErrorKind::Budget,
                    format!(
                        "{at}: `{name}` reported ${usd}, which took spending to ${} against a budget of ${b}",
                        self.spent
                    ),
                ));
            }
        }
        Ok(out)
    }
}

/// A value as compact JSON, for messages.
pub fn show(v: &Value) -> String {
    crate::host::to_json(v).to_string()
}

fn show_scope(s: &BTreeMap<String, Value>) -> String {
    show(&Value::Map(s.clone()))
}
