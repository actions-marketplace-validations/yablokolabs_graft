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
    /// `Map<T>`: string keys, values of type T
    Map(Box<Ty>),
    /// `Option<T>`: a T or `null`
    Option(Box<Ty>),
    Uncertain(Box<Ty>),
    /// the outputs of a unit with several outputs; never written in YAML
    Record(BTreeMap<String, Ty>),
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
            ("Map", Some(t)) => Ty::Map(Box::new(Ty::parse(t)?)),
            ("Option", Some(t)) => Ty::Option(Box::new(Ty::parse(t)?)),
            ("Time" | "List" | "Uncertain" | "Map" | "Option", None) => {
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
            Ty::List(t) | Ty::Map(t) | Ty::Option(t) => t.contains_uncertain(),
            Ty::Record(f) => f.values().any(Ty::contains_uncertain),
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
            (Ty::Map(a), Ty::Map(b)) => a.assignable_to(b),
            (Ty::Option(a), Ty::Option(b)) => a.assignable_to(b),
            (a, Ty::Option(b)) => a.assignable_to(b),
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
            Ty::Map(t) => write!(f, "Map<{t}>"),
            Ty::Option(t) => write!(f, "Option<{t}>"),
            Ty::Uncertain(t) => write!(f, "Uncertain<{t}>"),
            Ty::Record(m) => write!(
                f,
                "({})",
                m.iter()
                    .map(|(k, t)| format!("{k}: {t}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Ty::Named(n) => write!(f, "{n}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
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
            Value::Null => "null",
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
            (Ty::Option(_), Value::Null) => Ok(Value::Null),
            (Ty::Option(t), v) => v.conform(t),
            (Ty::Map(t), Value::Map(m)) => Ok(Value::Map(
                m.iter()
                    .map(|(k, v)| {
                        Ok((
                            k.clone(),
                            v.conform(t).map_err(|e| format!("key `{k}`: {e}"))?,
                        ))
                    })
                    .collect::<Result<_, String>>()?,
            )),
            (Ty::Record(fields), Value::Map(m)) => {
                for k in m.keys() {
                    if !fields.contains_key(k) {
                        return Err(format!("unexpected field `{k}`"));
                    }
                }
                let mut out = BTreeMap::new();
                for (k, t) in fields {
                    let v = m.get(k).ok_or_else(|| format!("missing field `{k}`"))?;
                    out.insert(
                        k.clone(),
                        v.conform(t).map_err(|e| format!("field `{k}`: {e}"))?,
                    );
                }
                Ok(Value::Map(out))
            }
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
    let ranges_ok = (1..=12).contains(&v[1])
        && v[2] >= 1
        && v[2] <= days_in_month(v[0], v[1])
        && v[3] < 24
        && v[4] < 60
        && v[5] < 61;
    (zone_ok && ranges_ok).then_some(v)
}

/// Days in a month of the proleptic Gregorian calendar.
pub fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        4 | 6 | 9 | 11 => 30,
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        _ => 31,
    }
}

/// Days since 1970-01-01 for a civil date (Howard Hinnant's algorithm).
pub fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// The civil date for a count of days since 1970-01-01.
pub fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Seconds since the Unix epoch for an RFC 3339 time, honouring its offset.
/// Fractions of a second are dropped.
pub fn time_to_unix(s: &str) -> Option<i64> {
    let t = parse_time(s)?;
    let offset = match &s[s.len() - 1..] {
        "Z" | "z" => 0,
        _ => {
            let z = &s[s.len() - 6..];
            let sign = if z.starts_with('-') { -1 } else { 1 };
            let h: i64 = z[1..3].parse().ok()?;
            let m: i64 = z[4..6].parse().ok()?;
            sign * (h * 3600 + m * 60)
        }
    };
    let days = days_from_civil(t[0], t[1], t[2]);
    Some(days * 86400 + t[3] * 3600 + t[4] * 60 + t[5].min(59) - offset)
}

/// Format seconds since the Unix epoch as `YYYY-MM-DDTHH:MM:SSZ`, if the
/// year fits in four digits.
pub fn unix_to_time(secs: i64) -> Option<String> {
    let days = secs.div_euclid(86400);
    let rem = secs.rem_euclid(86400);
    let (y, m, d) = civil_from_days(days);
    if !(0..=9999).contains(&y) {
        return None;
    }
    Some(format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    ))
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
    fn time_arithmetic() {
        assert!(parse_time("2026-02-29T00:00:00Z").is_none());
        assert!(parse_time("2024-02-29T00:00:00Z").is_some());
        assert!(parse_time("2026-04-31T00:00:00Z").is_none());
        let t = time_to_unix("2026-12-13T05:30:00+05:30").unwrap();
        assert_eq!(unix_to_time(t).unwrap(), "2026-12-13T00:00:00Z");
        assert_eq!(time_to_unix("1970-01-01T00:00:00Z"), Some(0));
        for d in [-800_000, -1, 0, 1, 20_000, 2_900_000] {
            let (y, m, dd) = civil_from_days(d);
            assert_eq!(days_from_civil(y, m, dd), d);
        }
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
