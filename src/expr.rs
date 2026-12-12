//! A small expression language for contracts and property checks.
//!
//! ```text
//! expr  := or
//! or    := and ("or" and)*
//! and   := not ("and" not)*
//! not   := "not" not | cmp
//! cmp   := atom (("==" | "!=" | "<" | "<=" | ">" | ">=") atom)?
//!        | atom "in" "(" item ("," item)* ")"
//! atom  := number | "string" | true | false | path | "(" expr ")"
//! path  := name ("." accessor)*
//! ```
//!
//! Names refer to output fields first, then input fields. Inside `in (...)`
//! a bare word is a string literal. Accessors: `year month day hour minute
//! second` on times, `length` on strings and lists, `confidence` and
//! `value` on uncertain values.

use std::collections::BTreeMap;

use crate::types::{parse_time, Value};

#[derive(Debug, Clone, PartialEq)]
pub enum E {
    Num(f64),
    Str(String),
    Bool(bool),
    Path(String, Vec<String>),
    Cmp(Box<E>, String, Box<E>),
    In(Box<E>, Vec<E>),
    And(Box<E>, Box<E>),
    Or(Box<E>, Box<E>),
    Not(Box<E>),
}

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Num(f64),
    Str(String),
    Word(String),
    Op(String),
    LParen,
    RParen,
    Comma,
    Dot,
}

fn lex(s: &str) -> Result<Vec<Tok>, String> {
    let c: Vec<char> = s.chars().collect();
    let mut i = 0;
    let mut out = Vec::new();
    while i < c.len() {
        let ch = c[i];
        if ch.is_whitespace() {
            i += 1;
        } else if ch == '(' {
            out.push(Tok::LParen);
            i += 1;
        } else if ch == ')' {
            out.push(Tok::RParen);
            i += 1;
        } else if ch == ',' {
            out.push(Tok::Comma);
            i += 1;
        } else if ch == '.' && !c.get(i + 1).is_some_and(|d| d.is_ascii_digit()) {
            out.push(Tok::Dot);
            i += 1;
        } else if ch == '"' {
            let mut j = i + 1;
            let mut buf = String::new();
            while j < c.len() && c[j] != '"' {
                if c[j] == '\\' && j + 1 < c.len() {
                    j += 1;
                }
                buf.push(c[j]);
                j += 1;
            }
            if j >= c.len() {
                return Err("unclosed string".into());
            }
            out.push(Tok::Str(buf));
            i = j + 1;
        } else if ch.is_ascii_digit()
            || (ch == '-' && c.get(i + 1).is_some_and(|d| d.is_ascii_digit()))
            || ch == '.'
        {
            let mut j = i + 1;
            while j < c.len() && (c[j].is_ascii_digit() || c[j] == '.') {
                j += 1;
            }
            let t: String = c[i..j].iter().collect();
            out.push(Tok::Num(
                t.parse().map_err(|_| format!("bad number `{t}`"))?,
            ));
            i = j;
        } else if ch.is_alphabetic() || ch == '_' {
            let mut j = i;
            while j < c.len() && (c[j].is_alphanumeric() || c[j] == '_' || c[j] == '-') {
                j += 1;
            }
            out.push(Tok::Word(c[i..j].iter().collect()));
            i = j;
        } else {
            let two: String = c[i..(i + 2).min(c.len())].iter().collect();
            if ["==", "!=", "<=", ">="].contains(&two.as_str()) {
                out.push(Tok::Op(two));
                i += 2;
            } else if ch == '<' || ch == '>' {
                out.push(Tok::Op(ch.to_string()));
                i += 1;
            } else {
                return Err(format!("unexpected `{ch}`"));
            }
        }
    }
    Ok(out)
}

struct P {
    t: Vec<Tok>,
    i: usize,
}

impl P {
    fn peek(&self) -> Option<&Tok> {
        self.t.get(self.i)
    }
    fn word(&self, w: &str) -> bool {
        matches!(self.peek(), Some(Tok::Word(x)) if x == w)
    }
    fn next(&mut self) -> Option<Tok> {
        let t = self.t.get(self.i).cloned();
        self.i += 1;
        t
    }
    fn or(&mut self) -> Result<E, String> {
        let mut l = self.and()?;
        while self.word("or") {
            self.i += 1;
            l = E::Or(Box::new(l), Box::new(self.and()?));
        }
        Ok(l)
    }
    fn and(&mut self) -> Result<E, String> {
        let mut l = self.not()?;
        while self.word("and") {
            self.i += 1;
            l = E::And(Box::new(l), Box::new(self.not()?));
        }
        Ok(l)
    }
    fn not(&mut self) -> Result<E, String> {
        if self.word("not") {
            self.i += 1;
            return Ok(E::Not(Box::new(self.not()?)));
        }
        self.cmp()
    }
    fn cmp(&mut self) -> Result<E, String> {
        let l = self.atom()?;
        if let Some(Tok::Op(op)) = self.peek().cloned() {
            self.i += 1;
            let r = self.atom()?;
            return Ok(E::Cmp(Box::new(l), op, Box::new(r)));
        }
        if self.word("in") {
            self.i += 1;
            if self.next() != Some(Tok::LParen) {
                return Err("expected `(` after `in`".into());
            }
            let mut items = Vec::new();
            loop {
                match self.next() {
                    Some(Tok::Word(w)) => items.push(E::Str(w)),
                    Some(Tok::Str(s)) => items.push(E::Str(s)),
                    Some(Tok::Num(n)) => items.push(E::Num(n)),
                    other => return Err(format!("bad item in list: {other:?}")),
                }
                match self.next() {
                    Some(Tok::Comma) => continue,
                    Some(Tok::RParen) => break,
                    _ => return Err("expected `,` or `)`".into()),
                }
            }
            return Ok(E::In(Box::new(l), items));
        }
        Ok(l)
    }
    fn atom(&mut self) -> Result<E, String> {
        match self.next() {
            Some(Tok::Num(n)) => Ok(E::Num(n)),
            Some(Tok::Str(s)) => Ok(E::Str(s)),
            Some(Tok::LParen) => {
                let e = self.or()?;
                if self.next() != Some(Tok::RParen) {
                    return Err("expected `)`".into());
                }
                Ok(e)
            }
            Some(Tok::Word(w)) if w == "true" => Ok(E::Bool(true)),
            Some(Tok::Word(w)) if w == "false" => Ok(E::Bool(false)),
            Some(Tok::Word(w)) => {
                let mut acc = Vec::new();
                while self.peek() == Some(&Tok::Dot) {
                    self.i += 1;
                    match self.next() {
                        Some(Tok::Word(a)) => acc.push(a),
                        _ => return Err("expected a name after `.`".into()),
                    }
                }
                Ok(E::Path(w, acc))
            }
            other => Err(format!("unexpected {other:?}")),
        }
    }
}

pub fn parse(s: &str) -> Result<E, String> {
    let mut p = P { t: lex(s)?, i: 0 };
    let e = p.or()?;
    if p.i != p.t.len() {
        return Err(format!("unexpected trailing input in `{s}`"));
    }
    Ok(e)
}

const ACCESSORS: &[&str] = &[
    "year",
    "month",
    "day",
    "hour",
    "minute",
    "second",
    "length",
    "confidence",
    "value",
];

/// Names a parsed expression refers to; and unknown accessors.
pub fn names(e: &E, out: &mut Vec<String>, bad: &mut Vec<String>) {
    match e {
        E::Path(n, acc) => {
            out.push(n.clone());
            for a in acc {
                if !ACCESSORS.contains(&a.as_str()) {
                    bad.push(a.clone());
                }
            }
        }
        E::Cmp(a, _, b) | E::And(a, b) | E::Or(a, b) => {
            names(a, out, bad);
            names(b, out, bad);
        }
        E::In(a, items) => {
            names(a, out, bad);
            for i in items {
                names(i, out, bad);
            }
        }
        E::Not(a) => names(a, out, bad),
        _ => {}
    }
}

#[derive(Debug, Clone, PartialEq)]
enum V {
    Num(f64),
    Str(String),
    Bool(bool),
    List(usize),
}

fn access(v: &Value, a: &str) -> Result<Value, String> {
    match (v, a) {
        (Value::Str(s), "length") => Ok(Value::Int(s.chars().count() as i64)),
        (Value::List(l), "length") => Ok(Value::Int(l.len() as i64)),
        (Value::Map(m), "confidence" | "value") => {
            m.get(a).cloned().ok_or_else(|| format!("no `{a}`"))
        }
        (Value::Str(s), _) => {
            let t = parse_time(s).ok_or_else(|| format!("`.{a}` needs a time, found `{s}`"))?;
            let idx = ["year", "month", "day", "hour", "minute", "second"]
                .iter()
                .position(|x| *x == a)
                .ok_or_else(|| format!("unknown accessor `.{a}`"))?;
            Ok(Value::Int(t[idx]))
        }
        _ => Err(format!("cannot read `.{a}` on {}", v.describe())),
    }
}

fn to_v(v: &Value) -> V {
    match v {
        Value::Str(s) => V::Str(s.clone()),
        Value::Int(i) => V::Num(*i as f64),
        Value::Float(f) => V::Num(*f),
        Value::Bool(b) => V::Bool(*b),
        Value::List(l) => V::List(l.len()),
        Value::Map(_) => V::Str("<map>".into()),
    }
}

fn ev(e: &E, scope: &BTreeMap<String, Value>) -> Result<V, String> {
    Ok(match e {
        E::Num(n) => V::Num(*n),
        E::Str(s) => V::Str(s.clone()),
        E::Bool(b) => V::Bool(*b),
        E::Path(n, acc) => {
            let mut v = scope
                .get(n)
                .cloned()
                .ok_or_else(|| format!("unknown name `{n}`"))?;
            for a in acc {
                v = access(&v, a)?;
            }
            to_v(&v)
        }
        E::Cmp(a, op, b) => {
            let (x, y) = (ev(a, scope)?, ev(b, scope)?);
            let r = match (&x, &y) {
                (V::Num(p), V::Num(q)) => match op.as_str() {
                    "==" => p == q,
                    "!=" => p != q,
                    "<" => p < q,
                    "<=" => p <= q,
                    ">" => p > q,
                    ">=" => p >= q,
                    _ => unreachable!(),
                },
                _ => match op.as_str() {
                    "==" => x == y,
                    "!=" => x != y,
                    _ => return Err(format!("`{op}` needs two numbers")),
                },
            };
            V::Bool(r)
        }
        E::In(a, items) => {
            let x = ev(a, scope)?;
            let mut hit = false;
            for i in items {
                if ev(i, scope)? == x {
                    hit = true;
                }
            }
            V::Bool(hit)
        }
        E::And(a, b) => V::Bool(truthy(ev(a, scope)?)? && truthy(ev(b, scope)?)?),
        E::Or(a, b) => V::Bool(truthy(ev(a, scope)?)? || truthy(ev(b, scope)?)?),
        E::Not(a) => V::Bool(!truthy(ev(a, scope)?)?),
    })
}

fn truthy(v: V) -> Result<bool, String> {
    match v {
        V::Bool(b) => Ok(b),
        other => Err(format!("expected a true/false result, found {other:?}")),
    }
}

/// Evaluate a parsed expression to true or false.
pub fn eval(e: &E, scope: &BTreeMap<String, Value>) -> Result<bool, String> {
    truthy(ev(e, scope)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contracts() {
        let mut s = BTreeMap::new();
        s.insert("at".to_string(), Value::Str("2026-12-13T00:47:00Z".into()));
        s.insert("label".to_string(), Value::Str("cancel".into()));
        assert!(eval(&parse("at.year >= 1970").unwrap(), &s).unwrap());
        assert!(eval(&parse("label in (cancel, other, refund)").unwrap(), &s).unwrap());
        assert!(!eval(&parse("label in (other, refund)").unwrap(), &s).unwrap());
        assert!(eval(
            &parse("not (label == \"other\") and at.month == 12").unwrap(),
            &s
        )
        .unwrap());
        assert!(eval(&parse("nope > 1").unwrap(), &s).is_err());
    }
}
