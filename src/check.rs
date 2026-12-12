//! The checker. Phases run in the order the spec gives:
//! holes, effects, `Uncertain<T>`, checks, contracts. Before them come
//! three housekeeping phases: load, canonical form and name resolution.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use crate::expr;
use crate::model::{Check, Effects, Expr, Unit};
use crate::project::{HostFn, Project};
use crate::types::{Ty, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Phase {
    Load,
    Canonical,
    Resolve,
    Holes,
    Effects,
    Uncertain,
    Checks,
    Contracts,
}

impl fmt::Display for Phase {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = match self {
            Phase::Load => "load",
            Phase::Canonical => "canonical",
            Phase::Resolve => "resolve",
            Phase::Holes => "holes",
            Phase::Effects => "effects",
            Phase::Uncertain => "uncertain",
            Phase::Checks => "checks",
            Phase::Contracts => "contracts",
        };
        write!(f, "{s}")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Error,
    Warning,
    Note,
}

#[derive(Debug, Clone)]
pub struct Diag {
    pub phase: Phase,
    pub severity: Severity,
    pub unit: String,
    pub msg: String,
}

impl fmt::Display for Diag {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let sev = match self.severity {
            Severity::Error => "error",
            Severity::Warning => "warning",
            Severity::Note => "note",
        };
        write!(f, "{sev}[{}] {}: {}", self.phase, self.unit, self.msg)
    }
}

#[derive(Debug, Default)]
pub struct Report {
    pub diags: Vec<Diag>,
    /// unit id -> every hole it depends on, as `unit#hole`
    pub holes: BTreeMap<String, BTreeSet<String>>,
}

impl Report {
    pub fn errors(&self) -> usize {
        self.diags
            .iter()
            .filter(|d| d.severity == Severity::Error)
            .count()
    }
    pub fn errors_for(&self, unit: &str) -> usize {
        self.diags
            .iter()
            .filter(|d| d.severity == Severity::Error && d.unit == unit)
            .count()
    }
}

enum Callee<'a> {
    Unit(&'a Unit),
    Host(&'a HostFn),
}

impl Callee<'_> {
    fn inputs(&self) -> &BTreeMap<String, Ty> {
        match self {
            Callee::Unit(u) => &u.inputs,
            Callee::Host(h) => &h.inputs,
        }
    }
    fn effects(&self) -> &Effects {
        match self {
            Callee::Unit(u) => &u.effects,
            Callee::Host(h) => &h.effects,
        }
    }
    fn out(&self) -> Option<Ty> {
        match self {
            Callee::Unit(u) if u.outputs.len() == 1 => u.outputs.values().next().cloned(),
            Callee::Unit(_) => None,
            Callee::Host(h) => Some(h.out.clone()),
        }
    }
    fn is_unwrap_primitive(&self) -> bool {
        matches!(self, Callee::Host(h) if h.unwraps)
    }
}

struct Ctx<'a> {
    p: &'a Project,
    r: Report,
}

impl<'a> Ctx<'a> {
    fn d(&mut self, phase: Phase, severity: Severity, unit: &str, msg: impl Into<String>) {
        self.r.diags.push(Diag {
            phase,
            severity,
            unit: unit.to_string(),
            msg: msg.into(),
        });
    }
    fn callee(&self, name: &str) -> Option<Callee<'a>> {
        if name.starts_with("host/") {
            self.p.hosts.get(name).map(Callee::Host)
        } else {
            self.p.unit(name).map(Callee::Unit)
        }
    }
}

fn uncertain_msg(src: &Ty, dst: &Ty, what: &str) -> String {
    format!(
        "{what} is {src} but {dst} is expected; a model's guess cannot be used as a plain value. \
         Route it through an `unwraps` unit that has checks"
    )
}

/// Run every phase over a loaded project.
pub fn check(p: &Project) -> Report {
    let mut c = Ctx {
        p,
        r: Report::default(),
    };

    for (file, msg) in &p.load_errors {
        c.d(
            Phase::Load,
            Severity::Error,
            &file.display().to_string(),
            msg.clone(),
        );
    }

    // canonical form and duplicate ids
    let mut seen = BTreeSet::new();
    for uf in &p.units {
        let u = &uf.unit;
        if !seen.insert(u.id.clone()) {
            c.d(
                Phase::Resolve,
                Severity::Error,
                &u.id,
                format!("id is used by more than one file ({})", uf.path.display()),
            );
        }
        let canon = u.canonical();
        if uf.src != canon {
            let computed = u.compute_iface();
            let msg = match &u.iface {
                Some(stored) if *stored != computed => {
                    "iface is stale: in, out, contract or effects changed. Run `graft fmt`"
                }
                None => "no iface yet. Run `graft fmt`",
                _ => "file is not in canonical form. Run `graft fmt`",
            };
            c.d(Phase::Canonical, Severity::Error, &u.id, msg);
        }
    }

    // resolve names, bindings, cycles
    for uf in &p.units {
        resolve(&mut c, &uf.unit);
    }
    cycles(&mut c);

    // holes: transitive closure
    let ids: Vec<String> = p.units.iter().map(|u| u.unit.id.clone()).collect();
    for id in &ids {
        let mut acc = BTreeSet::new();
        let mut stack = vec![id.clone()];
        let mut visited = BTreeSet::new();
        while let Some(cur) = stack.pop() {
            if !visited.insert(cur.clone()) {
                continue;
            }
            if let Some(u) = p.unit(&cur) {
                for h in &u.holes {
                    acc.insert(format!("{}#{}", u.id, h.id));
                }
                for s in &u.body {
                    if !s.call.starts_with("host/") {
                        stack.push(s.call.clone());
                    }
                }
            }
        }
        c.r.holes.insert(id.clone(), acc);
    }
    for uf in &p.units {
        holes_phase(&mut c, &uf.unit);
    }
    for uf in &p.units {
        effects_phase(&mut c, &uf.unit);
    }
    for uf in &p.units {
        uncertain_phase(&mut c, &uf.unit);
    }
    for uf in &p.units {
        checks_phase(&mut c, &uf.unit);
    }
    for uf in &p.units {
        contracts_phase(&mut c, &uf.unit);
    }

    c.r.diags
        .sort_by(|a, b| (a.phase, &a.unit).cmp(&(b.phase, &b.unit)));
    c.r
}

fn resolve(c: &mut Ctx, u: &Unit) {
    let declared: BTreeSet<&str> = u.holes.iter().map(|h| h.id.as_str()).collect();
    if declared.len() != u.holes.len() {
        c.d(
            Phase::Resolve,
            Severity::Error,
            &u.id,
            "two holes share an id",
        );
    }
    let mut bound: BTreeSet<String> = BTreeSet::new();
    for (i, s) in u.body.iter().enumerate() {
        let at = format!("body step {} ({})", i + 1, s.call);
        match c.callee(&s.call) {
            None => c.d(
                Phase::Resolve,
                Severity::Error,
                &u.id,
                format!("{at}: no unit or host function named `{}`", s.call),
            ),
            Some(callee) => {
                let params = callee.inputs().clone();
                for k in params.keys() {
                    if !s.args.contains_key(k) {
                        c.d(
                            Phase::Resolve,
                            Severity::Error,
                            &u.id,
                            format!("{at}: missing argument `{k}`"),
                        );
                    }
                }
                for k in s.args.keys() {
                    if !params.contains_key(k) {
                        c.d(
                            Phase::Resolve,
                            Severity::Error,
                            &u.id,
                            format!("{at}: `{}` has no parameter `{k}`", s.call),
                        );
                    }
                }
                if callee.out().is_none() {
                    c.d(
                        Phase::Resolve,
                        Severity::Error,
                        &u.id,
                        format!("{at}: calling a unit with several outputs is not supported yet"),
                    );
                }
            }
        }
        for (k, e) in &s.args {
            match e {
                Expr::Input(f) if !u.inputs.contains_key(f) => c.d(
                    Phase::Resolve,
                    Severity::Error,
                    &u.id,
                    format!("{at}: `{k}` reads `$.{f}`, which is not an input"),
                ),
                Expr::Step(n) if !bound.contains(n) => c.d(
                    Phase::Resolve,
                    Severity::Error,
                    &u.id,
                    format!("{at}: `{k}` reads `${n}`, which no earlier step binds"),
                ),
                Expr::Hole(h) if !declared.contains(h.as_str()) => c.d(
                    Phase::Resolve,
                    Severity::Error,
                    &u.id,
                    format!("{at}: `{k}` reads `$hole.{h}`, which is not declared"),
                ),
                _ => {}
            }
        }
        if let Some(b) = &s.bind {
            if u.inputs.contains_key(b) {
                c.d(
                    Phase::Resolve,
                    Severity::Error,
                    &u.id,
                    format!("{at}: `as: {b}` shadows an input"),
                );
            }
            if !bound.insert(b.clone()) {
                c.d(
                    Phase::Resolve,
                    Severity::Error,
                    &u.id,
                    format!("{at}: `{b}` is bound twice"),
                );
            }
        }
    }
    let implicit = u.body.len() == 1 && u.body[0].bind.is_none() && u.outputs.len() == 1;
    if !implicit {
        for o in u.outputs.keys() {
            if !bound.contains(o) {
                c.d(
                    Phase::Resolve,
                    Severity::Error,
                    &u.id,
                    format!("output `{o}` is never bound; add `as: {o}` to a step"),
                );
            }
        }
    }
}

fn cycles(c: &mut Ctx) {
    fn visit(
        p: &Project,
        id: &str,
        path: &mut Vec<String>,
        done: &mut BTreeSet<String>,
        found: &mut Vec<String>,
    ) {
        if path.iter().any(|x| x == id) {
            found.push(format!("{} -> {id}", path.join(" -> ")));
            return;
        }
        if !done.insert(id.to_string()) {
            return;
        }
        if let Some(u) = p.unit(id) {
            path.push(id.to_string());
            for s in &u.body {
                if !s.call.starts_with("host/") {
                    visit(p, &s.call, path, done, found);
                }
            }
            path.pop();
        }
    }
    let mut found = Vec::new();
    let mut done = BTreeSet::new();
    for uf in &c.p.units {
        visit(c.p, &uf.unit.id, &mut Vec::new(), &mut done, &mut found);
    }
    for f in found {
        let unit = f.split(" -> ").next().unwrap_or_default().to_string();
        c.d(
            Phase::Resolve,
            Severity::Error,
            &unit,
            format!("call cycle: {f}"),
        );
    }
}

fn holes_phase(c: &mut Ctx, u: &Unit) {
    let used: BTreeSet<&str> = u.hole_refs().into_iter().collect();
    for h in &u.holes {
        if !used.contains(h.id.as_str()) {
            c.d(
                Phase::Holes,
                Severity::Warning,
                &u.id,
                format!("hole `{}` is declared but never used", h.id),
            );
        }
    }
    // A literal passed where a Confidence is expected hides a policy choice.
    for (i, s) in u.body.iter().enumerate() {
        let Some(callee) = c.callee(&s.call) else {
            continue;
        };
        let params = callee.inputs().clone();
        for (k, e) in &s.args {
            if let (Expr::Lit(v), Some(Ty::Confidence)) = (e, params.get(k)) {
                let shown = match v {
                    Value::Float(x) => crate::emit::float_repr(*x),
                    Value::Int(x) => x.to_string(),
                    other => format!("{other:?}"),
                };
                c.d(
                    Phase::Holes,
                    Severity::Error,
                    &u.id,
                    format!(
                        "body step {} ({}): `{k}: {shown}` hides a policy choice in working code. \
                         Declare a hole, or take it as an input",
                        i + 1,
                        s.call
                    ),
                );
            }
        }
    }
    let all = c.r.holes.get(&u.id).cloned().unwrap_or_default();
    if !all.is_empty() {
        let list: Vec<_> = all.into_iter().collect();
        c.d(
            Phase::Holes,
            Severity::Note,
            &u.id,
            format!(
                "builds, but cannot be marked done or shipped until these holes are filled: {}",
                list.join(", ")
            ),
        );
    }
}

fn effects_phase(c: &mut Ctx, u: &Unit) {
    for (i, s) in u.body.iter().enumerate() {
        let Some(callee) = c.callee(&s.call) else {
            continue;
        };
        let excess = callee.effects().excess_over(&u.effects);
        if !excess.is_empty() {
            c.d(
                Phase::Effects,
                Severity::Error,
                &u.id,
                format!(
                    "body step {} calls `{}`, which needs {} that this unit does not declare",
                    i + 1,
                    s.call,
                    excess.join(", ")
                ),
            );
        }
    }
}

fn uncertain_phase(c: &mut Ctx, u: &Unit) {
    let mut env: BTreeMap<String, Ty> = BTreeMap::new();
    let mut last: Option<Ty> = None;
    for (i, s) in u.body.iter().enumerate() {
        let at = format!("body step {} ({})", i + 1, s.call);
        let Some(callee) = c.callee(&s.call) else {
            continue;
        };
        if callee.is_unwrap_primitive() && !u.unwraps {
            c.d(
                Phase::Uncertain,
                Severity::Error,
                &u.id,
                format!("{at}: `{}` turns Uncertain<T> into T; only a unit marked `unwraps: true` may call it", s.call),
            );
        }
        let params = callee.inputs().clone();
        for (k, e) in &s.args {
            let Some(want) = params.get(k) else { continue };
            let got = match e {
                Expr::Input(f) => u.inputs.get(f).cloned(),
                Expr::Step(n) => env.get(n).cloned(),
                Expr::Hole(h) => u.holes.iter().find(|x| &x.id == h).map(|x| x.ty.clone()),
                Expr::Lit(v) => {
                    if let Err(msg) = v.conform(want) {
                        c.d(
                            Phase::Uncertain,
                            Severity::Error,
                            &u.id,
                            format!("{at}: argument `{k}`: {msg}"),
                        );
                    }
                    None
                }
            };
            if let Some(got) = got {
                if !got.assignable_to(want) {
                    let what = format!("{at}: argument `{k}`");
                    let msg = if got.contains_uncertain() && !want.contains_uncertain() {
                        uncertain_msg(&got, want, &what)
                    } else {
                        format!("{what} is {got} but {want} is expected")
                    };
                    c.d(Phase::Uncertain, Severity::Error, &u.id, msg);
                }
            }
        }
        let out = callee.out();
        if let (Some(b), Some(t)) = (&s.bind, &out) {
            env.insert(b.clone(), t.clone());
        }
        last = out;
    }
    let implicit = u.body.len() == 1 && u.body[0].bind.is_none() && u.outputs.len() == 1;
    for (o, want) in &u.outputs {
        let got = if implicit {
            last.clone()
        } else {
            env.get(o).cloned()
        };
        if let Some(got) = got {
            if !got.assignable_to(want) {
                let what = format!("output `{o}`");
                let msg = if got.contains_uncertain() && !want.contains_uncertain() {
                    uncertain_msg(&got, want, &what)
                } else {
                    format!("{what} is {got} but declared {want}")
                };
                c.d(Phase::Uncertain, Severity::Error, &u.id, msg);
            }
        }
    }
    if u.unwraps
        && !u
            .checks
            .iter()
            .any(|ch| matches!(ch, Check::Example { .. }))
    {
        c.d(
            Phase::Uncertain,
            Severity::Error,
            &u.id,
            "an `unwraps` unit must have at least one example check",
        );
    }
}

fn scope_names(u: &Unit) -> BTreeSet<String> {
    u.inputs.keys().chain(u.outputs.keys()).cloned().collect()
}

fn check_expr_names(
    c: &mut Ctx,
    u: &Unit,
    phase: Phase,
    label: &str,
    src: &str,
    extra: &BTreeSet<String>,
) -> Option<expr::E> {
    match expr::parse(src) {
        Err(e) => {
            c.d(
                phase,
                Severity::Error,
                &u.id,
                format!("{label} `{src}` does not parse: {e}"),
            );
            None
        }
        Ok(e) => {
            let (mut names, mut bad) = (Vec::new(), Vec::new());
            expr::names(&e, &mut names, &mut bad);
            let scope = scope_names(u);
            for n in names {
                if !scope.contains(&n) && !extra.contains(&n) {
                    c.d(
                        phase,
                        Severity::Error,
                        &u.id,
                        format!("{label} `{src}` uses unknown name `{n}`"),
                    );
                }
            }
            for a in bad {
                c.d(
                    phase,
                    Severity::Error,
                    &u.id,
                    format!("{label} `{src}` uses unknown accessor `.{a}`"),
                );
            }
            Some(e)
        }
    }
}

fn checks_phase(c: &mut Ctx, u: &Unit) {
    if u.checks.is_empty() {
        c.d(Phase::Checks, Severity::Warning, &u.id, "no checks");
    }
    for ch in &u.checks {
        if let Check::Property { expect, for_all } = ch {
            for (k, t) in for_all {
                match u.inputs.get(k) {
                    None => c.d(
                        Phase::Checks,
                        Severity::Error,
                        &u.id,
                        format!("property ranges over `{k}`, which is not an input"),
                    ),
                    Some(want) if !t.assignable_to(want) => c.d(
                        Phase::Checks,
                        Severity::Error,
                        &u.id,
                        format!("property draws `{k}` from {t}, but the input is {want}"),
                    ),
                    _ => {}
                }
            }
            check_expr_names(c, u, Phase::Checks, "property", expect, &BTreeSet::new());
        }
    }
}

fn contracts_phase(c: &mut Ctx, u: &Unit) {
    let examples: Vec<_> = u
        .checks
        .iter()
        .filter_map(|ch| match ch {
            Check::Example { input, output } => Some((input, output)),
            _ => None,
        })
        .collect();
    for clause in &u.contract {
        let Some(e) =
            check_expr_names(c, u, Phase::Contracts, "contract", clause, &BTreeSet::new())
        else {
            continue;
        };
        if examples.is_empty() {
            c.d(
                Phase::Contracts,
                Severity::Note,
                &u.id,
                format!("contract `{clause}` is not exercised by any example"),
            );
        }
        for (n, (input, output)) in examples.iter().enumerate() {
            let mut scope: BTreeMap<String, Value> = (*input).clone();
            scope.extend(output.iter().map(|(k, v)| (k.clone(), v.clone())));
            match expr::eval(&e, &scope) {
                Ok(true) => {}
                Ok(false) => c.d(
                    Phase::Contracts,
                    Severity::Error,
                    &u.id,
                    format!("contract `{clause}` fails on example {}", n + 1),
                ),
                Err(msg) => c.d(
                    Phase::Contracts,
                    Severity::Error,
                    &u.id,
                    format!(
                        "contract `{clause}` cannot be evaluated on example {}: {msg}",
                        n + 1
                    ),
                ),
            }
        }
    }
}
