//! `graft test`: run every unit's checks through the interpreter.
//!
//! Example checks run once for each combination of hole options (capped),
//! so a policy choice that is still open is tested on every option it
//! might take. Property checks draw seeded random inputs and must hold on
//! every case; the contract is checked on every call too. A check whose
//! host functions have no implementation is skipped, not passed.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use crate::expr;
use crate::gen::{self, Rng};
use crate::host::Host;
use crate::model::{Check, Unit};
use crate::project::Project;
use crate::run::{show, ErrorKind, Limits, RunError, Runtime};
use crate::types::Value;

#[derive(Debug, Clone)]
pub struct Options {
    /// random cases per property check
    pub cases: usize,
    pub seed: u64,
    /// most hole combinations to try per check
    pub max_combos: usize,
    /// hole values that are not varied, by `unit#hole`
    pub fixed_holes: BTreeMap<String, Value>,
    pub budget_usd: Option<f64>,
    /// per run, in milliseconds
    pub timeout_ms: Option<u64>,
}

impl Default for Options {
    fn default() -> Options {
        Options {
            cases: 100,
            seed: 0x0067_7261_6674,
            max_combos: 16,
            fixed_holes: BTreeMap::new(),
            budget_usd: None,
            timeout_ms: Some(10_000),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Status {
    Pass,
    Fail(String),
    Skip(String),
}

#[derive(Debug, Clone)]
pub struct Outcome {
    pub unit: String,
    /// `example 1`, `property 2`
    pub check: String,
    /// the hole values this run used
    pub holes: BTreeMap<String, Value>,
    pub status: Status,
}

impl fmt::Display for Outcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (tag, detail) = match &self.status {
            Status::Pass => ("pass", String::new()),
            Status::Fail(m) => ("FAIL", format!("\n      {m}")),
            Status::Skip(m) => ("skip", format!(" ({m})")),
        };
        let holes = if self.holes.is_empty() {
            String::new()
        } else {
            format!(
                " with {}",
                self.holes
                    .iter()
                    .map(|(k, v)| format!("{k}={}", show(v)))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        };
        write!(f, "{tag} {} {}{holes}{detail}", self.unit, self.check)
    }
}

/// Every hole reachable from `id`, in call order, as (`unit#hole`, options).
pub fn reachable_holes(p: &Project, id: &str) -> Vec<(String, Vec<Value>)> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    let mut stack = vec![id.to_string()];
    while let Some(cur) = stack.pop() {
        if !seen.insert(cur.clone()) {
            continue;
        }
        if let Some(u) = p.unit(&cur) {
            for h in &u.holes {
                out.push((format!("{}#{}", u.id, h.id), h.options.clone()));
            }
            for s in u.body.iter().rev() {
                if !s.call.starts_with("host/") {
                    stack.push(s.call.clone());
                }
            }
        }
    }
    out
}

/// Hole assignments to try, or why there are none.
fn combos(
    p: &Project,
    id: &str,
    opts: &Options,
) -> Result<(Vec<BTreeMap<String, Value>>, bool), String> {
    let mut sets: Vec<(String, Vec<Value>)> = Vec::new();
    for (key, options) in reachable_holes(p, id) {
        if let Some(v) = opts.fixed_holes.get(&key) {
            sets.push((key, vec![v.clone()]));
        } else if options.is_empty() {
            return Err(format!(
                "hole `{key}` has no options; pass --hole {key}=VALUE"
            ));
        } else {
            sets.push((key, options));
        }
    }
    let mut out = vec![BTreeMap::new()];
    let mut capped = false;
    for (key, options) in sets {
        let mut next = Vec::new();
        'outer: for base in &out {
            for v in &options {
                if next.len() >= opts.max_combos {
                    capped = true;
                    break 'outer;
                }
                let mut m = base.clone();
                m.insert(key.clone(), v.clone());
                next.push(m);
            }
        }
        out = next;
    }
    Ok((out, capped))
}

fn limits(opts: &Options) -> Limits {
    Limits {
        budget_usd: opts.budget_usd,
        deadline: opts
            .timeout_ms
            .map(|ms| std::time::Instant::now() + std::time::Duration::from_millis(ms)),
    }
}

fn run_once(
    p: &Project,
    host: &mut dyn Host,
    id: &str,
    holes: &BTreeMap<String, Value>,
    input: &BTreeMap<String, Value>,
    opts: &Options,
) -> Result<BTreeMap<String, Value>, RunError> {
    Runtime::new(p, host)
        .limits(limits(opts))
        .holes(holes.clone())
        .run(id, input)
        .map(|o| o.outputs)
}

fn seed_for(base: u64, unit: &str, n: usize) -> u64 {
    // FNV-1a over the unit id and check number, mixed with the base seed
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in unit.bytes().chain((n as u64).to_le_bytes()) {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h ^ base
}

/// Run the checks of `unit` (or of every unit).
pub fn test(p: &Project, host: &mut dyn Host, unit: Option<&str>, opts: &Options) -> Vec<Outcome> {
    let mut out = Vec::new();
    for uf in &p.units {
        let u = &uf.unit;
        if unit.is_some_and(|x| x != u.id) {
            continue;
        }
        test_unit(p, host, u, opts, &mut out);
    }
    out
}

fn test_unit(p: &Project, host: &mut dyn Host, u: &Unit, opts: &Options, out: &mut Vec<Outcome>) {
    let (combos, capped) = match combos(p, &u.id, opts) {
        Ok(c) => c,
        Err(m) => {
            for (n, ch) in u.checks.iter().enumerate() {
                out.push(Outcome {
                    unit: u.id.clone(),
                    check: label(ch, n),
                    holes: BTreeMap::new(),
                    status: Status::Skip(m.clone()),
                });
            }
            return;
        }
    };
    for (n, ch) in u.checks.iter().enumerate() {
        for holes in &combos {
            let status = match ch {
                Check::Example { input, output } => {
                    example(p, host, &u.id, holes, input, output, opts)
                }
                Check::Property { expect, for_all } => {
                    property(p, host, u, n, holes, expect, for_all, opts)
                }
            };
            out.push(Outcome {
                unit: u.id.clone(),
                check: label(ch, n),
                holes: holes.clone(),
                status,
            });
        }
        if capped {
            out.push(Outcome {
                unit: u.id.clone(),
                check: label(ch, n),
                holes: BTreeMap::new(),
                status: Status::Skip(format!(
                    "only the first {} hole combinations were tried",
                    opts.max_combos
                )),
            });
        }
    }
}

fn label(ch: &Check, n: usize) -> String {
    match ch {
        Check::Example { .. } => format!("check {} (example)", n + 1),
        Check::Property { expect, .. } => format!("check {} (property `{expect}`)", n + 1),
    }
}

fn skip_or_fail(e: RunError) -> Status {
    if e.kind == ErrorKind::MissingHost {
        Status::Skip(e.msg)
    } else {
        Status::Fail(e.to_string())
    }
}

fn example(
    p: &Project,
    host: &mut dyn Host,
    id: &str,
    holes: &BTreeMap<String, Value>,
    input: &BTreeMap<String, Value>,
    want: &BTreeMap<String, Value>,
    opts: &Options,
) -> Status {
    match run_once(p, host, id, holes, input, opts) {
        Err(e) => skip_or_fail(e),
        Ok(got) => {
            let mut diffs = Vec::new();
            for (k, w) in want {
                match got.get(k) {
                    Some(g) if g == w => {}
                    Some(g) => diffs.push(format!("`{k}` is {}, expected {}", show(g), show(w))),
                    None => diffs.push(format!("no output `{k}`")),
                }
            }
            if diffs.is_empty() {
                Status::Pass
            } else {
                Status::Fail(format!(
                    "input {}: {}",
                    show(&Value::Map(input.clone())),
                    diffs.join("; ")
                ))
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn property(
    p: &Project,
    host: &mut dyn Host,
    u: &Unit,
    n: usize,
    holes: &BTreeMap<String, Value>,
    expect: &str,
    for_all: &BTreeMap<String, crate::types::Ty>,
    opts: &Options,
) -> Status {
    let e = match expr::parse(expect) {
        Ok(e) => e,
        Err(m) => return Status::Fail(format!("`{expect}` does not parse: {m}")),
    };
    let seed = seed_for(opts.seed, &u.id, n);
    let mut r = Rng::new(seed);
    for case in 1..=opts.cases {
        let input: BTreeMap<String, Value> = u
            .inputs
            .iter()
            .map(|(k, t)| (k.clone(), gen::value(for_all.get(k).unwrap_or(t), &mut r)))
            .collect();
        let shown = show(&Value::Map(input.clone()));
        let got = match run_once(p, host, &u.id, holes, &input, opts) {
            Ok(o) => o,
            Err(e) if e.kind == ErrorKind::MissingHost => return Status::Skip(e.msg),
            Err(e) => {
                return Status::Fail(format!(
                    "case {case} of {} (base seed {}) on input {shown}: {e}",
                    opts.cases, opts.seed
                ))
            }
        };
        let mut scope = input.clone();
        scope.extend(got.clone());
        match expr::eval(&e, &scope) {
            Ok(true) => {}
            Ok(false) => {
                return Status::Fail(format!(
                    "case {case} of {} (base seed {}): `{expect}` is false for input {shown}, output {}",
                    opts.cases,
                    opts.seed,
                    show(&Value::Map(got))
                ))
            }
            Err(m) => {
                return Status::Fail(format!(
                    "case {case}: `{expect}` cannot be evaluated on input {shown}: {m}"
                ))
            }
        }
    }
    Status::Pass
}
