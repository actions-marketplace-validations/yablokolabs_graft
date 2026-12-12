//! The unit: typed model, strict loader, canonical form and iface hash.

use std::collections::BTreeMap;

use sha2::{Digest, Sha256};

use crate::emit::{emit, Out};
use crate::types::{Ty, Value};
use crate::yaml::{classify_plain, parse, Node, Plain, Pos};

#[derive(Debug, Clone)]
pub struct LoadError {
    pub path: String,
    pub pos: Pos,
    pub msg: String,
}

impl std::fmt::Display for LoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.path.is_empty() {
            write!(f, "{}: {}", self.pos, self.msg)
        } else {
            write!(f, "{}: `{}`: {}", self.pos, self.path, self.msg)
        }
    }
}

type R<T> = Result<T, LoadError>;

fn err<T>(path: &str, pos: Pos, msg: impl Into<String>) -> R<T> {
    Err(LoadError {
        path: path.to_string(),
        pos,
        msg: msg.into(),
    })
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Cost {
    pub time: Option<String>,
    pub usd: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Llm {
    pub model: String,
    pub yields: Ty,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Effects {
    pub clock: bool,
    pub cost: Cost,
    pub llm: Option<Llm>,
    pub money: bool,
    pub net: bool,
    pub random: bool,
    pub read: Vec<String>,
    pub write: Vec<String>,
}

impl Effects {
    pub fn touches_nothing(&self) -> bool {
        !self.clock
            && self.llm.is_none()
            && !self.money
            && !self.net
            && !self.random
            && self.read.is_empty()
            && self.write.is_empty()
    }

    /// Effects in `self` that `outer` does not allow.
    pub fn excess_over(&self, outer: &Effects) -> Vec<String> {
        let mut v = Vec::new();
        for (name, inner, out) in [
            ("clock", self.clock, outer.clock),
            ("money", self.money, outer.money),
            ("net", self.net, outer.net),
            ("random", self.random, outer.random),
        ] {
            if inner && !out {
                v.push(format!("{name}: true"));
            }
        }
        if self.llm.is_some() && outer.llm.is_none() {
            v.push("llm".into());
        }
        for r in &self.read {
            if !outer.read.contains(r) {
                v.push(format!("read {r}"));
            }
        }
        for w in &self.write {
            if !outer.write.contains(w) {
                v.push(format!("write {w}"));
            }
        }
        v
    }
}

/// Write every string that starts with `$` inside a literal as `$$...`.
fn escape(v: &Value) -> Value {
    match v {
        Value::Str(s) if s.starts_with('$') => Value::Str(format!("${s}")),
        Value::List(l) => Value::List(l.iter().map(escape).collect()),
        Value::Map(m) => Value::Map(m.iter().map(|(k, v)| (k.clone(), escape(v))).collect()),
        other => other.clone(),
    }
}

/// Undo [`escape`] on the parts of a literal nested in lists and maps.
fn unescape(v: &Value) -> Value {
    match v {
        Value::Str(s) => Value::Str(
            s.strip_prefix('$')
                .filter(|r| r.starts_with('$'))
                .unwrap_or(s)
                .to_string(),
        ),
        Value::List(l) => Value::List(l.iter().map(unescape).collect()),
        Value::Map(m) => Value::Map(m.iter().map(|(k, v)| (k.clone(), unescape(v))).collect()),
        other => other.clone(),
    }
}

/// Does a raw literal hold a `$` string that is not escaped as `$$`?
fn has_bare_ref(v: &Value) -> bool {
    match v {
        Value::Str(s) => s.starts_with('$') && !s.starts_with("$$"),
        Value::List(l) => l.iter().any(has_bare_ref),
        Value::Map(m) => m.values().any(has_bare_ref),
        _ => false,
    }
}

/// `name` of a step reference `name` or `name.field`.
pub fn step_base(s: &str) -> &str {
    s.split_once('.').map_or(s, |(b, _)| b)
}

/// `field` of a step reference `name.field`, if any.
pub fn step_field(s: &str) -> Option<&str> {
    s.split_once('.').map(|(_, f)| f)
}

#[derive(Debug, Clone, PartialEq)]
pub enum Expr {
    /// `$.name`, an input field
    Input(String),
    /// `$name` or `$name.field`, the result of an earlier step (a field of
    /// it, when the step calls a unit with several outputs)
    Step(String),
    /// `$hole.name`
    Hole(String),
    Lit(Value),
}

impl Expr {
    fn from_value(v: Value) -> Expr {
        if let Value::Str(s) = &v {
            if let Some(lit) = s.strip_prefix("$$") {
                return Expr::Lit(Value::Str(format!("${lit}")));
            }
            if let Some(h) = s.strip_prefix("$hole.") {
                return Expr::Hole(h.to_string());
            }
            if let Some(i) = s.strip_prefix("$.") {
                return Expr::Input(i.to_string());
            }
            if let Some(n) = s.strip_prefix('$') {
                return Expr::Step(n.to_string());
            }
        }
        Expr::Lit(unescape(&v))
    }

    pub fn to_value(&self) -> Value {
        match self {
            Expr::Input(i) => Value::Str(format!("$.{i}")),
            Expr::Step(n) => Value::Str(format!("${n}")),
            Expr::Hole(h) => Value::Str(format!("$hole.{h}")),
            // a literal string that starts with `$` is written `$$...`
            Expr::Lit(v) => escape(v),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    pub args: BTreeMap<String, Expr>,
    pub bind: Option<String>,
    pub call: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Hole {
    pub id: String,
    pub options: Vec<Value>,
    pub reason: String,
    pub ty: Ty,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Check {
    Example {
        input: BTreeMap<String, Value>,
        output: BTreeMap<String, Value>,
    },
    Property {
        expect: String,
        for_all: BTreeMap<String, Ty>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Meta {
    pub at: String,
    pub by: String,
    pub prompt: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Unit {
    pub id: String,
    pub iface: Option<String>,
    pub inputs: BTreeMap<String, Ty>,
    pub outputs: BTreeMap<String, Ty>,
    pub contract: Vec<String>,
    pub effects: Effects,
    pub body: Vec<Step>,
    pub holes: Vec<Hole>,
    pub checks: Vec<Check>,
    pub meta: Option<Meta>,
    pub unwraps: bool,
}

// ---------- loading helpers ----------

fn join(path: &str, key: &str) -> String {
    if path.is_empty() {
        key.to_string()
    } else {
        format!("{path}.{key}")
    }
}

fn as_map<'a>(n: &'a Node, path: &str) -> R<&'a [(String, Node)]> {
    match n {
        Node::Map(m, _) => Ok(m),
        other => err(
            path,
            other.pos(),
            format!("expected a map, found {}", other.kind()),
        ),
    }
}

fn as_seq<'a>(n: &'a Node, path: &str) -> R<&'a [Node]> {
    match n {
        Node::Seq(s, _) => Ok(s),
        other => err(
            path,
            other.pos(),
            format!("expected a list, found {}", other.kind()),
        ),
    }
}

fn only_keys(m: &[(String, Node)], allowed: &[&str], path: &str, pos: Pos) -> R<()> {
    for (k, v) in m {
        if !allowed.contains(&k.as_str()) {
            let _ = pos;
            return err(
                &join(path, k),
                v.pos(),
                format!("unknown field (allowed: {})", allowed.join(", ")),
            );
        }
    }
    Ok(())
}

fn get<'a>(m: &'a [(String, Node)], key: &str) -> Option<&'a Node> {
    m.iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

fn req<'a>(m: &'a [(String, Node)], key: &str, path: &str, pos: Pos) -> R<&'a Node> {
    get(m, key).map_or_else(|| err(path, pos, format!("missing field `{key}`")), Ok)
}

/// A string field. A plain scalar that could load as another type is refused.
fn string(n: &Node, path: &str) -> R<String> {
    match n {
        Node::Scalar(s) if !s.plain => Ok(s.value.clone()),
        Node::Scalar(s) => match classify_plain(&s.value) {
            Plain::Str => Ok(s.value.clone()),
            Plain::Ambiguous(why) => err(path, s.pos, format!("`{}` is ambiguous: {why}", s.value)),
            other => err(
                path,
                s.pos,
                format!(
                    "expected a string, found `{}` ({}); quote it",
                    s.value,
                    plain_name(&other)
                ),
            ),
        },
        other => err(
            path,
            other.pos(),
            format!("expected a string, found {}", other.kind()),
        ),
    }
}

fn plain_name(p: &Plain) -> &'static str {
    match p {
        Plain::Null => "null",
        Plain::Bool(_) => "a boolean",
        Plain::Int(_) => "an integer",
        Plain::Float(_) => "a number",
        Plain::Str => "a string",
        Plain::Ambiguous(_) => "ambiguous",
    }
}

fn boolean(n: &Node, path: &str) -> R<bool> {
    match n {
        Node::Scalar(s) if s.plain => match classify_plain(&s.value) {
            Plain::Bool(b) => Ok(b),
            Plain::Ambiguous(why) => err(path, s.pos, format!("`{}` is ambiguous: {why}", s.value)),
            _ => err(
                path,
                s.pos,
                format!("expected true or false, found `{}`", s.value),
            ),
        },
        Node::Scalar(s) => err(
            path,
            s.pos,
            format!("expected true or false, found the string \"{}\"", s.value),
        ),
        other => err(
            path,
            other.pos(),
            format!("expected true or false, found {}", other.kind()),
        ),
    }
}

fn number(n: &Node, path: &str) -> R<f64> {
    match n {
        Node::Scalar(s) if s.plain => match classify_plain(&s.value) {
            Plain::Int(i) => Ok(i as f64),
            Plain::Float(f) => Ok(f),
            _ => err(
                path,
                s.pos,
                format!("expected a number, found `{}`", s.value),
            ),
        },
        other => err(path, other.pos(), "expected a plain number"),
    }
}

fn ty(n: &Node, path: &str) -> R<Ty> {
    let s = string(n, path)?;
    Ty::parse(&s).or_else(|e| err(path, n.pos(), e))
}

fn string_list(n: &Node, path: &str) -> R<Vec<String>> {
    as_seq(n, path)?
        .iter()
        .enumerate()
        .map(|(i, x)| string(x, &format!("{path}[{i}]")))
        .collect()
}

/// An untyped value: plain scalars resolve by the strict rules.
pub fn value(n: &Node, path: &str) -> R<Value> {
    match n {
        Node::Scalar(s) if !s.plain => Ok(Value::Str(s.value.clone())),
        Node::Scalar(s) => match classify_plain(&s.value) {
            Plain::Str => Ok(Value::Str(s.value.clone())),
            Plain::Int(i) => Ok(Value::Int(i)),
            Plain::Float(f) => Ok(Value::Float(f)),
            Plain::Bool(b) => Ok(Value::Bool(b)),
            Plain::Null if s.value == "null" => Ok(Value::Null),
            Plain::Null if s.value.is_empty() => err(path, s.pos, "empty value; write null"),
            Plain::Null => err(path, s.pos, format!("`{}` means null; write null", s.value)),
            Plain::Ambiguous(why) => err(path, s.pos, format!("`{}` is ambiguous: {why}", s.value)),
        },
        Node::Seq(items, _) => Ok(Value::List(
            items
                .iter()
                .enumerate()
                .map(|(i, x)| value(x, &format!("{path}[{i}]")))
                .collect::<R<_>>()?,
        )),
        Node::Map(m, _) => Ok(Value::Map(
            m.iter()
                .map(|(k, v)| Ok((k.clone(), value(v, &join(path, k))?)))
                .collect::<R<_>>()?,
        )),
    }
}

/// A value that must conform to a type. `null` is accepted only where the
/// type is `Option<T>`.
fn typed_value(n: &Node, t: &Ty, path: &str) -> R<Value> {
    match (n, t) {
        (Node::Scalar(s), Ty::Option(_)) if s.plain && classify_plain(&s.value) == Plain::Null => {
            return value(n, path)
        }
        (_, Ty::Option(inner)) => return typed_value(n, inner, path),
        (Node::Seq(items, _), Ty::List(inner)) => {
            return Ok(Value::List(
                items
                    .iter()
                    .enumerate()
                    .map(|(i, x)| typed_value(x, inner, &format!("{path}[{i}]")))
                    .collect::<R<_>>()?,
            ))
        }
        (Node::Map(m, _), Ty::Map(inner)) => {
            return Ok(Value::Map(
                m.iter()
                    .map(|(k, v)| Ok((k.clone(), typed_value(v, inner, &join(path, k))?)))
                    .collect::<R<_>>()?,
            ))
        }
        _ => {}
    }
    // A plain scalar where a string is expected must really be a string.
    if let Node::Scalar(s) = n {
        if s.plain && matches!(t, Ty::Str(_) | Ty::Named(_) | Ty::Time(_)) {
            string(n, path)?;
        }
    }
    let v = value(n, path)?;
    v.conform(t).or_else(|e| err(path, n.pos(), e))
}

fn ident(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .next()
            .is_some_and(|c| c.is_ascii_lowercase() || c == '_')
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

pub fn valid_unit_id(s: &str) -> bool {
    let Some((ns, name)) = s.split_once('/') else {
        return false;
    };
    let part = |p: &str| {
        !p.is_empty()
            && p.chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
    };
    part(ns) && part(name) && ns != "host"
}

fn fields(n: &Node, path: &str) -> R<BTreeMap<String, Ty>> {
    let mut out = BTreeMap::new();
    for (k, v) in as_map(n, path)? {
        if !ident(k) {
            return err(&join(path, k), v.pos(), "field names are lower_snake_case");
        }
        out.insert(k.clone(), ty(v, &join(path, k))?);
    }
    Ok(out)
}

pub fn load_effects(n: &Node, path: &str) -> R<Effects> {
    let m = as_map(n, path)?;
    only_keys(
        m,
        &[
            "clock", "cost", "llm", "money", "net", "random", "read", "write",
        ],
        path,
        n.pos(),
    )?;
    let flag = |k: &str| -> R<bool> { get(m, k).map_or(Ok(false), |v| boolean(v, &join(path, k))) };
    let mut e = Effects {
        clock: flag("clock")?,
        money: flag("money")?,
        net: flag("net")?,
        random: flag("random")?,
        ..Effects::default()
    };
    if let Some(c) = get(m, "cost") {
        let p = join(path, "cost");
        let cm = as_map(c, &p)?;
        only_keys(cm, &["time", "usd"], &p, c.pos())?;
        e.cost.time = get(cm, "time")
            .map(|v| string(v, &join(&p, "time")))
            .transpose()?;
        e.cost.usd = get(cm, "usd")
            .map(|v| number(v, &join(&p, "usd")))
            .transpose()?;
    }
    if let Some(l) = get(m, "llm") {
        let p = join(path, "llm");
        match l {
            Node::Scalar(_) => {
                let s = string(l, &p)?;
                if s != "none" {
                    return err(
                        &p,
                        l.pos(),
                        "llm is `none` or a map with `model` and `yields`",
                    );
                }
            }
            _ => {
                let lm = as_map(l, &p)?;
                only_keys(lm, &["model", "yields"], &p, l.pos())?;
                let model = string(req(lm, "model", &p, l.pos())?, &join(&p, "model"))?;
                let yields_node = req(lm, "yields", &p, l.pos())?;
                let yields = ty(yields_node, &join(&p, "yields"))?;
                if !yields.is_uncertain() {
                    return err(
                        &join(&p, "yields"),
                        yields_node.pos(),
                        format!("an llm effect always yields Uncertain<T>, found {yields}"),
                    );
                }
                e.llm = Some(Llm { model, yields });
            }
        }
    }
    for (k, slot) in [("read", &mut e.read), ("write", &mut e.write)] {
        if let Some(v) = get(m, k) {
            let p = join(path, k);
            let mut list = string_list(v, &p)?;
            for item in &list {
                if item.contains([' ', ',', '[', ']']) {
                    return err(
                        &p,
                        v.pos(),
                        format!("`{item}`: resource names have no spaces, commas or brackets"),
                    );
                }
            }
            list.sort();
            list.dedup();
            *slot = list;
        }
    }
    Ok(e)
}

fn load_step(n: &Node, path: &str) -> R<Step> {
    let m = as_map(n, path)?;
    only_keys(m, &["args", "as", "call"], path, n.pos())?;
    let call_node = req(m, "call", path, n.pos())?;
    let call = string(call_node, &join(path, "call"))?;
    if !(valid_unit_id(&call) || call.strip_prefix("host/").is_some_and(|h| !h.is_empty())) {
        return err(
            &join(path, "call"),
            call_node.pos(),
            format!("`{call}` is not a unit id (ns/name) or host/<fn>"),
        );
    }
    let mut args = BTreeMap::new();
    if let Some(a) = get(m, "args") {
        let p = join(path, "args");
        for (k, v) in as_map(a, &p)? {
            if !ident(k) {
                return err(&join(&p, k), v.pos(), "argument names are lower_snake_case");
            }
            let val = value(v, &join(&p, k))?;
            if matches!(val, Value::List(_) | Value::Map(_)) && has_bare_ref(&val) {
                return err(
                    &join(&p, k),
                    v.pos(),
                    "references inside lists and maps are not supported; write $$ for a literal $",
                );
            }
            let expr = Expr::from_value(val);
            let bad_ref = match &expr {
                Expr::Input(f) | Expr::Hole(f) => !ident(f),
                Expr::Step(r) => !ident(step_base(r)) || step_field(r).is_some_and(|f| !ident(f)),
                Expr::Lit(_) => false,
            };
            if bad_ref {
                return err(
                    &join(&p, k),
                    v.pos(),
                    "a reference is `$.input`, `$step`, `$step.field` or `$hole.name`",
                );
            }
            args.insert(k.clone(), expr);
        }
    }
    let bind = match get(m, "as") {
        Some(v) => {
            let s = string(v, &join(path, "as"))?;
            if !ident(&s) || s == "hole" {
                return err(
                    &join(path, "as"),
                    v.pos(),
                    "`as` names are lower_snake_case and not `hole`",
                );
            }
            Some(s)
        }
        None => None,
    };
    Ok(Step { args, bind, call })
}

impl Unit {
    #[allow(clippy::should_implement_trait)]
    pub fn from_str(src: &str) -> R<Unit> {
        let node = parse(src).map_err(|e| LoadError {
            path: String::new(),
            pos: e.pos,
            msg: e.msg,
        })?;
        Unit::from_node(&node)
    }

    pub fn from_node(n: &Node) -> R<Unit> {
        let m = as_map(n, "")?;
        only_keys(
            m,
            &[
                "body", "checks", "contract", "effects", "holes", "id", "iface", "in", "meta",
                "out", "unwraps",
            ],
            "",
            n.pos(),
        )?;
        let pos = n.pos();
        let id_node = req(m, "id", "", pos)?;
        let id = string(id_node, "id")?;
        if !valid_unit_id(&id) {
            return err(
                "id",
                id_node.pos(),
                format!("`{id}` is not a unit id like yabloko/parse-ts"),
            );
        }
        let iface = get(m, "iface").map(|v| string(v, "iface")).transpose()?;
        let inputs = get(m, "in").map_or(Ok(BTreeMap::new()), |v| fields(v, "in"))?;
        let outputs = fields(req(m, "out", "", pos)?, "out")?;
        if outputs.is_empty() {
            return err("out", pos, "a unit has at least one output");
        }
        let contract = get(m, "contract").map_or(Ok(vec![]), |v| string_list(v, "contract"))?;
        let effects =
            get(m, "effects").map_or(Ok(Effects::default()), |v| load_effects(v, "effects"))?;
        let body_node = req(m, "body", "", pos)?;
        let body = match body_node {
            Node::Seq(items, _) => items
                .iter()
                .enumerate()
                .map(|(i, s)| load_step(s, &format!("body[{i}]")))
                .collect::<R<Vec<_>>>()?,
            _ => vec![load_step(body_node, "body")?],
        };
        if body.is_empty() {
            return err("body", body_node.pos(), "a body has at least one step");
        }
        let mut holes = Vec::new();
        if let Some(h) = get(m, "holes") {
            for (i, hn) in as_seq(h, "holes")?.iter().enumerate() {
                let p = format!("holes[{i}]");
                let hm = as_map(hn, &p)?;
                only_keys(hm, &["id", "options", "reason", "type"], &p, hn.pos())?;
                let hid = string(req(hm, "id", &p, hn.pos())?, &join(&p, "id"))?;
                if !ident(&hid) {
                    return err(&join(&p, "id"), hn.pos(), "hole ids are lower_snake_case");
                }
                let t = ty(req(hm, "type", &p, hn.pos())?, &join(&p, "type"))?;
                let reason = string(req(hm, "reason", &p, hn.pos())?, &join(&p, "reason"))?;
                let options = match get(hm, "options") {
                    Some(o) => as_seq(o, &join(&p, "options"))?
                        .iter()
                        .enumerate()
                        .map(|(j, x)| typed_value(x, &t, &format!("{p}.options[{j}]")))
                        .collect::<R<Vec<_>>>()?,
                    None => vec![],
                };
                holes.push(Hole {
                    id: hid,
                    options,
                    reason,
                    ty: t,
                });
            }
        }
        let mut checks = Vec::new();
        if let Some(c) = get(m, "checks") {
            for (i, cn) in as_seq(c, "checks")?.iter().enumerate() {
                let p = format!("checks[{i}]");
                let cm = as_map(cn, &p)?;
                if get(cm, "in").is_some() || get(cm, "out").is_some() {
                    only_keys(cm, &["in", "out"], &p, cn.pos())?;
                    let mut input = BTreeMap::new();
                    let mut output = BTreeMap::new();
                    for (key, schema, dst) in
                        [("in", &inputs, &mut input), ("out", &outputs, &mut output)]
                    {
                        let kp = join(&p, key);
                        let node = req(cm, key, &p, cn.pos())?;
                        for (f, v) in as_map(node, &kp)? {
                            let Some(t) = schema.get(f) else {
                                return err(
                                    &join(&kp, f),
                                    v.pos(),
                                    format!("no `{key}` field named `{f}` on this unit"),
                                );
                            };
                            dst.insert(f.clone(), typed_value(v, t, &join(&kp, f))?);
                        }
                        for f in schema.keys() {
                            if !dst.contains_key(f) {
                                return err(
                                    &kp,
                                    node.pos(),
                                    format!("example is missing `{key}.{f}`"),
                                );
                            }
                        }
                    }
                    checks.push(Check::Example { input, output });
                } else {
                    only_keys(cm, &["expect", "for_all"], &p, cn.pos())?;
                    let expect = string(req(cm, "expect", &p, cn.pos())?, &join(&p, "expect"))?;
                    let for_all = fields(req(cm, "for_all", &p, cn.pos())?, &join(&p, "for_all"))?;
                    checks.push(Check::Property { expect, for_all });
                }
            }
        }
        let meta = match get(m, "meta") {
            Some(mn) => {
                let mm = as_map(mn, "meta")?;
                only_keys(mm, &["at", "by", "prompt"], "meta", mn.pos())?;
                Some(Meta {
                    at: string(req(mm, "at", "meta", mn.pos())?, "meta.at")?,
                    by: string(req(mm, "by", "meta", mn.pos())?, "meta.by")?,
                    prompt: string(req(mm, "prompt", "meta", mn.pos())?, "meta.prompt")?,
                })
            }
            None => None,
        };
        let unwraps = get(m, "unwraps").map_or(Ok(false), |v| boolean(v, "unwraps"))?;
        Ok(Unit {
            id,
            iface,
            inputs,
            outputs,
            contract,
            effects,
            body,
            holes,
            checks,
            meta,
            unwraps,
        })
    }

    // ---------- canonical form ----------

    fn fields_out(f: &BTreeMap<String, Ty>) -> Out {
        Out::Map(
            f.iter()
                .map(|(k, t)| (k.clone(), Out::s(t.to_string())))
                .collect(),
        )
    }

    pub fn effects_out(e: &Effects) -> Out {
        let mut m = Out::map();
        m.insert("clock".into(), Out::b(e.clock));
        let mut cost = Out::map();
        if let Some(t) = &e.cost.time {
            cost.insert("time".into(), Out::s(t));
        }
        if let Some(u) = e.cost.usd {
            cost.insert("usd".into(), Out::Raw(crate::emit::float_repr(u)));
        }
        m.insert("cost".into(), Out::Map(cost));
        m.insert(
            "llm".into(),
            match &e.llm {
                None => Out::s("none"),
                Some(l) => {
                    let mut lm = Out::map();
                    lm.insert("model".into(), Out::s(&l.model));
                    lm.insert("yields".into(), Out::s(l.yields.to_string()));
                    Out::Map(lm)
                }
            },
        );
        m.insert("money".into(), Out::b(e.money));
        m.insert("net".into(), Out::b(e.net));
        m.insert("random".into(), Out::b(e.random));
        m.insert("read".into(), Out::Seq(e.read.iter().map(Out::s).collect()));
        m.insert(
            "write".into(),
            Out::Seq(e.write.iter().map(Out::s).collect()),
        );
        Out::Map(m)
    }

    fn step_out(s: &Step) -> Out {
        let mut m = Out::map();
        m.insert(
            "args".into(),
            Out::Map(
                s.args
                    .iter()
                    .map(|(k, e)| (k.clone(), Out::from(&e.to_value())))
                    .collect(),
            ),
        );
        if let Some(b) = &s.bind {
            m.insert("as".into(), Out::s(b));
        }
        m.insert("call".into(), Out::s(&s.call));
        Out::Map(m)
    }

    fn iface_map(&self) -> std::collections::BTreeMap<String, Out> {
        let mut m = Out::map();
        m.insert(
            "contract".into(),
            Out::Seq(self.contract.iter().map(Out::s).collect()),
        );
        m.insert("effects".into(), Self::effects_out(&self.effects));
        m.insert("in".into(), Self::fields_out(&self.inputs));
        m.insert("out".into(), Self::fields_out(&self.outputs));
        m
    }

    /// sha256 over the canonical bytes of `contract`, `effects`, `in` and `out`.
    pub fn compute_iface(&self) -> String {
        let bytes = emit(&self.iface_map());
        let digest = Sha256::digest(bytes.as_bytes());
        let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        format!("sha256:{hex}")
    }

    /// The canonical bytes, with a freshly computed iface.
    pub fn canonical(&self) -> String {
        let mut m = self.iface_map();
        m.insert(
            "body".into(),
            if self.body.len() == 1 {
                Self::step_out(&self.body[0])
            } else {
                Out::Seq(self.body.iter().map(Self::step_out).collect())
            },
        );
        m.insert(
            "checks".into(),
            Out::Seq(
                self.checks
                    .iter()
                    .map(|c| {
                        let mut cm = Out::map();
                        match c {
                            Check::Example { input, output } => {
                                let vals = |x: &BTreeMap<String, Value>| {
                                    Out::Map(
                                        x.iter().map(|(k, v)| (k.clone(), Out::from(v))).collect(),
                                    )
                                };
                                cm.insert("in".into(), vals(input));
                                cm.insert("out".into(), vals(output));
                            }
                            Check::Property { expect, for_all } => {
                                cm.insert("expect".into(), Out::s(expect));
                                cm.insert("for_all".into(), Self::fields_out(for_all));
                            }
                        }
                        Out::Map(cm)
                    })
                    .collect(),
            ),
        );
        m.insert(
            "holes".into(),
            Out::Seq(
                self.holes
                    .iter()
                    .map(|h| {
                        let mut hm = Out::map();
                        hm.insert("id".into(), Out::s(&h.id));
                        hm.insert(
                            "options".into(),
                            Out::Seq(h.options.iter().map(Out::from).collect()),
                        );
                        hm.insert("reason".into(), Out::s(&h.reason));
                        hm.insert("type".into(), Out::s(h.ty.to_string()));
                        Out::Map(hm)
                    })
                    .collect(),
            ),
        );
        m.insert("id".into(), Out::s(&self.id));
        m.insert("iface".into(), Out::s(self.compute_iface()));
        if let Some(meta) = &self.meta {
            let mut mm = Out::map();
            mm.insert("at".into(), Out::s(&meta.at));
            mm.insert("by".into(), Out::s(&meta.by));
            mm.insert("prompt".into(), Out::s(&meta.prompt));
            m.insert("meta".into(), Out::Map(mm));
        }
        if self.unwraps {
            m.insert("unwraps".into(), Out::b(true));
        }
        emit(&m)
    }

    /// Every hole referenced by `$hole.x` in the body.
    pub fn hole_refs(&self) -> Vec<&str> {
        self.body
            .iter()
            .flat_map(|s| s.args.values())
            .filter_map(|e| match e {
                Expr::Hole(h) => Some(h.as_str()),
                _ => None,
            })
            .collect()
    }

    pub fn short_name(&self) -> &str {
        self.id.split_once('/').map_or(self.id.as_str(), |(_, n)| n)
    }
}
