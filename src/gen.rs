//! Seeded value generators for property checks.

use std::collections::BTreeMap;

use crate::types::{days_in_month, Ty, Value};

/// SplitMix64: small, fast and reproducible from a seed.
#[derive(Debug, Clone)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed)
    }
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    /// A number in `lo..=hi`.
    pub fn range(&mut self, lo: i64, hi: i64) -> i64 {
        let span = (hi - lo) as u64 + 1;
        lo + (self.next_u64() % span) as i64
    }
    pub fn unit(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }
    pub fn chance(&mut self, p: f64) -> bool {
        self.unit() < p
    }
    fn pick<'a, T>(&mut self, xs: &'a [T]) -> &'a T {
        &xs[self.range(0, xs.len() as i64 - 1) as usize]
    }
}

const WORDS: &[&str] = &[
    "alpha", "cancel", "delta", "other", "refund", "x", "zeta", "q_1", "north", "basket",
];

fn word(r: &mut Rng) -> String {
    let n = r.range(1, 8);
    (0..n)
        .map(|_| (b'a' + r.range(0, 25) as u8) as char)
        .collect()
}

fn text(r: &mut Rng) -> String {
    const POOL: &[char] = &[
        'a', 'b', 'z', 'A', 'Z', '0', '9', ' ', '\t', '\n', '"', '\'', '\\', ':', '#', '-', '{',
        '}', '[', ']', ',', '$', 'é', 'ß', '中', '😀',
    ];
    if r.chance(0.2) {
        return r.pick(WORDS).to_string();
    }
    let n = r.range(0, 12);
    (0..n).map(|_| *r.pick(POOL)).collect()
}

/// An RFC 3339 time from years 0001 to 9999, with a `Z`, an offset or a
/// fraction of a second now and then.
pub fn time(r: &mut Rng, offsets: bool) -> String {
    let y = if r.chance(0.5) {
        r.range(1, 9999)
    } else {
        r.range(1900, 2100)
    };
    let m = r.range(1, 12);
    let d = r.range(1, days_in_month(y, m));
    let base = format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}",
        r.range(0, 23),
        r.range(0, 59),
        r.range(0, 59)
    );
    let frac = if r.chance(0.2) {
        format!(".{}", r.range(0, 999_999))
    } else {
        String::new()
    };
    // offsets can move a time across a year; keep away from 0000 and 10000
    let zone = if offsets && (2..=9998).contains(&y) && r.chance(0.5) {
        let sign = if r.chance(0.5) { '+' } else { '-' };
        format!(
            "{sign}{:02}:{}",
            r.range(0, 14),
            r.pick(&["00", "30", "45"])
        )
    } else {
        "Z".to_string()
    };
    format!("{base}{frac}{zone}")
}

/// A random value of type `t`.
pub fn value(t: &Ty, r: &mut Rng) -> Value {
    match t {
        Ty::Str(Some(f)) if f == "iso8601" => Value::Str(time(r, true)),
        Ty::Str(_) => Value::Str(text(r)),
        Ty::Time(_) => Value::Str(time(r, false)),
        Ty::Named(_) => Value::Str(if r.chance(0.5) {
            r.pick(WORDS).to_string()
        } else {
            word(r)
        }),
        Ty::Int => Value::Int(if r.chance(0.2) {
            *r.pick(&[0, 1, -1, 2, i32::MAX as i64, i32::MIN as i64])
        } else {
            r.range(-1_000_000, 1_000_000)
        }),
        Ty::Float => Value::Float(if r.chance(0.2) {
            *r.pick(&[0.0, 1.0, -1.0, 0.5, 1e-9])
        } else {
            (r.unit() - 0.5) * 2e6
        }),
        Ty::Bool => Value::Bool(r.chance(0.5)),
        Ty::Confidence => Value::Float(if r.chance(0.2) {
            *r.pick(&[0.0, 1.0, 0.5])
        } else {
            r.unit()
        }),
        Ty::List(inner) => {
            let n = r.range(0, 4);
            Value::List((0..n).map(|_| value(inner, r)).collect())
        }
        Ty::Map(inner) => {
            let n = r.range(0, 3);
            Value::Map((0..n).map(|_| (word(r), value(inner, r))).collect())
        }
        Ty::Option(inner) => {
            if r.chance(0.25) {
                Value::Null
            } else {
                value(inner, r)
            }
        }
        Ty::Uncertain(inner) => {
            let mut m = BTreeMap::new();
            m.insert("confidence".to_string(), value(&Ty::Confidence, r));
            m.insert("value".to_string(), value(inner, r));
            Value::Map(m)
        }
        Ty::Record(fields) => Value::Map(
            fields
                .iter()
                .map(|(k, t)| (k.clone(), value(t, r)))
                .collect(),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_values_conform() {
        let mut r = Rng::new(7);
        for s in [
            "String",
            "String<iso8601>",
            "Time<UTC>",
            "Int",
            "Float",
            "Confidence",
            "List<Uncertain<Label>>",
            "Map<Option<Int>>",
        ] {
            let t = Ty::parse(s).unwrap();
            for _ in 0..500 {
                let v = value(&t, &mut r);
                assert!(v.conform(&t).is_ok(), "{s}: {v:?}");
            }
        }
    }
}
