//! Canonical emitter.
//!
//! Block style only. Two spaces. Keys sorted at every level. No anchors,
//! aliases or comments. One final newline. A string is written plain only
//! when it has no spaces or special characters and could not load as
//! another type; otherwise it is double-quoted.

use std::collections::BTreeMap;

use crate::types::Value;
use crate::yaml::{classify_plain, Plain};

#[derive(Debug, Clone)]
pub enum Out {
    Map(BTreeMap<String, Out>),
    Seq(Vec<Out>),
    Str(String),
    /// already-rendered number or boolean
    Raw(String),
}

impl Out {
    pub fn map() -> BTreeMap<String, Out> {
        BTreeMap::new()
    }
    pub fn s(v: impl Into<String>) -> Out {
        Out::Str(v.into())
    }
    pub fn b(v: bool) -> Out {
        Out::Raw(v.to_string())
    }
}

pub fn float_repr(x: f64) -> String {
    let s = format!("{x}");
    if s.contains('.') || s.contains("inf") || s.contains("NaN") {
        s
    } else {
        format!("{s}.0")
    }
}

impl From<&Value> for Out {
    fn from(v: &Value) -> Out {
        match v {
            Value::Null => Out::Raw("null".into()),
            Value::Str(s) => Out::Str(s.clone()),
            Value::Int(i) => Out::Raw(i.to_string()),
            Value::Float(x) => Out::Raw(float_repr(*x)),
            Value::Bool(b) => Out::b(*b),
            Value::List(items) => Out::Seq(items.iter().map(Out::from).collect()),
            Value::Map(m) => Out::Map(m.iter().map(|(k, v)| (k.clone(), Out::from(v))).collect()),
        }
    }
}

fn plain_ok(s: &str) -> bool {
    let Some(first) = s.chars().next() else {
        return false;
    };
    if !(first.is_ascii_alphanumeric()
        || first == '$'
        || first == '_'
        || first == '.'
        || first == '/')
    {
        return false;
    }
    s.chars()
        .all(|c| c.is_ascii_alphanumeric() || "_$./<>+-=".contains(c))
        && classify_plain(s) == Plain::Str
}

/// Render a string scalar, quoting only when needed.
pub fn scalar(s: &str) -> String {
    if plain_ok(s) {
        return s.to_string();
    }
    let mut q = String::with_capacity(s.len() + 2);
    q.push('"');
    for c in s.chars() {
        match c {
            '"' => q.push_str("\\\""),
            '\\' => q.push_str("\\\\"),
            '\n' => q.push_str("\\n"),
            '\t' => q.push_str("\\t"),
            '\r' => q.push_str("\\r"),
            c if (c as u32) < 0x20 => q.push_str(&format!("\\x{:02x}", c as u32)),
            c => q.push(c),
        }
    }
    q.push('"');
    q
}

fn emit_map(m: &BTreeMap<String, Out>, indent: usize, s: &mut String, inline_first: bool) {
    for (i, (k, v)) in m.iter().enumerate() {
        if !(i == 0 && inline_first) {
            s.push_str(&" ".repeat(indent));
        }
        s.push_str(&scalar(k));
        s.push(':');
        emit_value(v, indent, s);
    }
}

fn emit_value(v: &Out, indent: usize, s: &mut String) {
    match v {
        Out::Str(x) => {
            s.push(' ');
            s.push_str(&scalar(x));
            s.push('\n');
        }
        Out::Raw(x) => {
            s.push(' ');
            s.push_str(x);
            s.push('\n');
        }
        Out::Map(m) if m.is_empty() => s.push_str(" {}\n"),
        Out::Seq(items) if items.is_empty() => s.push_str(" []\n"),
        Out::Map(m) => {
            s.push('\n');
            emit_map(m, indent + 2, s, false);
        }
        Out::Seq(items) => {
            s.push('\n');
            emit_seq(items, indent + 2, s, false);
        }
    }
}

fn emit_seq(items: &[Out], indent: usize, s: &mut String, inline_first: bool) {
    for (i, it) in items.iter().enumerate() {
        if !(i == 0 && inline_first) {
            s.push_str(&" ".repeat(indent));
        }
        s.push('-');
        match it {
            Out::Map(m) if !m.is_empty() => {
                s.push(' ');
                emit_map(m, indent + 2, s, true);
            }
            Out::Seq(inner) if !inner.is_empty() => {
                s.push(' ');
                emit_seq(inner, indent + 2, s, true);
            }
            other => emit_value(other, indent, s),
        }
    }
}

/// Emit a top-level map as canonical YAML.
pub fn emit(m: &BTreeMap<String, Out>) -> String {
    let mut s = String::new();
    emit_map(m, 0, &mut s, false);
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoting() {
        assert_eq!(scalar("cancel"), "cancel");
        assert_eq!(scalar("$.text"), "$.text");
        assert_eq!(scalar("host/datetime.parse"), "host/datetime.parse");
        assert_eq!(scalar("Uncertain<Label>"), "Uncertain<Label>");
        assert_eq!(scalar("no"), "\"no\"");
        assert_eq!(scalar("2:30"), "\"2:30\"");
        assert_eq!(scalar("0.7"), "\"0.7\"");
        assert_eq!(scalar("sha256:ab"), "\"sha256:ab\"");
        assert_eq!(scalar("at.year >= 1970"), "\"at.year >= 1970\"");
        assert_eq!(scalar(""), "\"\"");
        assert_eq!(scalar("say \"hi\""), "\"say \\\"hi\\\"\"");
    }

    #[test]
    fn layout() {
        let mut inner = Out::map();
        inner.insert("text".into(), Out::s("x y"));
        let mut item = Out::map();
        item.insert("out".into(), Out::Map(inner.clone()));
        item.insert("in".into(), Out::Map(inner));
        let mut top = Out::map();
        top.insert("checks".into(), Out::Seq(vec![Out::Map(item)]));
        top.insert("holes".into(), Out::Seq(vec![]));
        assert_eq!(
            emit(&top),
            "checks:\n  - in:\n      text: \"x y\"\n    out:\n      text: \"x y\"\nholes: []\n"
        );
    }
}
