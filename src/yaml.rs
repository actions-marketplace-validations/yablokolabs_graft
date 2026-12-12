//! Strict YAML reader.
//!
//! Builds a small tree from parser events and keeps one fact the usual
//! loaders throw away: whether a scalar was written plain or quoted.
//! That is what lets the typed loader refuse type drift such as a plain
//! `no` (false in YAML 1.1) or `2:30` (a number in YAML 1.1).

use std::fmt;
use yaml_rust2::parser::{Event, MarkedEventReceiver, Parser};
use yaml_rust2::scanner::{Marker, TScalarStyle};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Pos {
    pub line: usize,
    pub col: usize,
}

impl fmt::Display for Pos {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.line, self.col)
    }
}

#[derive(Debug, Clone)]
pub enum Node {
    Map(Vec<(String, Node)>, Pos),
    Seq(Vec<Node>, Pos),
    Scalar(Scalar),
}

#[derive(Debug, Clone)]
pub struct Scalar {
    pub value: String,
    /// true when written without quotes or block markers
    pub plain: bool,
    pub pos: Pos,
}

impl Node {
    pub fn pos(&self) -> Pos {
        match self {
            Node::Map(_, p) | Node::Seq(_, p) => *p,
            Node::Scalar(s) => s.pos,
        }
    }
    pub fn kind(&self) -> &'static str {
        match self {
            Node::Map(..) => "a map",
            Node::Seq(..) => "a list",
            Node::Scalar(_) => "a scalar",
        }
    }
}

#[derive(Debug, Clone)]
pub struct YamlError {
    pub pos: Pos,
    pub msg: String,
}

impl fmt::Display for YamlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.pos, self.msg)
    }
}

enum Frame {
    Map(Vec<(String, Node)>, Pos, Option<(String, Pos)>),
    Seq(Vec<Node>, Pos),
}

struct Builder {
    stack: Vec<Frame>,
    docs: Vec<Node>,
    err: Option<YamlError>,
}

fn pos_of(m: &Marker) -> Pos {
    Pos {
        line: m.line(),
        col: m.col() + 1,
    }
}

impl Builder {
    fn fail(&mut self, pos: Pos, msg: impl Into<String>) {
        if self.err.is_none() {
            self.err = Some(YamlError {
                pos,
                msg: msg.into(),
            });
        }
    }

    fn push_node(&mut self, node: Node) {
        let pos = node.pos();
        match self.stack.last_mut() {
            None => self.docs.push(node),
            Some(Frame::Seq(items, _)) => items.push(node),
            Some(Frame::Map(entries, _, pending)) => match pending.take() {
                None => match node {
                    Node::Scalar(s) => {
                        if entries.iter().any(|(k, _)| *k == s.value) {
                            let k = s.value.clone();
                            self.fail(s.pos, format!("duplicate key `{k}`"));
                        } else {
                            *pending = Some((s.value, s.pos));
                        }
                    }
                    other => {
                        let kind = other.kind();
                        self.fail(pos, format!("a map key must be a scalar, found {kind}"))
                    }
                },
                Some((k, _)) => entries.push((k, node)),
            },
        }
    }
}

impl MarkedEventReceiver for Builder {
    fn on_event(&mut self, ev: Event, mark: Marker) {
        if self.err.is_some() {
            return;
        }
        let pos = pos_of(&mark);
        match ev {
            Event::Alias(_) => self.fail(pos, "aliases are not allowed"),
            Event::Scalar(value, style, anchor, tag) => {
                if anchor != 0 {
                    return self.fail(pos, "anchors are not allowed");
                }
                if tag.is_some() {
                    return self.fail(pos, "tags are not allowed");
                }
                let plain = matches!(style, TScalarStyle::Plain);
                self.push_node(Node::Scalar(Scalar { value, plain, pos }));
            }
            Event::SequenceStart(anchor, tag) => {
                if anchor != 0 || tag.is_some() {
                    return self.fail(pos, "anchors and tags are not allowed");
                }
                self.stack.push(Frame::Seq(Vec::new(), pos));
            }
            Event::MappingStart(anchor, tag) => {
                if anchor != 0 || tag.is_some() {
                    return self.fail(pos, "anchors and tags are not allowed");
                }
                self.stack.push(Frame::Map(Vec::new(), pos, None));
            }
            Event::SequenceEnd => {
                if let Some(Frame::Seq(items, p)) = self.stack.pop() {
                    self.push_node(Node::Seq(items, p));
                }
            }
            Event::MappingEnd => {
                if let Some(Frame::Map(entries, p, _)) = self.stack.pop() {
                    self.push_node(Node::Map(entries, p));
                }
            }
            _ => {}
        }
    }
}

/// Parse one YAML document into a [`Node`] tree.
pub fn parse(src: &str) -> Result<Node, YamlError> {
    if let Some(i) = src.find('\t') {
        let line = src[..i].matches('\n').count() + 1;
        return Err(YamlError {
            pos: Pos { line, col: 1 },
            msg: "tabs are not allowed".into(),
        });
    }
    let mut b = Builder {
        stack: Vec::new(),
        docs: Vec::new(),
        err: None,
    };
    let mut parser = Parser::new_from_str(src);
    parser.load(&mut b, true).map_err(|e| YamlError {
        pos: pos_of(e.marker()),
        msg: e.info().to_string(),
    })?;
    if let Some(e) = b.err {
        return Err(e);
    }
    match b.docs.len() {
        0 => Err(YamlError {
            pos: Pos::default(),
            msg: "empty document".into(),
        }),
        1 => Ok(b.docs.pop().unwrap()),
        _ => Err(YamlError {
            pos: Pos::default(),
            msg: "one unit per file".into(),
        }),
    }
}

/// What a plain scalar means under the strict rules.
#[derive(Debug, Clone, PartialEq)]
pub enum Plain {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str,
    /// Some YAML loader would read this as a non-string. The reason says which.
    Ambiguous(&'static str),
}

/// Classify a plain scalar. Only canonical spellings are accepted as
/// numbers and booleans. Anything that YAML 1.1 or 1.2 could read as a
/// non-string, in any other spelling, is ambiguous and must be quoted.
pub fn classify_plain(s: &str) -> Plain {
    match s {
        "" | "~" | "null" | "Null" | "NULL" => return Plain::Null,
        "true" => return Plain::Bool(true),
        "false" => return Plain::Bool(false),
        "True" | "TRUE" | "False" | "FALSE" => {
            return Plain::Ambiguous(
                "a boolean in another spelling; write true or false, or quote it",
            )
        }
        "y" | "Y" | "yes" | "Yes" | "YES" | "n" | "N" | "no" | "No" | "NO" | "on" | "On" | "ON"
        | "off" | "Off" | "OFF" => {
            return Plain::Ambiguous("YAML 1.1 reads this as a boolean; quote it")
        }
        _ => {}
    }
    if let Some(i) = canonical_int(s) {
        return Plain::Int(i);
    }
    if let Some(f) = canonical_float(s) {
        return Plain::Float(f);
    }
    if looks_non_string(s) {
        return Plain::Ambiguous("YAML may read this as a number, date or time; quote it");
    }
    Plain::Str
}

fn canonical_int(s: &str) -> Option<i64> {
    let digits = s.strip_prefix('-').unwrap_or(s);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if digits.len() > 1 && digits.starts_with('0') {
        return None; // 0755 is octal in YAML 1.1
    }
    s.parse().ok()
}

fn canonical_float(s: &str) -> Option<f64> {
    let body = s.strip_prefix('-').unwrap_or(s);
    let (mant, exp) = match body.find(['e', 'E']) {
        Some(i) => (&body[..i], Some(&body[i + 1..])),
        None => (body, None),
    };
    let (int, frac) = mant.split_once('.')?;
    let int_ok = int == "0"
        || (!int.is_empty() && !int.starts_with('0')) && int.bytes().all(|b| b.is_ascii_digit());
    let frac_ok = !frac.is_empty() && frac.bytes().all(|b| b.is_ascii_digit());
    let exp_ok = match exp {
        None => true,
        Some(e) => {
            let e = e.strip_prefix(['+', '-']).unwrap_or(e);
            !e.is_empty() && e.bytes().all(|b| b.is_ascii_digit())
        }
    };
    if int_ok && frac_ok && exp_ok {
        s.parse().ok()
    } else {
        None
    }
}

/// Conservative: true for anything a YAML 1.1 or 1.2 loader might turn
/// into a number, a special float, a date or a time.
pub fn looks_non_string(s: &str) -> bool {
    let t = s.strip_prefix(['+', '-']).unwrap_or(s);
    let lower = t.to_ascii_lowercase();
    if lower == ".inf" || lower == ".nan" {
        return true;
    }
    if (lower.starts_with("0x") || lower.starts_with("0o") || lower.starts_with("0b"))
        && t.len() > 2
    {
        return true;
    }
    let b = t.as_bytes();
    if b.len() >= 5 && b[..4].iter().all(|c| c.is_ascii_digit()) && b[4] == b'-' {
        return true; // date or timestamp
    }
    let first_ok = b.first().is_some_and(|c| c.is_ascii_digit() || *c == b'.');
    first_ok
        && b.iter().any(|c| c.is_ascii_digit())
        && b.iter().all(|c| b"0123456789._:eE+-".contains(c))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies() {
        assert_eq!(
            classify_plain("no"),
            Plain::Ambiguous("YAML 1.1 reads this as a boolean; quote it")
        );
        assert!(matches!(classify_plain("2:30"), Plain::Ambiguous(_)));
        assert!(matches!(
            classify_plain("2026-12-13T00:47:00Z"),
            Plain::Ambiguous(_)
        ));
        assert!(matches!(classify_plain("0755"), Plain::Ambiguous(_)));
        assert!(matches!(classify_plain(".5"), Plain::Ambiguous(_)));
        assert!(matches!(classify_plain("1_000"), Plain::Ambiguous(_)));
        assert_eq!(classify_plain("12"), Plain::Int(12));
        assert_eq!(classify_plain("0.0002"), Plain::Float(0.0002));
        assert_eq!(classify_plain("cancel"), Plain::Str);
        assert_eq!(classify_plain("1us"), Plain::Str);
        assert_eq!(classify_plain("$.text"), Plain::Str);
    }

    #[test]
    fn rejects_anchors_and_dupes() {
        assert!(parse("a: &x 1\nb: *x\n").is_err());
        assert!(parse("a: 1\na: 2\n").is_err());
        assert!(parse("a:\n\tb: 1\n").is_err());
    }
}
