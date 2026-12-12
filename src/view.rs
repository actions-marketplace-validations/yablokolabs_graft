//! The human view: a rendering, never the source.
//!
//! The view shows everything except `meta` and `iface` (the emitter
//! recomputes `iface`). It can be parsed back into a unit, so the round
//! trip view -> canonical -> view gives identical bytes.

use std::collections::BTreeMap;

use crate::emit::float_repr;
use crate::model::{Check, Effects, Expr, Hole, Llm, Step, Unit};
use crate::types::{Ty, Value};

const LABEL_W: usize = 10;

fn quote(s: &str) -> String {
    let mut q = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => q.push_str("\\\""),
            '\\' => q.push_str("\\\\"),
            '\n' => q.push_str("\\n"),
            c => q.push(c),
        }
    }
    q.push('"');
    q
}

fn value(v: &Value) -> String {
    match v {
        Value::Null => "null".into(),
        Value::Str(s) => quote(s),
        Value::Int(i) => i.to_string(),
        Value::Float(x) => float_repr(*x),
        Value::Bool(b) => b.to_string(),
        Value::List(l) => format!("[{}]", l.iter().map(value).collect::<Vec<_>>().join(", ")),
        Value::Map(m) => format!(
            "{{{}}}",
            m.iter()
                .map(|(k, v)| format!("{k} = {}", value(v)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

fn expr(e: &Expr) -> String {
    match e {
        Expr::Input(f) => f.clone(),
        Expr::Step(n) => n.clone(),
        Expr::Hole(h) => format!("HOLE {h}"),
        Expr::Lit(v) => value(v),
    }
}

fn fields(f: &BTreeMap<String, Ty>) -> String {
    if f.is_empty() {
        "()".into()
    } else {
        f.iter()
            .map(|(k, t)| format!("{k}: {t}"))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

fn assigns(m: &BTreeMap<String, Value>) -> String {
    if m.is_empty() {
        "()".into()
    } else {
        m.iter()
            .map(|(k, v)| format!("{k} = {}", value(v)))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

pub fn effects_line(e: &Effects) -> String {
    let mut items = Vec::new();
    if let Some(l) = &e.llm {
        items.push(format!("llm {} -> {}", l.model, l.yields));
    }
    for (name, on) in [
        ("clock", e.clock),
        ("money", e.money),
        ("net", e.net),
        ("random", e.random),
    ] {
        if on {
            items.push(name.to_string());
        }
    }
    if !e.read.is_empty() {
        items.push(format!("read [{}]", e.read.join(", ")));
    }
    if !e.write.is_empty() {
        items.push(format!("write [{}]", e.write.join(", ")));
    }
    if items.is_empty() {
        items.push("none".into());
    }
    if let Some(t) = &e.cost.time {
        items.push(format!("~{t}"));
    }
    if let Some(u) = e.cost.usd {
        items.push(format!("~${}", float_repr(u)));
    }
    items.join(", ")
}

fn section(out: &mut String, label: &str, lines: &[String]) {
    for (i, l) in lines.iter().enumerate() {
        let lab = if i == 0 { label } else { "" };
        out.push_str(&format!("  {lab:<LABEL_W$}{l}\n"));
    }
}

/// Render a unit as its human view.
pub fn render(u: &Unit) -> String {
    let mut s = format!(
        "{}  {} -> {}{}\n",
        u.id,
        fields(&u.inputs),
        fields(&u.outputs),
        if u.unwraps { "  [unwraps]" } else { "" }
    );
    section(&mut s, "promises", &u.contract);
    section(&mut s, "effects", &[effects_line(&u.effects)]);
    let body: Vec<String> = u
        .body
        .iter()
        .map(|st| {
            let args = st
                .args
                .iter()
                .map(|(k, e)| format!("{k} = {}", expr(e)))
                .collect::<Vec<_>>()
                .join(", ");
            match &st.bind {
                Some(b) => format!("{b} = {}({args})", st.call),
                None => format!("{}({args})", st.call),
            }
        })
        .collect();
    section(&mut s, "body", &body);
    let holes: Vec<String> = u
        .holes
        .iter()
        .map(|h| {
            let opts = if h.options.is_empty() {
                String::new()
            } else {
                format!(
                    " = {}",
                    h.options.iter().map(value).collect::<Vec<_>>().join(" | ")
                )
            };
            format!("{}: {}{opts}  ({})", h.id, h.ty, h.reason)
        })
        .collect();
    section(&mut s, "HOLE", &holes);
    let checks: Vec<String> = u
        .checks
        .iter()
        .map(|c| match c {
            Check::Example { input, output } => {
                format!("{} -> {}", assigns(input), assigns(output))
            }
            Check::Property { expect, for_all } => {
                format!("for {} expect {expect}", fields(for_all))
            }
        })
        .collect();
    section(&mut s, "checks", &checks);
    s
}

// ---------------- parsing the view back ----------------

struct Cur {
    c: Vec<char>,
    i: usize,
}

enum Item {
    Val(Value),
    Name(String),
    Hole(String),
}

impl Cur {
    fn new(s: &str) -> Cur {
        Cur {
            c: s.chars().collect(),
            i: 0,
        }
    }
    fn ws(&mut self) {
        while self.i < self.c.len() && self.c[self.i] == ' ' {
            self.i += 1;
        }
    }
    fn eat(&mut self, s: &str) -> bool {
        self.ws();
        let t: Vec<char> = s.chars().collect();
        if self.c[self.i..].starts_with(&t) {
            self.i += t.len();
            true
        } else {
            false
        }
    }
    fn expect(&mut self, s: &str) -> Result<(), String> {
        if self.eat(s) {
            Ok(())
        } else {
            Err(format!("expected `{s}` at `{}`", self.rest()))
        }
    }
    fn rest(&self) -> String {
        self.c[self.i..].iter().collect()
    }
    fn done(&mut self) -> bool {
        self.ws();
        self.i >= self.c.len()
    }
    fn ident(&mut self) -> String {
        self.ws();
        let st = self.i;
        while self.i < self.c.len() && (self.c[self.i].is_alphanumeric() || self.c[self.i] == '_') {
            self.i += 1;
        }
        self.c[st..self.i].iter().collect()
    }
    fn item(&mut self) -> Result<Item, String> {
        self.ws();
        let Some(&ch) = self.c.get(self.i) else {
            return Err("unexpected end".into());
        };
        if ch == '"' {
            self.i += 1;
            let mut s = String::new();
            while let Some(&d) = self.c.get(self.i) {
                self.i += 1;
                match d {
                    '"' => return Ok(Item::Val(Value::Str(s))),
                    '\\' => {
                        let e = *self.c.get(self.i).ok_or("bad escape")?;
                        self.i += 1;
                        s.push(match e {
                            'n' => '\n',
                            other => other,
                        });
                    }
                    d => s.push(d),
                }
            }
            return Err("unclosed string".into());
        }
        if ch == '[' {
            self.i += 1;
            let mut items = Vec::new();
            if !self.eat("]") {
                loop {
                    match self.item()? {
                        Item::Val(v) => items.push(v),
                        _ => return Err("lists hold values only".into()),
                    }
                    if self.eat("]") {
                        break;
                    }
                    self.expect(",")?;
                }
            }
            return Ok(Item::Val(Value::List(items)));
        }
        if ch == '{' {
            self.i += 1;
            let mut m = BTreeMap::new();
            if !self.eat("}") {
                loop {
                    let k = self.ident();
                    self.expect("=")?;
                    match self.item()? {
                        Item::Val(v) => m.insert(k, v),
                        _ => return Err("maps hold values only".into()),
                    };
                    if self.eat("}") {
                        break;
                    }
                    self.expect(",")?;
                }
            }
            return Ok(Item::Val(Value::Map(m)));
        }
        if ch.is_ascii_digit() || ch == '-' {
            let st = self.i;
            self.i += 1;
            while self.i < self.c.len()
                && (self.c[self.i].is_ascii_digit() || ".eE+-".contains(self.c[self.i]))
            {
                self.i += 1;
            }
            let t: String = self.c[st..self.i].iter().collect();
            return if t.contains(['.', 'e', 'E']) {
                t.parse()
                    .map(|f| Item::Val(Value::Float(f)))
                    .map_err(|_| format!("bad number `{t}`"))
            } else {
                t.parse()
                    .map(|n| Item::Val(Value::Int(n)))
                    .map_err(|_| format!("bad number `{t}`"))
            };
        }
        let w = self.ident();
        match w.as_str() {
            "" => Err(format!("unexpected `{}`", self.rest())),
            "true" => Ok(Item::Val(Value::Bool(true))),
            "false" => Ok(Item::Val(Value::Bool(false))),
            "null" => Ok(Item::Val(Value::Null)),
            "HOLE" => Ok(Item::Hole(self.ident())),
            _ => {
                let mut w = w;
                if self.c.get(self.i) == Some(&'.') {
                    self.i += 1;
                    let f = self.ident();
                    if f.is_empty() {
                        return Err(format!("expected a field name after `{w}.`"));
                    }
                    w = format!("{w}.{f}");
                }
                Ok(Item::Name(w))
            }
        }
    }
    fn val(&mut self) -> Result<Value, String> {
        match self.item()? {
            Item::Val(v) => Ok(v),
            _ => Err("expected a value".into()),
        }
    }
    /// `k = v, k = v` up to `stop` (or end). `()` means empty.
    fn assigns(&mut self, stop: Option<&str>) -> Result<BTreeMap<String, Value>, String> {
        let mut m = BTreeMap::new();
        if self.eat("()") {
            return Ok(m);
        }
        loop {
            let k = self.ident();
            self.expect("=")?;
            m.insert(k, self.val()?);
            if let Some(s) = stop {
                let save = self.i;
                if self.eat(s) {
                    self.i = save;
                    return Ok(m);
                }
            }
            if self.done() {
                return Ok(m);
            }
            self.expect(",")?;
        }
    }
}

fn parse_fields(s: &str) -> Result<BTreeMap<String, Ty>, String> {
    let s = s.trim();
    let mut m = BTreeMap::new();
    if s == "()" {
        return Ok(m);
    }
    for part in s.split(", ") {
        let (k, t) = part
            .split_once(": ")
            .ok_or_else(|| format!("expected `name: Type`, found `{part}`"))?;
        m.insert(k.trim().to_string(), Ty::parse(t)?);
    }
    Ok(m)
}

fn split_top(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut cur = String::new();
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '[' {
            depth += 1;
        }
        if c == ']' {
            depth -= 1;
        }
        if depth == 0 && c == ',' && chars.get(i + 1) == Some(&' ') {
            out.push(std::mem::take(&mut cur));
            i += 2;
            continue;
        }
        cur.push(c);
        i += 1;
    }
    out.push(cur);
    out
}

fn parse_effects(s: &str) -> Result<Effects, String> {
    let mut e = Effects::default();
    for item in split_top(s) {
        let item = item.trim();
        if item == "none" {
            continue;
        }
        if let Some(u) = item.strip_prefix("~$") {
            e.cost.usd = Some(u.parse().map_err(|_| format!("bad cost `{item}`"))?);
        } else if let Some(t) = item.strip_prefix('~') {
            e.cost.time = Some(t.to_string());
        } else if let Some(rest) = item.strip_prefix("llm ") {
            let (model, yields) = rest
                .split_once(" -> ")
                .ok_or("llm effect is `llm <model> -> <type>`")?;
            e.llm = Some(Llm {
                model: model.to_string(),
                yields: Ty::parse(yields)?,
            });
        } else if let Some(r) = item
            .strip_prefix("read [")
            .and_then(|r| r.strip_suffix(']'))
        {
            e.read = r.split(", ").map(str::to_string).collect();
        } else if let Some(w) = item
            .strip_prefix("write [")
            .and_then(|r| r.strip_suffix(']'))
        {
            e.write = w.split(", ").map(str::to_string).collect();
        } else {
            match item {
                "clock" => e.clock = true,
                "money" => e.money = true,
                "net" => e.net = true,
                "random" => e.random = true,
                other => return Err(format!("unknown effect `{other}`")),
            }
        }
    }
    Ok(e)
}

/// Parse a human view back into a unit (without `meta`).
pub fn parse(src: &str) -> Result<Unit, String> {
    let mut lines = src.lines();
    let header = lines.next().ok_or("empty view")?;
    let (header, unwraps) = match header.strip_suffix("  [unwraps]") {
        Some(h) => (h, true),
        None => (header, false),
    };
    let (id, sig) = header
        .split_once("  ")
        .ok_or("header is `<id>  <in> -> <out>`")?;
    let (ins, outs) = sig.split_once(" -> ").ok_or("header needs `->`")?;
    let inputs = parse_fields(ins)?;
    let outputs = parse_fields(outs)?;

    let mut sections: Vec<(String, Vec<String>)> = Vec::new();
    for line in lines {
        let pad = 2 + LABEL_W;
        if line.len() < pad || !line.starts_with("  ") {
            return Err(format!("bad view line `{line}`"));
        }
        let label = line[2..pad].trim().to_string();
        let content = line[pad..].to_string();
        if label.is_empty() {
            sections
                .last_mut()
                .ok_or("continuation line before any label")?
                .1
                .push(content);
        } else {
            sections.push((label, vec![content]));
        }
    }
    let get = |l: &str| {
        sections
            .iter()
            .find(|(k, _)| k == l)
            .map(|(_, v)| v.clone())
            .unwrap_or_default()
    };

    let contract = get("promises");
    let effects = parse_effects(get("effects").first().map(String::as_str).unwrap_or("none"))?;

    let mut holes = Vec::new();
    for h in get("HOLE") {
        let (pre, reason) = h
            .split_once("  (")
            .ok_or("a hole line ends with `  (<reason>)`")?;
        let reason = reason
            .strip_suffix(')')
            .ok_or("a hole reason ends with `)`")?
            .to_string();
        let (id, rest) = pre.split_once(": ").ok_or("a hole is `<id>: <Type>`")?;
        let (ty_s, opts) = match rest.split_once(" = ") {
            Some((t, o)) => (t, Some(o)),
            None => (rest, None),
        };
        let ty = Ty::parse(ty_s)?;
        let mut options = Vec::new();
        if let Some(o) = opts {
            let mut c = Cur::new(o);
            loop {
                options.push(c.val()?.conform(&ty)?);
                if c.done() {
                    break;
                }
                c.expect("|")?;
            }
        }
        holes.push(Hole {
            id: id.to_string(),
            options,
            reason,
            ty,
        });
    }

    let mut body = Vec::new();
    let mut bound: Vec<String> = Vec::new();
    for line in get("body") {
        let (bind, call_part) = match line.split_once(" = ") {
            Some((b, rest)) if !b.contains('(') => (Some(b.to_string()), rest.to_string()),
            _ => (None, line.clone()),
        };
        let open = call_part.find('(').ok_or("a body step is `name(args)`")?;
        let call = call_part[..open].to_string();
        let inner = call_part[open + 1..]
            .strip_suffix(')')
            .ok_or("a body step ends with `)`")?;
        let mut c = Cur::new(inner);
        let mut args = BTreeMap::new();
        if !c.done() {
            loop {
                let k = c.ident();
                c.expect("=")?;
                let e = match c.item()? {
                    Item::Val(v) => Expr::Lit(v),
                    Item::Hole(h) => Expr::Hole(h),
                    Item::Name(n) if bound.iter().any(|b| *b == crate::model::step_base(&n)) => {
                        Expr::Step(n)
                    }
                    Item::Name(n) if n.contains('.') => {
                        return Err(format!("`{n}`: only step results can be projected"))
                    }
                    Item::Name(n) => Expr::Input(n),
                };
                args.insert(k, e);
                if c.done() {
                    break;
                }
                c.expect(",")?;
            }
        }
        if let Some(b) = &bind {
            bound.push(b.clone());
        }
        body.push(Step { args, bind, call });
    }

    let mut checks = Vec::new();
    for line in get("checks") {
        if let Some(rest) = line.strip_prefix("for ") {
            let (f, expect) = rest
                .split_once(" expect ")
                .ok_or("a property is `for <fields> expect <expr>`")?;
            checks.push(Check::Property {
                expect: expect.to_string(),
                for_all: parse_fields(f)?,
            });
        } else {
            let mut c = Cur::new(&line);
            let input = c.assigns(Some("->"))?;
            c.expect("->")?;
            let output = c.assigns(None)?;
            let conform =
                |m: BTreeMap<String, Value>, schema: &BTreeMap<String, Ty>| -> Result<_, String> {
                    m.into_iter()
                        .map(|(k, v)| {
                            let t = schema
                                .get(&k)
                                .ok_or_else(|| format!("unknown field `{k}` in a check"))?;
                            Ok((k, v.conform(t)?))
                        })
                        .collect::<Result<BTreeMap<_, _>, String>>()
                };
            checks.push(Check::Example {
                input: conform(input, &inputs)?,
                output: conform(output, &outputs)?,
            });
        }
    }

    Ok(Unit {
        id: id.to_string(),
        iface: None,
        inputs,
        outputs,
        contract,
        effects,
        body,
        holes,
        checks,
        meta: None,
        unwraps,
    })
}
