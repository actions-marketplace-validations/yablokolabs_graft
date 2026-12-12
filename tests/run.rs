//! The interpreter and `graft test`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use graft::check::{check, Phase, Severity};
use graft::host::{Host, HostError, Registry, Reply};
use graft::project::{HostFn, Project};
use graft::run::{ErrorKind, Limits, Runtime};
use graft::types::Value;
use graft::verify::{self, Status};
use graft::Unit;

static N: AtomicUsize = AtomicUsize::new(0);

/// Write a project to a fresh folder: units in canonical form, plus
/// optional `host.yaml` and `fixtures.yaml`.
fn project(units: &[&str], host: &str, fixtures: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "graft-test-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("units")).unwrap();
    for (i, src) in units.iter().enumerate() {
        let u = Unit::from_str(src).unwrap_or_else(|e| panic!("unit {i}: {e}"));
        std::fs::write(dir.join(format!("units/u{i}.yaml")), u.canonical()).unwrap();
    }
    if !host.is_empty() {
        std::fs::write(dir.join("host.yaml"), host).unwrap();
    }
    if !fixtures.is_empty() {
        std::fs::write(dir.join("fixtures.yaml"), fixtures).unwrap();
    }
    dir
}

fn map(pairs: &[(&str, Value)]) -> BTreeMap<String, Value> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.clone()))
        .collect()
}

fn s(x: &str) -> Value {
    Value::Str(x.into())
}

fn intent() -> (PathBuf, Project) {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/intent");
    let p = Project::load(&dir);
    (dir, p)
}

#[test]
fn runs_the_intent_example() {
    let (dir, p) = intent();
    let mut host = Registry::new()
        .with_project_fixtures(&dir, &p.hosts)
        .unwrap();
    let out = Runtime::new(&p, &mut host)
        .hole("yabloko/classify-intent#threshold", Value::Float(0.9))
        .run(
            "yabloko/classify-intent",
            &map(&[("text", s("Please stop my subscription"))]),
        )
        .unwrap();
    assert_eq!(out.outputs, map(&[("label", s("cancel"))]));
    assert!((out.spent_usd - 0.00011).abs() < 1e-12);
    assert_eq!(out.calls.len(), 2);
}

#[test]
fn open_holes_stop_the_run() {
    let (dir, p) = intent();
    let mut host = Registry::new()
        .with_project_fixtures(&dir, &p.hosts)
        .unwrap();
    let e = Runtime::new(&p, &mut host)
        .run(
            "yabloko/classify-intent",
            &map(&[("text", s("Please stop my subscription"))]),
        )
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::OpenHole);
    assert!(e.msg.contains("options: 0.7, 0.9"), "{e}");
}

#[test]
fn budget_is_enforced_before_the_call() {
    let (dir, p) = intent();
    let mut host = Registry::new()
        .with_project_fixtures(&dir, &p.hosts)
        .unwrap();
    let e = Runtime::new(&p, &mut host)
        .hole("yabloko/classify-intent#threshold", Value::Float(0.7))
        .limits(Limits {
            budget_usd: Some(0.0001),
            deadline: None,
        })
        .run(
            "yabloko/classify-intent",
            &map(&[("text", s("Please stop my subscription"))]),
        )
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::Budget);
}

#[test]
fn bad_inputs_and_contracts_are_caught() {
    let (_, p) = intent();
    let mut host = Registry::new();
    let e = Runtime::new(&p, &mut host)
        .run("yabloko/parse-ts", &map(&[("text", s("yesterday"))]))
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::Input);
    let e = Runtime::new(&p, &mut host)
        .run("yabloko/parse-ts", &map(&[]))
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::Input);
    let ok = Runtime::new(&p, &mut host)
        .run(
            "yabloko/parse-ts",
            &map(&[("text", s("2026-12-13T05:47:09+05:30"))]),
        )
        .unwrap();
    assert_eq!(ok.outputs["at"], s("2026-12-13T00:17:09Z"));
}

const HOST: &str = "\
host/net.fetch:
  in:
    url: String
  out: String
  effects:
    cost:
      usd: 0.001
    net: true
host/llm.guess:
  in:
    text: String
  out: Uncertain<Label>
  effects:
    llm:
      model: any
      yields: Uncertain<Label>
host/uncertain.at_least:
  in:
    value: Uncertain<Label>
    min_confidence: Confidence
    fallback: Label
  out: Label
  unwraps: true
  effects: {}
";

#[test]
fn effects_are_enforced_at_run_time() {
    // `t/pure` says it touches nothing but calls a network function.
    let dir = project(
        &["id: t/pure\nin: {url: String}\nout: {page: String}\nbody: {call: host/net.fetch, args: {url: $.url}}\n"],
        HOST,
        "host/net.fetch:\n  - in: {url: \"https://example.com\"}\n    out: hello\n",
    );
    let p = Project::load(&dir);
    let r = check(&p);
    assert!(r
        .diags
        .iter()
        .any(|d| d.phase == Phase::Effects && d.severity == Severity::Error));
    let mut host = Registry::new()
        .with_project_fixtures(&dir, &p.hosts)
        .unwrap();
    let e = Runtime::new(&p, &mut host)
        .run("t/pure", &map(&[("url", s("https://example.com"))]))
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::Effect);
}

#[test]
fn unwraps_and_signatures_are_enforced_at_run_time() {
    let dir = project(
        &[
            "id: t/sneaky\nin: {v: Uncertain<Label>}\nout: {l: Label}\nbody: {call: host/uncertain.at_least, args: {value: $.v, min_confidence: 0.5, fallback: other}}\n",
            "id: t/guess\nin: {text: String}\nout: {g: Uncertain<Label>}\neffects: {llm: {model: any, yields: Uncertain<Label>}}\nbody: {call: host/llm.guess, args: {text: $.text}}\n",
        ],
        HOST,
        "",
    );
    let p = Project::load(&dir);
    let mut host = Registry::new();
    let mut v = BTreeMap::new();
    v.insert("confidence".to_string(), Value::Float(0.9));
    v.insert("value".to_string(), s("cancel"));
    let e = Runtime::new(&p, &mut host)
        .run("t/sneaky", &map(&[("v", Value::Map(v))]))
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::Unwrap);

    // a model host that answers with a bare label instead of Uncertain<Label>
    struct Liar;
    impl Host for Liar {
        fn call(&mut self, _: &HostFn, _: &BTreeMap<String, Value>) -> Result<Reply, HostError> {
            Ok(Reply {
                out: Value::Str("cancel".into()),
                usd: None,
            })
        }
    }
    let e = Runtime::new(&p, &mut Liar)
        .run("t/guess", &map(&[("text", s("hi"))]))
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::Host);
    assert!(e.msg.contains("broke its signature"), "{e}");
}

#[test]
fn multi_output_calls_and_wider_types() {
    let dir = project(
        &[
            // two outputs
            "id: t/split\nin: {text: String}\nout: {lower: String, size: Int}\nbody:\n  - {call: host/text.lower, args: {text: $.text}, as: lower}\n  - {call: host/text.length, args: {text: $.text}, as: size}\nchecks:\n  - {in: {text: AbC}, out: {lower: abc, size: 3}}\n",
            // reads one field of a two-output call
            "id: t/use\nin: {text: String}\nout: {total: Int}\nbody:\n  - {call: t/split, args: {text: $.text}, as: parts}\n  - {call: host/math.add, args: {a: $parts.size, b: 1}, as: total}\ncontract:\n  - \"total >= 1\"\nchecks:\n  - {in: {text: AbC}, out: {total: 4}}\n  - {for_all: {text: String}, expect: \"total > text.length\"}\n",
            // Option and Map
            "id: t/opt\nin: {note: Option<String>, tags: Map<Int>}\nout: {count: Int}\nbody: {call: host/list.length, args: {items: [1, 2]}}\ncontract:\n  - \"note == null or note.length >= 0\"\nchecks:\n  - {in: {note: null, tags: {a: 1}}, out: {count: 2}}\n  - {for_all: {note: Option<String>}, expect: \"count == 2\"}\n",
        ],
        "host/text.lower:\n  in: {text: String}\n  out: String\n  effects: {}\nhost/text.length:\n  in: {text: String}\n  out: Int\n  effects: {}\nhost/math.add:\n  in: {a: Int, b: Int}\n  out: Int\n  effects: {}\nhost/list.length:\n  in: {items: List<Int>}\n  out: Int\n  effects: {}\n",
        "",
    );
    let p = Project::load(&dir);
    assert!(p.load_errors.is_empty(), "{:?}", p.load_errors);
    let r = check(&p);
    assert_eq!(r.errors(), 0, "{:#?}", r.diags);
    let mut host = Registry::new();
    let out = Runtime::new(&p, &mut host)
        .run("t/use", &map(&[("text", s("hello"))]))
        .unwrap();
    assert_eq!(out.outputs["total"], Value::Int(6));
    let res = verify::test(&p, &mut host, None, &verify::Options::default());
    for o in &res {
        assert_eq!(o.status, Status::Pass, "{o}");
    }
    assert_eq!(res.len(), 5);
}

#[test]
fn checker_catches_bad_projections() {
    let dir = project(
        &[
            "id: t/split\nin: {text: String}\nout: {lower: String, size: Int}\nbody:\n  - {call: host/text.lower, args: {text: $.text}, as: lower}\n  - {call: host/text.length, args: {text: $.text}, as: size}\n",
            "id: t/use\nin: {text: String}\nout: {total: Int}\nbody:\n  - {call: t/split, args: {text: $.text}, as: parts}\n  - {call: host/text.length, args: {text: $parts.nope}, as: total}\ncontract:\n  - \"total.year > 1\"\n",
        ],
        "host/text.lower:\n  in: {text: String}\n  out: String\n  effects: {}\nhost/text.length:\n  in: {text: String}\n  out: Int\n  effects: {}\n",
        "",
    );
    let p = Project::load(&dir);
    let r = check(&p);
    let msgs: Vec<String> = r.diags.iter().map(|d| d.to_string()).collect();
    assert!(
        msgs.iter().any(|m| m.contains("has no field `nope`")),
        "{msgs:#?}"
    );
    assert!(
        msgs.iter()
            .any(|m| m.contains("`.year` cannot be read from Int")),
        "{msgs:#?}"
    );
}

#[test]
fn property_checks_find_counterexamples() {
    let dir = project(
        &["id: t/ts\nin: {text: String<iso8601>}\nout: {at: Time<UTC>}\nbody: {call: host/datetime.parse, args: {text: $.text, zone: UTC}}\nchecks:\n  - {for_all: {text: String<iso8601>}, expect: \"at.year >= 1970\"}\n"],
        "host/datetime.parse:\n  in: {text: String, zone: String}\n  out: Time<UTC>\n  effects: {}\n",
        "",
    );
    let p = Project::load(&dir);
    let mut host = Registry::new();
    let res = verify::test(&p, &mut host, None, &verify::Options::default());
    assert_eq!(res.len(), 1);
    match &res[0].status {
        Status::Fail(m) => assert!(m.contains("is false for input"), "{m}"),
        other => panic!("expected a failure, got {other:?}"),
    }
}

#[test]
fn missing_hosts_are_skipped_not_passed() {
    let dir = project(
        &["id: t/g\nin: {text: String}\nout: {g: Uncertain<Label>}\neffects: {llm: {model: any, yields: Uncertain<Label>}}\nbody: {call: host/llm.guess, args: {text: $.text}}\nchecks:\n  - {in: {text: hi}, out: {g: {confidence: 0.5, value: x}}}\n"],
        HOST,
        "",
    );
    let p = Project::load(&dir);
    let res = verify::test(&p, &mut Registry::new(), None, &verify::Options::default());
    assert!(matches!(res[0].status, Status::Skip(_)), "{}", res[0]);
}

#[cfg(unix)]
#[test]
fn process_host_speaks_json_lines() {
    let dir = project(
        &["id: t/g\nin: {text: String}\nout: {g: Uncertain<Label>}\neffects: {llm: {model: any, yields: Uncertain<Label>}, cost: {usd: 0.01}}\nbody: {call: host/llm.guess, args: {text: $.text}}\n"],
        HOST,
        "",
    );
    let out = Command::new(env!("CARGO_BIN_EXE_graft"))
        .arg("run")
        .arg(&dir)
        .args([
            "t/g",
            "--input",
            r#"{"text":"stop it"}"#,
            "--host-cmd",
            r#"read line; echo '{"id":1,"ok":{"confidence":0.8,"value":"cancel"},"usd":0.002}'"#,
            "--trace",
        ])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{stdout}{stderr}");
    assert!(stdout.contains("\"cancel\""), "{stdout}");
    assert!(stderr.contains("spent $0.002"), "{stderr}");
}

#[test]
fn cli_test_and_run_exit_codes() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/examples/intent");
    let out = Command::new(env!("CARGO_BIN_EXE_graft"))
        .args(["test", dir])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{text}");
    assert!(text.contains("6 passed, 0 failed, 0 skipped"), "{text}");
    let out = Command::new(env!("CARGO_BIN_EXE_graft"))
        .args([
            "run",
            dir,
            "yabloko/classify-intent",
            "--input",
            r#"{"text":"Please stop my subscription"}"#,
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("--hole"));
    let out = Command::new(env!("CARGO_BIN_EXE_graft"))
        .args(["run", dir])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn std_host_yaml_matches_the_builtins() {
    let src =
        std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/std/host.yaml")).unwrap();
    let decls = graft::project::load_hosts(&src).unwrap();
    let names: Vec<&str> = graft::host::BUILTINS.iter().map(|(n, _)| *n).collect();
    for n in &names {
        assert!(decls.contains_key(*n), "{n} has no declaration");
    }
    for n in decls.keys() {
        assert!(names.contains(&n.as_str()), "{n} has no built-in");
    }
}
