//! Host functions: the code Graft calls but does not contain.
//!
//! A project declares each host function's signature and effects in
//! `host.yaml`. At run time a [`Host`] supplies the implementation. The
//! [`Registry`] tries, in order:
//!
//! 1. **fixtures**: recorded calls from `fixtures.yaml`, matched on exact
//!    arguments. Use them for tests and for anything slow, costly or
//!    nondeterministic, such as a model call.
//! 2. **built-ins**: a small standard library written in Rust (see
//!    [`BUILTINS`] and `std/host.yaml`).
//! 3. **a process host**: any program that speaks the JSON-lines protocol
//!    below on stdin and stdout.
//!
//! The runtime checks every argument and every result against the declared
//! types, so a host cannot hand back a plain value where `Uncertain<T>` was
//! declared.
//!
//! ## Process protocol
//!
//! One JSON object per line. Graft writes:
//!
//! ```json
//! {"id": 1, "fn": "host/llm.classify", "args": {"text": "..."}, "effects": {"net": true, "llm": true}}
//! ```
//!
//! and the program answers on one line with either
//!
//! ```json
//! {"id": 1, "ok": {"confidence": 0.93, "value": "cancel"}, "usd": 0.00011}
//! ```
//!
//! or `{"id": 1, "error": "message"}`. `usd` is optional; when present it is
//! what the call really cost and counts against the budget. The effects are
//! sent so the program can refuse calls it was not set up for, and Graft
//! enforces them where the platform allows: see [`crate::sandbox`] for the
//! time, memory, CPU, network and file limits a process host runs under.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use crate::model::{value, Effects};
use crate::project::HostFn;
use crate::sandbox::{self, Policy, Protections};
use crate::types::{time_to_unix, unix_to_time, Ty, Value};
use crate::yaml::{parse, Node};

/// What a host returns for one call.
#[derive(Debug, Clone, PartialEq)]
pub struct Reply {
    pub out: Value,
    /// what the call really cost, if the host knows
    pub usd: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum HostError {
    /// no implementation is available for this function
    Missing,
    /// the implementation ran and failed
    Failed(String),
}

/// Something that can run host functions.
pub trait Host {
    fn call(&mut self, decl: &HostFn, args: &BTreeMap<String, Value>) -> Result<Reply, HostError>;
}

/// A built-in host function.
pub type Builtin = fn(&BTreeMap<String, Value>) -> Result<Value, String>;

/// Built-in host functions, by name. Their signatures are in `std/host.yaml`.
pub const BUILTINS: &[(&str, Builtin)] = &[
    ("host/datetime.parse", datetime_parse),
    ("host/uncertain.at_least", uncertain_at_least),
    ("host/text.lower", text_lower),
    ("host/text.trim", text_trim),
    ("host/text.contains", text_contains),
    ("host/text.length", text_length),
    ("host/list.length", list_length),
    ("host/math.add", math_add),
    ("host/math.mul", math_mul),
];

fn arg<'a>(a: &'a BTreeMap<String, Value>, k: &str) -> Result<&'a Value, String> {
    a.get(k).ok_or_else(|| format!("missing argument `{k}`"))
}

fn str_arg<'a>(a: &'a BTreeMap<String, Value>, k: &str) -> Result<&'a str, String> {
    match arg(a, k)? {
        Value::Str(s) => Ok(s),
        other => Err(format!(
            "`{k}` must be a string, found {}",
            other.describe()
        )),
    }
}

fn num_arg(a: &BTreeMap<String, Value>, k: &str) -> Result<f64, String> {
    match arg(a, k)? {
        Value::Int(i) => Ok(*i as f64),
        Value::Float(f) => Ok(*f),
        other => Err(format!(
            "`{k}` must be a number, found {}",
            other.describe()
        )),
    }
}

/// `text` (RFC 3339 / ISO 8601, with `Z` or an offset; or with no zone,
/// read in `zone`, which must then be `UTC`) to a UTC time with whole seconds.
fn datetime_parse(a: &BTreeMap<String, Value>) -> Result<Value, String> {
    let text = str_arg(a, "text")?.trim();
    let zone = str_arg(a, "zone")?;
    let full = if crate::types::parse_time(text).is_some() {
        text.to_string()
    } else if zone == "UTC" {
        format!("{text}Z")
    } else {
        return Err(format!(
            "`{text}` has no zone, and zone `{zone}` is not supported; only UTC is"
        ));
    };
    let secs = time_to_unix(&full).ok_or_else(|| format!("`{text}` is not an ISO 8601 time"))?;
    unix_to_time(secs)
        .map(Value::Str)
        .ok_or_else(|| format!("`{text}` falls outside years 0000 to 9999 in UTC"))
}

/// `value.value` when `value.confidence >= min_confidence`, else `fallback`.
fn uncertain_at_least(a: &BTreeMap<String, Value>) -> Result<Value, String> {
    let Value::Map(v) = arg(a, "value")? else {
        return Err("`value` must be an Uncertain value".into());
    };
    let conf = match v.get("confidence") {
        Some(Value::Float(f)) => *f,
        Some(Value::Int(i)) => *i as f64,
        _ => return Err("`value` has no confidence".into()),
    };
    let min = num_arg(a, "min_confidence")?;
    Ok(if conf >= min {
        v.get("value").cloned().ok_or("`value` has no value")?
    } else {
        arg(a, "fallback")?.clone()
    })
}

fn text_lower(a: &BTreeMap<String, Value>) -> Result<Value, String> {
    Ok(Value::Str(str_arg(a, "text")?.to_lowercase()))
}

fn text_trim(a: &BTreeMap<String, Value>) -> Result<Value, String> {
    Ok(Value::Str(str_arg(a, "text")?.trim().to_string()))
}

fn text_contains(a: &BTreeMap<String, Value>) -> Result<Value, String> {
    Ok(Value::Bool(
        str_arg(a, "text")?.contains(str_arg(a, "part")?),
    ))
}

fn text_length(a: &BTreeMap<String, Value>) -> Result<Value, String> {
    Ok(Value::Int(str_arg(a, "text")?.chars().count() as i64))
}

fn list_length(a: &BTreeMap<String, Value>) -> Result<Value, String> {
    match arg(a, "items")? {
        Value::List(l) => Ok(Value::Int(l.len() as i64)),
        other => Err(format!(
            "`items` must be a list, found {}",
            other.describe()
        )),
    }
}

fn int_op(
    a: &BTreeMap<String, Value>,
    f: fn(i64, i64) -> Option<i64>,
    g: fn(f64, f64) -> f64,
) -> Result<Value, String> {
    match (arg(a, "a")?, arg(a, "b")?) {
        (Value::Int(x), Value::Int(y)) => f(*x, *y)
            .map(Value::Int)
            .ok_or_else(|| "integer overflow".to_string()),
        _ => Ok(Value::Float(g(num_arg(a, "a")?, num_arg(a, "b")?))),
    }
}

fn math_add(a: &BTreeMap<String, Value>) -> Result<Value, String> {
    int_op(a, i64::checked_add, |x, y| x + y)
}

fn math_mul(a: &BTreeMap<String, Value>) -> Result<Value, String> {
    int_op(a, i64::checked_mul, |x, y| x * y)
}

/// One recorded call.
#[derive(Debug, Clone, PartialEq)]
pub struct Fixture {
    pub args: BTreeMap<String, Value>,
    pub out: Value,
    pub usd: Option<f64>,
}

/// Load `fixtures.yaml`: a map from host function name to a list of
/// `{in: {...}, out: ..., usd: 0.0001}` records. Values are checked
/// against the declared signature.
pub fn load_fixtures(
    src: &str,
    hosts: &BTreeMap<String, HostFn>,
) -> Result<BTreeMap<String, Vec<Fixture>>, String> {
    let node = parse(src).map_err(|e| format!("fixtures.yaml: {e}"))?;
    let Node::Map(m, _) = node else {
        return Err("fixtures.yaml: expected a map from host function to records".into());
    };
    let mut out = BTreeMap::new();
    for (name, recs) in &m {
        let decl = hosts
            .get(name)
            .ok_or_else(|| format!("fixtures.yaml: `{name}` is not declared in host.yaml"))?;
        let Node::Seq(items, _) = recs else {
            return Err(format!("fixtures.yaml: `{name}` must be a list of records"));
        };
        let mut list = Vec::new();
        for (i, r) in items.iter().enumerate() {
            let at = format!("{name}[{i}]");
            let Node::Map(rm, _) = r else {
                return Err(format!("fixtures.yaml: {at}: expected a map"));
            };
            let rm: BTreeMap<&str, &Node> = rm.iter().map(|(k, v)| (k.as_str(), v)).collect();
            for k in rm.keys() {
                if !["in", "out", "usd"].contains(k) {
                    return Err(format!("fixtures.yaml: {at}: unknown field `{k}`"));
                }
            }
            let input = rm
                .get("in")
                .copied()
                .ok_or_else(|| format!("fixtures.yaml: {at}: missing `in`"))?;
            let Value::Map(raw) = value(input, &format!("{at}.in")).map_err(|e| e.to_string())?
            else {
                return Err(format!("fixtures.yaml: {at}.in: expected a map"));
            };
            let args = conform_args(&raw, &decl.inputs)
                .map_err(|e| format!("fixtures.yaml: {at}.in: {e}"))?;
            let o = rm
                .get("out")
                .copied()
                .ok_or_else(|| format!("fixtures.yaml: {at}: missing `out`"))?;
            let outv = value(o, &format!("{at}.out"))
                .map_err(|e| e.to_string())?
                .conform(&decl.out)
                .map_err(|e| format!("fixtures.yaml: {at}.out: {e}"))?;
            let usd = match rm.get("usd").copied() {
                None => None,
                Some(n) => match value(n, &format!("{at}.usd")).map_err(|e| e.to_string())? {
                    Value::Int(i) if i >= 0 => Some(i as f64),
                    Value::Float(f) if f >= 0.0 => Some(f),
                    _ => return Err(format!("fixtures.yaml: {at}.usd: expected a number >= 0")),
                },
            };
            list.push(Fixture {
                args,
                out: outv,
                usd,
            });
        }
        out.insert(name.clone(), list);
    }
    Ok(out)
}

/// Check a map of arguments against declared parameters: every parameter
/// present, no extras, each value of its type.
pub fn conform_args(
    got: &BTreeMap<String, Value>,
    want: &BTreeMap<String, Ty>,
) -> Result<BTreeMap<String, Value>, String> {
    for k in got.keys() {
        if !want.contains_key(k) {
            return Err(format!("unexpected field `{k}`"));
        }
    }
    let mut out = BTreeMap::new();
    for (k, t) in want {
        let v = match got.get(k) {
            Some(v) => v,
            None if matches!(t, Ty::Option(_)) => &Value::Null,
            None => return Err(format!("missing field `{k}` ({t})")),
        };
        out.insert(k.clone(), v.conform(t).map_err(|e| format!("`{k}`: {e}"))?);
    }
    Ok(out)
}

/// A program that answers host calls over JSON lines, run under the limits
/// and sandbox of a [`Policy`].
pub struct Process {
    child: Child,
    stdin: Option<ChildStdin>,
    lines: Receiver<std::io::Result<String>>,
    next_id: u64,
    guard: sandbox::Guard,
    policy: Policy,
    protections: Protections,
    deadline: Option<Instant>,
    stopped: Option<String>,
}

impl Process {
    /// Start `cmd` through the system shell with the default [`Policy`]: no
    /// network, reads limited to the system and the current directory, no
    /// writes, 2 GiB of memory, 60 s of CPU and 30 s per call.
    pub fn spawn(cmd: &str) -> Result<Process, String> {
        Process::spawn_with(cmd, &Policy::default(), Path::new("."))
    }

    /// Start `cmd` under `policy`. `project` is the project directory; the
    /// host may read it.
    pub fn spawn_with(cmd: &str, policy: &Policy, project: &Path) -> Result<Process, String> {
        let project = project
            .canonicalize()
            .unwrap_or_else(|_| project.to_path_buf());
        let (mut c, mut protections, mut guard) = sandbox::command(cmd, policy, &project);
        let mut child = c
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|e| format!("cannot start host process `{cmd}`: {e}"))?;
        guard.attach(&child, policy);
        #[cfg(windows)]
        if !guard.attached() {
            protections.memory = false;
            protections.cpu = false;
        }
        #[cfg(not(windows))]
        let _ = &mut protections;
        let stdin = child.stdin.take().ok_or("host process has no stdin")?;
        let stdout = child.stdout.take().ok_or("host process has no stdout")?;
        let (tx, lines) = mpsc::channel();
        std::thread::spawn(move || {
            let mut r = BufReader::new(stdout);
            loop {
                let mut line = String::new();
                match r.read_line(&mut line) {
                    Ok(0) => break,
                    Ok(_) => {
                        if tx.send(Ok(line)).is_err() {
                            break;
                        }
                    }
                    Err(e) => {
                        let _ = tx.send(Err(e));
                        break;
                    }
                }
            }
        });
        Ok(Process {
            child,
            stdin: Some(stdin),
            lines,
            next_id: 1,
            guard,
            policy: policy.clone(),
            protections,
            deadline: None,
            stopped: None,
        })
    }

    /// The protections in force for this process.
    pub fn protections(&self) -> &Protections {
        &self.protections
    }

    /// The policy the process was started with.
    pub fn policy(&self) -> &Policy {
        &self.policy
    }

    /// Stop waiting for an answer at `deadline`, even if the per-call
    /// timeout is longer. A run's `--timeout-ms` sets this.
    pub fn set_deadline(&mut self, deadline: Option<Instant>) {
        self.deadline = deadline;
    }

    fn stop(&mut self, why: String) -> String {
        self.guard.kill(&mut self.child);
        let _ = self.child.wait();
        self.stdin = None;
        self.stopped = Some(why.clone());
        why
    }

    /// Why the process ended, once it has.
    fn exit_reason(&mut self) -> String {
        let start = Instant::now();
        loop {
            match self.child.try_wait() {
                Ok(Some(st)) => return describe_exit(st),
                Ok(None) if start.elapsed() < Duration::from_millis(500) => {
                    std::thread::sleep(Duration::from_millis(10))
                }
                _ => return "closed its output without answering".into(),
            }
        }
    }

    fn call(&mut self, decl: &HostFn, args: &BTreeMap<String, Value>) -> Result<Reply, HostError> {
        let fail = |m: String| HostError::Failed(format!("host process: {m}"));
        if let Some(why) = &self.stopped {
            return Err(fail(format!("was stopped earlier: {why}")));
        }
        let id = self.next_id;
        self.next_id += 1;
        let req = serde_json::json!({
            "id": id,
            "fn": decl.name,
            "args": to_json(&Value::Map(args.clone())),
            "effects": effects_json(&decl.effects),
        });
        let wrote = match self.stdin.as_mut() {
            Some(w) => writeln!(w, "{req}").and_then(|_| w.flush()),
            None => Err(std::io::Error::other("no stdin")),
        };
        if wrote.is_err() {
            let why = self.exit_reason();
            return Err(fail(self.stop(why)));
        }
        let now = Instant::now();
        let mut wait = self.policy.call_timeout;
        let mut by_deadline = false;
        if let Some(d) = self.deadline {
            let left = d.saturating_duration_since(now);
            if wait.is_none_or(|w| left < w) {
                wait = Some(left);
                by_deadline = true;
            }
        }
        let got = match wait {
            Some(w) => self.lines.recv_timeout(w),
            None => self
                .lines
                .recv()
                .map_err(|_| RecvTimeoutError::Disconnected),
        };
        let line = match got {
            Ok(Ok(line)) => line,
            Ok(Err(e)) => return Err(fail(self.stop(format!("read failed: {e}")))),
            Err(RecvTimeoutError::Timeout) => {
                let ms = wait.map(|w| w.as_millis()).unwrap_or(0);
                let what = if by_deadline {
                    "the run's deadline passed"
                } else {
                    "the per-call timeout passed"
                };
                return Err(fail(self.stop(format!(
                    "no answer to `{}` after {ms} ms ({what}); the process was stopped",
                    decl.name
                ))));
            }
            Err(RecvTimeoutError::Disconnected) => {
                let why = self.exit_reason();
                return Err(fail(self.stop(why)));
            }
        };
        let v: serde_json::Value = serde_json::from_str(line.trim())
            .map_err(|e| fail(format!("answer is not JSON: {e}")))?;
        if v.get("id").and_then(serde_json::Value::as_u64) != Some(id) {
            return Err(fail(format!("answer has the wrong id (wanted {id})")));
        }
        if let Some(e) = v.get("error") {
            if e.as_str() == Some("missing") {
                return Err(HostError::Missing);
            }
            return Err(HostError::Failed(match e.as_str() {
                Some(s) => s.to_string(),
                None => e.to_string(),
            }));
        }
        let ok = v
            .get("ok")
            .ok_or_else(|| fail("answer has neither `ok` nor `error`".into()))?;
        let usd = match v.get("usd") {
            None | Some(serde_json::Value::Null) => None,
            Some(u) => Some(
                u.as_f64()
                    .filter(|x| *x >= 0.0)
                    .ok_or_else(|| fail("`usd` must be a number >= 0".into()))?,
            ),
        };
        Ok(Reply {
            out: from_json(ok).map_err(fail)?,
            usd,
        })
    }
}

/// The policy for a process host serving `hosts`: network if any function
/// it may serve declares `net`, and the union of their declared `read` and
/// `write` paths, resolved against the project directory. Functions the
/// built-ins answer are left out when `builtins` is true. Limits are the
/// [`Policy`] defaults.
pub fn process_policy(project: &Path, hosts: &BTreeMap<String, HostFn>, builtins: bool) -> Policy {
    let base = project_dir(project);
    let mut p = Policy::default();
    for h in hosts.values() {
        if builtins && BUILTINS.iter().any(|(n, _)| *n == h.name) {
            continue;
        }
        p.net |= h.effects.net;
        p.read.extend(sandbox::resolve(&base, &h.effects.read));
        p.write.extend(sandbox::resolve(&base, &h.effects.write));
    }
    p.read.sort();
    p.read.dedup();
    p.write.sort();
    p.write.dedup();
    p
}

/// The directory of a project given as a directory or as a unit file.
pub fn project_dir(project: &Path) -> std::path::PathBuf {
    let d = if project.is_dir() {
        project.to_path_buf()
    } else {
        match project.parent() {
            Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
            _ => Path::new(".").to_path_buf(),
        }
    };
    d.canonicalize().unwrap_or(d)
}

fn describe_exit(st: std::process::ExitStatus) -> String {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(sig) = st.signal() {
            let what = match sig {
                libc::SIGXCPU => "it used up its CPU time limit (SIGXCPU)",
                libc::SIGKILL => "it was killed (SIGKILL), usually by the CPU time limit",
                libc::SIGSYS => "it made a blocked system call (SIGSYS)",
                libc::SIGSEGV => "it crashed (SIGSEGV)",
                libc::SIGABRT => "it aborted (SIGABRT), often after failing to get memory",
                _ => "it was stopped by a signal",
            };
            return format!("exited without answering: {what}, signal {sig}");
        }
    }
    match st.code() {
        // a shell reports a child killed by signal n as 128 + n
        #[cfg(unix)]
        Some(c) if c == 128 + libc::SIGXCPU => {
            format!("exited without answering: it used up its CPU time limit (code {c})")
        }
        #[cfg(unix)]
        Some(c) if c == 128 + libc::SIGKILL => {
            format!(
                "exited without answering: it was killed, usually by the CPU time limit (code {c})"
            )
        }
        Some(c) => format!("exited without answering, with code {c}"),
        None => "exited without answering".into(),
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        self.stdin = None;
        self.guard.kill(&mut self.child);
        let _ = self.child.wait();
    }
}

/// The standard host: fixtures, then built-ins, then an optional process.
#[derive(Default)]
pub struct Registry {
    pub fixtures: BTreeMap<String, Vec<Fixture>>,
    pub use_builtins: bool,
    pub process: Option<Process>,
}

impl Registry {
    pub fn new() -> Registry {
        Registry {
            use_builtins: true,
            ..Registry::default()
        }
    }

    /// Load `fixtures.yaml` next to a project, if there is one.
    pub fn with_project_fixtures(
        mut self,
        dir: &Path,
        hosts: &BTreeMap<String, HostFn>,
    ) -> Result<Registry, String> {
        let f = if dir.is_dir() {
            dir.join("fixtures.yaml")
        } else {
            dir.with_file_name("fixtures.yaml")
        };
        if f.exists() {
            let src = std::fs::read_to_string(&f).map_err(|e| format!("{}: {e}", f.display()))?;
            self.fixtures = load_fixtures(&src, hosts)?;
        }
        Ok(self)
    }

    /// Is there any implementation for `name`, short of asking the process?
    pub fn has_local(&self, name: &str) -> bool {
        self.fixtures.contains_key(name)
            || (self.use_builtins && BUILTINS.iter().any(|(n, _)| *n == name))
    }
}

impl Host for Registry {
    fn call(&mut self, decl: &HostFn, args: &BTreeMap<String, Value>) -> Result<Reply, HostError> {
        if let Some(recs) = self.fixtures.get(&decl.name) {
            if let Some(r) = recs.iter().find(|r| &r.args == args) {
                return Ok(Reply {
                    out: r.out.clone(),
                    usd: r.usd,
                });
            }
        }
        if self.use_builtins {
            if let Some((_, f)) = BUILTINS.iter().find(|(n, _)| *n == decl.name) {
                return f(args)
                    .map(|out| Reply { out, usd: None })
                    .map_err(HostError::Failed);
            }
        }
        if let Some(p) = &mut self.process {
            return p.call(decl, args);
        }
        Err(HostError::Missing)
    }
}

/// A Graft value as JSON.
pub fn to_json(v: &Value) -> serde_json::Value {
    match v {
        Value::Null => serde_json::Value::Null,
        Value::Str(s) => serde_json::Value::String(s.clone()),
        Value::Int(i) => serde_json::Value::from(*i),
        Value::Float(f) => serde_json::Number::from_f64(*f)
            .map(serde_json::Value::Number)
            .unwrap_or(serde_json::Value::Null),
        Value::Bool(b) => serde_json::Value::Bool(*b),
        Value::List(l) => serde_json::Value::Array(l.iter().map(to_json).collect()),
        Value::Map(m) => {
            serde_json::Value::Object(m.iter().map(|(k, v)| (k.clone(), to_json(v))).collect())
        }
    }
}

/// JSON as a Graft value. Integers that fit in an i64 stay integers.
pub fn from_json(v: &serde_json::Value) -> Result<Value, String> {
    Ok(match v {
        serde_json::Value::Null => Value::Null,
        serde_json::Value::Bool(b) => Value::Bool(*b),
        serde_json::Value::Number(n) => match n.as_i64() {
            Some(i) => Value::Int(i),
            None => Value::Float(n.as_f64().ok_or("number out of range")?),
        },
        serde_json::Value::String(s) => Value::Str(s.clone()),
        serde_json::Value::Array(a) => {
            Value::List(a.iter().map(from_json).collect::<Result<_, _>>()?)
        }
        serde_json::Value::Object(o) => Value::Map(
            o.iter()
                .map(|(k, v)| Ok((k.clone(), from_json(v)?)))
                .collect::<Result<_, String>>()?,
        ),
    })
}

fn effects_json(e: &Effects) -> serde_json::Value {
    serde_json::json!({
        "clock": e.clock,
        "llm": e.llm.is_some(),
        "money": e.money,
        "net": e.net,
        "random": e.random,
        "read": e.read,
        "write": e.write,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(pairs: &[(&str, Value)]) -> BTreeMap<String, Value> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect()
    }

    #[test]
    fn datetime() {
        let s = |t: &str| {
            datetime_parse(&m(&[
                ("text", Value::Str(t.into())),
                ("zone", Value::Str("UTC".into())),
            ]))
        };
        assert_eq!(
            s("2026-12-13T05:47:30.25+05:30"),
            Ok(Value::Str("2026-12-13T00:17:30Z".into()))
        );
        assert_eq!(
            s("2026-12-13T00:47:00"),
            Ok(Value::Str("2026-12-13T00:47:00Z".into()))
        );
        assert!(s("yesterday").is_err());
        assert!(s("9999-12-31T23:00:00-05:00").is_err());
    }

    #[test]
    fn at_least() {
        let mut u = BTreeMap::new();
        u.insert("confidence".to_string(), Value::Float(0.6));
        u.insert("value".to_string(), Value::Str("refund".into()));
        let call = |min: f64| {
            uncertain_at_least(&m(&[
                ("value", Value::Map(u.clone())),
                ("min_confidence", Value::Float(min)),
                ("fallback", Value::Str("other".into())),
            ]))
            .unwrap()
        };
        assert_eq!(call(0.5), Value::Str("refund".into()));
        assert_eq!(call(0.7), Value::Str("other".into()));
    }

    #[test]
    fn json_round_trip() {
        let v = Value::Map(m(&[
            (
                "a",
                Value::List(vec![Value::Int(1), Value::Float(0.5), Value::Null]),
            ),
            ("b", Value::Bool(true)),
        ]));
        assert_eq!(from_json(&to_json(&v)).unwrap(), v);
    }
}
