//! Property-based tests of the canonical form, the view, the parsers and
//! the merge. Run more cases with `PROPTEST_CASES=10000 cargo test --test fuzz`.

use std::collections::BTreeMap;

use proptest::prelude::*;

use graft::merge::merge3;
use graft::model::Expr;
use graft::types::Value;
use graft::{expr, view, Unit};

const BASE: &str = include_str!("../examples/intent/units/parse-ts.yaml");
const UNCERTAIN: &str = include_str!("../examples/intent/units/classify-intent.yaml");

fn ident() -> impl Strategy<Value = String> {
    "[a-z_][a-z0-9_]{0,8}"
}

/// Any text. A literal argument that starts with `$` is stored as `$$...`.
fn text() -> impl Strategy<Value = String> {
    prop_oneof![
        any::<String>(),
        any::<String>().prop_map(|s| format!("${s}")),
        Just("$hole.x".to_string()),
        Just("$$".to_string()),
    ]
}

fn leaf() -> impl Strategy<Value = Value> {
    prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::Bool),
        any::<i64>().prop_map(Value::Int),
        any::<f64>()
            .prop_filter("finite", |f| f.is_finite())
            .prop_map(Value::Float),
        text().prop_map(Value::Str),
    ]
}

fn value() -> impl Strategy<Value = Value> {
    leaf().prop_recursive(3, 24, 4, |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..4).prop_map(Value::List),
            prop::collection::btree_map(ident(), inner, 0..4).prop_map(Value::Map),
        ]
    })
}

/// The parse-ts example with random literals, contract text and hole reasons.
fn unit() -> impl Strategy<Value = Unit> {
    (
        value(),
        prop::collection::vec(text(), 0..3),
        text(),
        any::<bool>(),
    )
        .prop_map(|(zone, contract, reason, which)| {
            let mut u = Unit::from_str(if which { BASE } else { UNCERTAIN }).unwrap();
            if let Some(s) = u.body.first_mut() {
                s.args.insert("extra".into(), Expr::Lit(zone));
            }
            u.contract = contract;
            for h in &mut u.holes {
                h.reason = reason.clone();
            }
            u
        })
}

proptest! {
    #[test]
    fn canonical_form_round_trips(u in unit()) {
        let c1 = u.canonical();
        let u2 = Unit::from_str(&c1).map_err(|e| TestCaseError::fail(format!("{e}\n{c1}")))?;
        prop_assert_eq!(&u2.canonical(), &c1);
        prop_assert_eq!(u2.compute_iface(), u.compute_iface());
    }

    #[test]
    fn view_round_trips(u in unit()) {
        let v1 = view::render(&u);
        let back = view::parse(&v1).map_err(|e| TestCaseError::fail(format!("{e}\n{v1}")))?;
        prop_assert_eq!(view::render(&back), v1);
        let mut no_meta = u.clone();
        no_meta.meta = None;
        prop_assert_eq!(back.canonical(), no_meta.canonical());
    }

    #[test]
    fn merge_of_identical_sides_is_identity(u in unit()) {
        let c = u.canonical();
        let m = merge3(&c, &c, &c).unwrap();
        prop_assert_eq!(m.text, Some(c));
    }

    #[test]
    fn parsers_never_panic(s in any::<String>()) {
        let _ = Unit::from_str(&s);
        let _ = view::parse(&s);
        let _ = expr::parse(&s);
        let _ = merge3(&s, &s, &s);
    }

    #[test]
    fn parsers_never_panic_near_valid_input(cut in 0usize..2000, junk in any::<String>()) {
        for src in [BASE, UNCERTAIN] {
            let at = src.char_indices().map(|(i, _)| i).nth(cut % src.chars().count()).unwrap_or(0);
            let s = format!("{}{}{}", &src[..at], junk, &src[at..]);
            let _ = Unit::from_str(&s);
            let v = format!("{}{}", junk, view::render(&Unit::from_str(src).unwrap()));
            let _ = view::parse(&v);
        }
    }

    #[test]
    fn expressions_never_panic_when_evaluated(src in "[a-z0-9 .()<>=!\"]{0,30}", n in any::<i64>()) {
        if let Ok(e) = expr::parse(&src) {
            let mut scope = BTreeMap::new();
            scope.insert("a".to_string(), Value::Int(n));
            scope.insert("b".to_string(), Value::Null);
            let _ = expr::eval(&e, &scope);
        }
    }
}
