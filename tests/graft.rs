use std::path::Path;
use std::process::Command;

use graft::check::{check, Phase, Severity};
use graft::merge::merge3;
use graft::project::Project;
use graft::{view, Unit};

fn read(p: &str) -> String {
    std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(p)).unwrap()
}

fn strip_iface(s: &str) -> String {
    s.lines()
        .map(|l| {
            if l.starts_with("iface: ") {
                "iface: X"
            } else {
                l
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn spec_examples_are_already_canonical() {
    for f in [
        "tests/fixtures/spec-example-1.yaml",
        "tests/fixtures/spec-example-2.yaml",
    ] {
        let src = read(f);
        let u = Unit::from_str(&src).unwrap();
        assert_eq!(strip_iface(&u.canonical()), strip_iface(&src), "{f}");
    }
}

#[test]
fn fmt_is_idempotent_and_order_free() {
    let messy = "out: {at: Time<UTC>}\nid: yabloko/parse-ts\n# a comment\nbody: {call: host/datetime.parse, args: {zone: 'UTC', text: $.text}}\nin:\n    text: String\n";
    let a = Unit::from_str(messy).unwrap().canonical();
    let b = Unit::from_str(&a).unwrap().canonical();
    assert_eq!(a, b);
    assert!(
        !a.contains('#')
            && !a.replace("{}", "").contains('{')
            && a.ends_with('\n')
            && !a.ends_with("\n\n")
    );
}

#[test]
fn iface_tracks_interface_not_body() {
    let src = read("examples/intent/units/parse-ts.yaml");
    let base = Unit::from_str(&src).unwrap();
    let mut body_only = base.clone();
    body_only.body[0].call = "host/datetime.parse_strict".into();
    assert_eq!(base.compute_iface(), body_only.compute_iface());
    let mut narrower = base.clone();
    narrower.contract.push("at.year >= 2000".into());
    assert_ne!(base.compute_iface(), narrower.compute_iface());
    let mut wider = base.clone();
    wider.effects.clock = true;
    assert_ne!(base.compute_iface(), wider.compute_iface());
}

#[test]
fn strict_loader_rejects_drift() {
    let bad = [
        ("id: a/b\nout: {x: Label}\nbody: {call: host/f}\nchecks:\n  - in: {}\n    out: {x: no}\n", "ambiguous"),
        ("id: a/b\nout: {x: String}\nbody: {call: host/f}\nchecks:\n  - in: {}\n    out: {x: 2:30}\n", "ambiguous"),
        ("id: a/b\nout: {x: Bool}\nbody: {call: host/f}\neffects: {net: yes}\n", "ambiguous"),
        ("id: a/b\nout: {x: Int}\nbody: {call: host/f}\nsurprise: 1\n", "unknown field"),
        ("id: a/b\nout: {x: Int}\nbody: {call: host/f}\neffects:\n  llm: {model: m, yields: Label}\n", "Uncertain"),
    ];
    for (src, want) in bad {
        let e = Unit::from_str(src).unwrap_err().to_string();
        assert!(e.contains(want), "{e}");
    }
}

#[test]
fn intent_example_checks_clean_but_cannot_ship() {
    let p = Project::load(Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/examples/intent"
    )));
    let r = check(&p);
    assert_eq!(r.errors(), 0, "{:#?}", r.diags);
    assert_eq!(r.holes["yabloko/classify-intent"].len(), 1);
    assert!(r.holes["yabloko/parse-ts"].is_empty());
}

#[test]
fn every_seeded_bug_is_caught() {
    let p = Project::load(Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/examples/bugs"
    )));
    let r = check(&p);
    let has = |phase: Phase, unit: &str| {
        r.diags
            .iter()
            .any(|d| d.severity == Severity::Error && d.phase == phase && d.unit.contains(unit))
    };
    assert!(has(Phase::Uncertain, "bad/route-guess"));
    assert!(has(Phase::Effects, "bad/offline-router"));
    assert!(has(Phase::Holes, "bad/magic-threshold"));
    assert!(has(Phase::Uncertain, "bad/sneaky-unwrap"));
    assert!(has(Phase::Contracts, "bad/broken-contract"));
    assert!(has(Phase::Load, "type-drift.yaml"));
    for good in [
        "yabloko/parse-ts",
        "yabloko/classify-intent",
        "yabloko/confirm-label",
    ] {
        assert_eq!(r.errors_for(good), 0, "{good}");
    }
}

#[test]
fn view_round_trips() {
    for f in ["parse-ts", "classify-intent", "confirm-label"] {
        let u = Unit::from_str(&read(&format!("examples/intent/units/{f}.yaml"))).unwrap();
        let v1 = view::render(&u);
        let back = view::parse(&v1).unwrap();
        assert_eq!(view::render(&back), v1, "{f}");
        let mut no_meta = u.clone();
        no_meta.meta = None;
        assert_eq!(back.canonical(), no_meta.canonical(), "{f}");
    }
}

#[test]
fn merge_by_field() {
    let base = read("examples/intent/units/parse-ts.yaml");
    let ours = base.replace(
        "\"at.second == text.second\"\neffects",
        "\"at.second == text.second\"\n  - \"at.month >= 1\"\neffects",
    );
    let theirs = base.replace("zone: UTC", "zone: Europe/London");
    assert_ne!(ours, base);
    assert_ne!(theirs, base);
    let m = merge3(&base, &ours, &theirs).unwrap();
    let text = m.text.expect("no conflict");
    assert!(text.contains("at.month >= 1") && text.contains("Europe/London"));
    // same field, different values: a real conflict
    let other = base.replace("zone: UTC", "zone: Asia/Kolkata");
    let m = merge3(&base, &theirs, &other).unwrap();
    assert_eq!(m.conflicts, vec!["body.args.zone".to_string()]);
}

#[test]
fn cli_ship_refuses_holes() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/examples/intent");
    let out = Command::new(env!("CARGO_BIN_EXE_graft"))
        .args(["ship", dir, "yabloko/classify-intent"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stdout).contains("threshold"));
    let out = Command::new(env!("CARGO_BIN_EXE_graft"))
        .args(["ship", dir, "yabloko/parse-ts"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0));
}
