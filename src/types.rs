//! Types and typed values.

use std::collections::BTreeMap;
use std::fmt;

#[derive(Debug, Clone, PartialEq)]
pub enum Ty {
    /// `String` or `String<fmt>`; the only checked format is `iso8601`
    Str(Option<String>),
    /// `Time<zone>`, written as an RFC 3339 string
    Time(String),
    Int,
    Float,
    Bool,
    /// a float in 0..=1
    Confidence,
    List(Box<Ty>),
    Uncertain(Box<Ty>),
    /// any other name, such as `Label`; string-valued
    Named(String),
}

impl Ty {
    pub fn parse(s: &str) -> Result<Ty, String> {
        let s = s.trim();
        let (name, arg) = match s.find('<') {
            Some(i) => {
                if !s.ends_with('>') {
                    return Err(format!("bad type `{s}`"));
                }
                (&s[..i], Some(&s[i + 1..s.len() - 1]))
            }
            None => (s, None),
        };
        if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Err(format!("bad type `{s}`"));
        }
        if !name.starts_with(|c: char| c.is_ascii_uppercase()) {
            return Err(format!("type `{s}` must start with a capital letter"));
        }
        Ok(match (name, arg) {
            ("String", None) => Ty::Str(None),
            ("String", Some(f)) => Ty::Str(Some(f.to_string())),
            ("Time", Some(z)) => Ty::Time(z.to_string()),
            ("Int", None) => Ty::Int,
            ("Float", None) => Ty::Float,
            ("Bool", None) => Ty::Bool,
            ("Confidence", None) => Ty::Confidence,
            ("List", Some(t)) => Ty::List(Box::new(Ty::parse(t)?)),
            ("Uncertain", Some(t)) => Ty::Uncertain(Box::new(Ty::parse(t)?)),
            ("Time" | "List" | "Uncertain", None) => {
                return Err(format!("type `{name}` needs a parameter, like {name}<...>"))
            }
            (n, None) => Ty::Named(n.to_string()),
            (n, Some(_)) => return Err(format!("type `{n}` takes no parameter")),
        })
    }

    pub fn is_uncertain(&self) -> bool {
        matches!(self, Ty::Uncertain(_))
    }

    pub fn contains_uncertain(&self) -> bool {
        match self {
            Ty::Uncertain(_) => true,
            Ty::List(t) => t.contains_uncertain(),
            _ => false,
        }
    }

    /// Can a reference of type `self` be passed where `dst` is expected?
    pub fn assignable_to(&self, dst: &Ty) -> bool {
        match (self, dst) {
            (a, b) if a == b => true,
            (Ty::Str(Some(_)), Ty::Str(None)) => true,
            (Ty::Int, Ty::Float) => true,
            (Ty::List(a), Ty::List(b)) => a.assignable_to(b),
            (Ty::Uncertain(a), Ty::Uncertain(b)) => a.assignable_to(b),
            _ => false,
        }
    }

    fn string_like(&self) -> bool {
        matches!(self, Ty::Str(_) | Ty::Named(_) | Ty::Time(_))
    }
}

impl fmt::Display for Ty {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Ty::Str(None) => write!(f, "String"),
            Ty::Str(Some(x)) => write!(f, "String<{x}>"),
            Ty::Time(z) => write!(f, "Time<{z}>"),
            Ty::Int => write!(f, "Int"),
            Ty::Float => write!(f, "Float"),
            Ty::Bool => write!(f, "Bool"),
            Ty::Confidence => write!(f, "Confidence"),
            Ty::List(t) => write!(f, "List<{t}>"),
            Ty::Uncertain(t) => write!(f, "Uncertain<{t}>"),
            Ty::Named(n) => write!(f, "{n}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Str(String),
    Int(i64),
    Float(f64),
    Bool(bool),
    List(Vec<Value>),
    Map(BTreeMap<String, Value>),
}

impl Value {
    pub fn describe(&self) -> &'static str {
        match self {
            Value::Str(_) => "a string",
            Value::Int(_) => "an integer",
            Value::Float(_) => "a number",
            Value::Bool(_) => "a boolean",
            Value::List(_) => "a list",
            Value::Map(_) => "a map",
        }
    }

    /// Check a value against a type. On success returns the value in its
    /// canonical shape (for example an integer widened to a float).
    pub fn conform(&self, ty: &Ty) -> Result<Value, String> {
        let wrong = || format!("expected {ty}, found {}", self.describe());
        match (ty, self) {
            (Ty::Str(Some(fmt)), Value::Str(s)) if fmt == "iso8601" => parse_time(s)
                .map(|_| self.clone())
                .ok_or_else(|| format!("`{s}` is not an ISO 8601 time")),
            (Ty::Time(_), Value::Str(s)) => parse_time(s)
                .map(|_| self.clone())
                .ok_or_else(|| format!("`{s}` is not an RFC 3339 time like 2026-12-13T00:47:00Z")),
            (t, Value::Str(_)) if t.string_like() => Ok(self.clone()),
            (Ty::Int, Value::Int(_)) => Ok(self.clone()),
            (Ty::Float, Value::Int(i)) => Ok(Value::Float(*i as f64)),
            (Ty::Float, Value::Float(_)) => Ok(self.clone()),
            (Ty::Confidence, Value::Int(_) | Value::Float(_)) => {
                let x = match self {
                    Value::Int(i) => *i as f64,
                    Value::Float(x) => *x,
                    _ => unreachable!(),
                };
                if (0.0..=1.0).contains(&x) {
                    Ok(Value::Float(x))
                } else {
                    Err(format!("confidence {x} is outside 0..1"))
                }
            }
            (Ty::Bool, Value::Bool(_)) => Ok(self.clone()),
            (Ty::List(t), Value::List(items)) => Ok(Value::List(
                items
                    .iter()
                    .map(|v| v.conform(t))
                    .collect::<Result<_, _>>()?,
            )),
            (Ty::Uncertain(t), Value::Map(m)) => {
                let mut keys: Vec<_> = m.keys().map(String::as_str).collect();
                keys.sort();
                if keys != ["confidence", "value"] {
                    return Err(format!(
                        "an {ty} value is a map with `confidence` and `value`"
                    ));
                }
                let mut out = BTreeMap::new();
                out.insert(
                    "confidence".into(),
                    m["confidence"].conform(&Ty::Confidence)?,
                );
                out.insert("value".into(), m["value"].conform(t)?);
                Ok(Value::Map(out))
            }
            _ => Err(wrong()),
        }
    }
}

/// Minimal RFC 3339 parse: `YYYY-MM-DDTHH:MM:SS[.frac](Z|+HH:MM|-HH:MM)`.
/// Returns (year, month, day, hour, minute, second).
pub fn parse_time(s: &str) -> Option<[i64; 6]> {
    let b = s.as_bytes();
    if b.len() < 20 {
        return None;
    }
    let num = |r: std::ops::Range<usize>| -> Option<i64> {
        let part = s.get(r)?;
        if part.bytes().all(|c| c.is_ascii_digit()) {
            part.parse().ok()
        } else {
            None
        }
    };
    if b[4] != b'-'
        || b[7] != b'-'
        || (b[10] != b'T' && b[10] != b't')
        || b[13] != b':'
        || b[16] != b':'
    {
        return None;
    }
    let v = [
        num(0..4)?,
        num(5..7)?,
        num(8..10)?,
        num(11..13)?,
        num(14..16)?,
        num(17..19)?,
    ];
    let mut rest = &s[19..];
    if let Some(r) = rest.strip_prefix('.') {
        let n = r.bytes().take_while(|c| c.is_ascii_digit()).count();
        if n == 0 {
            return None;
        }
        rest = &r[n..];
    }
    let zone_ok = rest == "Z"
        || (rest.len() == 6
            && (rest.starts_with('+') || rest.starts_with('-'))
            && rest.as_bytes()[3] == b':'
            && rest[1..3].bytes().all(|c| c.is_ascii_digit())
            && rest[4..].bytes().all(|c| c.is_ascii_digit()));
    let ranges_ok =
        (1..=12).contains(&v[1]) && (1..=31).contains(&v[2]) && v[3] < 24 && v[4] < 60 && v[5] < 61;
    (zone_ok && ranges_ok).then_some(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn types_round_trip() {
        for s in [
            "String",
            "String<iso8601>",
            "Time<UTC>",
            "Uncertain<Label>",
            "List<Uncertain<Int>>",
            "Label",
        ] {
            assert_eq!(Ty::parse(s).unwrap().to_string(), s);
        }
        assert!(Ty::parse("label").is_err());
        assert!(Ty::parse("Uncertain").is_err());
    }

    #[test]
    fn uncertain_is_not_plain() {
        let u = Ty::parse("Uncertain<Label>").unwrap();
        let l = Ty::parse("Label").unwrap();
        assert!(!u.assignable_to(&l));
        assert!(!l.assignable_to(&u));
    }

    #[test]
    fn times() {
        assert!(parse_time("2026-12-13T00:47:00Z").is_some());
        assert!(parse_time("2026-12-13T00:47:00.25+05:30").is_some());
        assert!(parse_time("2026-13-13T00:47:00Z").is_none());
        assert!(parse_time("yesterday").is_none());
    }
}
