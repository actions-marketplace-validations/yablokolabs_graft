//! Reproducible benchmark for Graft's core claims.
//!
//! cargo run --release --example bench            # writes bench/RESULTS.md
//!
//! Needs `git` on PATH (for `git merge-file`). The static baseline in
//! part 3 also needs `python3` with `mypy` and `pyyaml`; without them that
//! column is reported as skipped.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use graft::check::{check, Phase, Severity};
use graft::merge::merge3;
use graft::model::{Check, Expr};
use graft::project::Project;
use graft::types::Value;
use graft::yaml::{classify_plain, parse, Node, Plain};
use graft::{view, Unit};

// ---------- tiny seeded PRNG (xorshift64*) ----------
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545F4914F6CDD1D)
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
    fn chance(&mut self, p: f64) -> bool {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64 <= p
    }
    fn shuffle<T>(&mut self, v: &mut [T]) {
        for i in (1..v.len()).rev() {
            let j = self.below(i as u64 + 1) as usize;
            v.swap(i, j);
        }
    }
}

fn tmpdir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("graft-bench-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

/// Number of conflict hunks `git merge-file` reports (0 = clean).
fn git_merge(dir: &Path, base: &str, ours: &str, theirs: &str) -> i32 {
    let (b, o, t) = (dir.join("base"), dir.join("ours"), dir.join("theirs"));
    fs::write(&b, base).unwrap();
    fs::write(&o, ours).unwrap();
    fs::write(&t, theirs).unwrap();
    let st = Command::new("git")
        .args(["merge-file", "-p", "-q"])
        .arg(&o)
        .arg(&b)
        .arg(&t)
        .output()
        .expect("git merge-file");
    st.status.code().unwrap_or(-1)
}

// ======================= Part 1: concurrent edits =======================

const FUNCS: usize = 12;

fn graft_unit(i: usize) -> Unit {
    Unit::from_str(&format!(
        "id: bench/f{i}\nin: {{x: Int}}\nout: {{y: Int}}\ncontract: [\"y >= 0\"]\n\
         body: {{call: host/op, args: {{x: $.x, k: {i}}}}}\n\
         checks:\n  - in: {{x: 1}}\n    out: {{y: {}}}\n",
        i + 1
    ))
    .unwrap()
}

fn py_prog() -> String {
    let mut s = String::from("from ops import op\n");
    for i in 0..FUNCS {
        let _ = write!(s, "\n\ndef f{i}(x: int) -> int:\n    \"\"\"f{i} promises: y >= 0\"\"\"\n    return op(x=x, k={i})\n");
    }
    s
}

fn py_tests() -> String {
    let mut s = String::from("from prog import *\n");
    for i in 0..FUNCS {
        let _ = write!(
            s,
            "\n\ndef test_f{i}() -> None:\n    assert f{i}(1) == {}\n",
            i + 1
        );
    }
    s
}

#[derive(Clone, Copy, Debug)]
enum Edit {
    AddUnit,
    ChangeConst(usize, i64),
    AddContract(usize, i64),
    AddCheck(usize, i64),
}

fn random_edit(r: &mut Rng) -> Edit {
    let i = r.below(FUNCS as u64) as usize;
    match r.below(4) {
        0 => Edit::AddUnit,
        1 => Edit::ChangeConst(i, 100 + r.below(900) as i64),
        2 => Edit::AddContract(i, 1000 + r.below(9000) as i64),
        _ => Edit::AddCheck(i, 2 + r.below(998) as i64),
    }
}

/// Apply an edit to the Python form: returns (prog.py, test_prog.py).
fn py_apply(e: Edit, tag: &str) -> (String, String) {
    let (mut prog, mut tests) = (py_prog(), py_tests());
    match e {
        Edit::AddUnit => {
            let _ = write!(prog, "\n\ndef g_{tag}(x: int) -> int:\n    \"\"\"g_{tag} promises: y >= 0\"\"\"\n    return op(x=x, k=42)\n");
        }
        Edit::ChangeConst(i, k) => {
            prog = prog.replace(
                &format!("return op(x=x, k={i})\n"),
                &format!("return op(x=x, k={k})\n"),
            );
        }
        Edit::AddContract(i, n) => {
            prog = prog.replace(
                &format!("\"\"\"f{i} promises: y >= 0\"\"\""),
                &format!("\"\"\"f{i} promises: y >= 0 and y < {n}\"\"\""),
            );
        }
        Edit::AddCheck(i, n) => {
            let _ = write!(
                tests,
                "\n\ndef test_f{i}_{n}() -> None:\n    assert f{i}({n}) == {}\n",
                n + i as i64
            );
        }
    }
    (prog, tests)
}

/// Apply an edit to the Graft form: returns changed or new files.
fn graft_apply(e: Edit, tag: &str) -> BTreeMap<String, String> {
    let mut files = BTreeMap::new();
    match e {
        Edit::AddUnit => {
            let mut u = graft_unit(0);
            u.id = format!("bench/g-{tag}");
            files.insert(format!("g-{tag}.yaml"), u.canonical());
        }
        Edit::ChangeConst(i, k) => {
            let mut u = graft_unit(i);
            u.body[0].args.insert("k".into(), Expr::Lit(Value::Int(k)));
            files.insert(format!("f{i}.yaml"), u.canonical());
        }
        Edit::AddContract(i, n) => {
            let mut u = graft_unit(i);
            u.contract.push(format!("y < {n}"));
            files.insert(format!("f{i}.yaml"), u.canonical());
        }
        Edit::AddCheck(i, n) => {
            let mut u = graft_unit(i);
            let mut input = BTreeMap::new();
            input.insert("x".to_string(), Value::Int(n));
            let mut output = BTreeMap::new();
            output.insert("y".to_string(), Value::Int(n + i as i64));
            u.checks.push(Check::Example { input, output });
            files.insert(format!("f{i}.yaml"), u.canonical());
        }
    }
    files
}

/// Python with one file per function and one test file per function.
fn py_split_base() -> BTreeMap<String, String> {
    let mut m = BTreeMap::new();
    for i in 0..FUNCS {
        m.insert(format!("f{i}.py"), format!("from ops import op\n\n\ndef f{i}(x: int) -> int:\n    \"\"\"f{i} promises: y >= 0\"\"\"\n    return op(x=x, k={i})\n"));
        m.insert(
            format!("test_f{i}.py"),
            format!(
                "from f{i} import f{i}\n\n\ndef test_f{i}() -> None:\n    assert f{i}(1) == {}\n",
                i + 1
            ),
        );
    }
    m
}

fn py_split_apply(e: Edit, tag: &str) -> BTreeMap<String, String> {
    let base = py_split_base();
    let mut out = BTreeMap::new();
    match e {
        Edit::AddUnit => {
            out.insert(format!("g_{tag}.py"), format!("from ops import op\n\n\ndef g_{tag}(x: int) -> int:\n    return op(x=x, k=42)\n"));
        }
        Edit::ChangeConst(i, k) => {
            let f = format!("f{i}.py");
            out.insert(
                f.clone(),
                base[&f].replace(&format!("k={i})"), &format!("k={k})")),
            );
        }
        Edit::AddContract(i, n) => {
            let f = format!("f{i}.py");
            out.insert(
                f.clone(),
                base[&f].replace("y >= 0\"", &format!("y >= 0 and y < {n}\"")),
            );
        }
        Edit::AddCheck(i, n) => {
            let f = format!("test_f{i}.py");
            let mut t = base[&f].clone();
            let _ = write!(
                t,
                "\n\ndef test_f{i}_{n}() -> None:\n    assert f{i}({n}) == {}\n",
                n + i as i64
            );
            out.insert(f, t);
        }
    }
    out
}

struct MergeStats {
    pairs: usize,
    py: usize,
    py_split: usize,
    graft_lines: usize,
    graft_fields: usize,
    by_kind: BTreeMap<String, [usize; 5]>,
}

fn kind(e: Edit) -> &'static str {
    match e {
        Edit::AddUnit => "add unit",
        Edit::ChangeConst(..) => "change constant",
        Edit::AddContract(..) => "add contract",
        Edit::AddCheck(..) => "add check",
    }
}

fn part1(pairs: usize, seed: u64) -> MergeStats {
    let dir = tmpdir("merge");
    let mut r = Rng(seed);
    let mut st = MergeStats {
        pairs,
        py: 0,
        py_split: 0,
        graft_lines: 0,
        graft_fields: 0,
        by_kind: BTreeMap::new(),
    };
    let (base_prog, base_tests) = (py_prog(), py_tests());
    let split_base = py_split_base();
    for p in 0..pairs {
        let (ea, eb) = (random_edit(&mut r), random_edit(&mut r));
        let (ta, tb) = (format!("{p}a"), format!("{p}b"));
        // Python, one prog file and one test file
        let (pa, qa) = py_apply(ea, &ta);
        let (pb, qb) = py_apply(eb, &tb);
        let mut py_conf = false;
        for (base, a, b) in [(&base_prog, &pa, &pb), (&base_tests, &qa, &qb)] {
            if a != base && b != base && git_merge(&dir, base, a, b) != 0 {
                py_conf = true;
            }
        }
        // Python, one file per function
        let (sa, sb) = (py_split_apply(ea, &ta), py_split_apply(eb, &tb));
        let mut split_conf = false;
        for (name, a) in &sa {
            if let (Some(b), Some(base)) = (sb.get(name), split_base.get(name)) {
                if git_merge(&dir, base, a, b) != 0 {
                    split_conf = true;
                }
            }
        }
        // Graft, one file per unit
        let (ga, gb) = (graft_apply(ea, &ta), graft_apply(eb, &tb));
        let (mut line_conf, mut field_conf) = (false, false);
        for (name, a) in &ga {
            if let Some(b) = gb.get(name) {
                let i: usize = name
                    .trim_start_matches('f')
                    .trim_end_matches(".yaml")
                    .parse()
                    .unwrap();
                let base = graft_unit(i).canonical();
                if git_merge(&dir, &base, a, b) != 0 {
                    line_conf = true;
                }
                if merge3(&base, a, b).unwrap().text.is_none() {
                    field_conf = true;
                }
            }
        }
        st.py += py_conf as usize;
        st.py_split += split_conf as usize;
        st.graft_lines += line_conf as usize;
        st.graft_fields += field_conf as usize;
        let key = {
            let mut k = [kind(ea), kind(eb)];
            k.sort();
            format!("{} + {}", k[0], k[1])
        };
        let e = st.by_kind.entry(key).or_insert([0; 5]);
        e[0] += 1;
        e[1] += py_conf as usize;
        e[2] += split_conf as usize;
        e[3] += line_conf as usize;
        e[4] += field_conf as usize;
    }
    let _ = fs::remove_dir_all(&dir);
    st
}

// ======================= Part 2: canonical determinism =======================

fn scalar_spelling(r: &mut Rng, value: &str, plain: bool) -> String {
    if plain {
        match classify_plain(value) {
            Plain::Float(f) => {
                let alts = [
                    value.to_string(),
                    format!("{value}0"),
                    format!("{:e}", f).replace('e', ".0e"),
                ];
                let pick = &alts[r.below(alts.len() as u64) as usize];
                // keep only spellings the strict loader accepts as the same float
                return if classify_plain(pick) == Plain::Float(f) {
                    pick.clone()
                } else {
                    value.to_string()
                };
            }
            Plain::Str => {}
            _ => return value.to_string(),
        }
    }
    let plain_safe = value
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "_$./<>+-=".contains(c))
        && classify_plain(value) == Plain::Str
        && value
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric() || "$_./".contains(c));
    let choice = r.below(3);
    if choice == 0 && plain_safe {
        value.to_string()
    } else if choice == 1 && !value.contains('\n') {
        format!("'{}'", value.replace('\'', "''"))
    } else {
        format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
    }
}

fn is_leaf_collection(n: &Node) -> bool {
    match n {
        Node::Map(m, _) => !m.is_empty() && m.iter().all(|(_, v)| matches!(v, Node::Scalar(_))),
        Node::Seq(s, _) => !s.is_empty() && s.iter().all(|v| matches!(v, Node::Scalar(_))),
        _ => false,
    }
}

fn flow(r: &mut Rng, n: &Node) -> String {
    match n {
        Node::Map(m, _) => {
            let mut e: Vec<_> = m.iter().collect();
            r.shuffle(&mut e);
            let parts: Vec<String> = e
                .iter()
                .map(|(k, v)| match v {
                    Node::Scalar(s) => format!("{k}: {}", scalar_spelling(r, &s.value, s.plain)),
                    _ => unreachable!(),
                })
                .collect();
            format!("{{{}}}", parts.join(", "))
        }
        Node::Seq(s, _) => {
            let parts: Vec<String> = s
                .iter()
                .map(|v| match v {
                    Node::Scalar(x) => scalar_spelling(r, &x.value, x.plain),
                    _ => unreachable!(),
                })
                .collect();
            format!("[{}]", parts.join(", "))
        }
        _ => unreachable!(),
    }
}

/// Write a value that follows `key:` (or `- `), at block indent `ind`.
fn after_colon(r: &mut Rng, v: &Node, ind: usize, w: usize, out: &mut String) {
    match v {
        Node::Scalar(s) => {
            let _ = write!(out, " {}", scalar_spelling(r, &s.value, s.plain));
            if r.chance(0.1) {
                out.push_str("  # note");
            }
            out.push('\n');
        }
        Node::Map(m, _) if m.is_empty() => out.push_str(" {}\n"),
        Node::Seq(s, _) if s.is_empty() => out.push_str(" []\n"),
        n if is_leaf_collection(n) && r.chance(0.35) => {
            let _ = writeln!(out, " {}", flow(r, n));
        }
        Node::Map(..) => {
            out.push('\n');
            block_map(r, v, ind + w, w, out, false);
        }
        Node::Seq(..) => {
            out.push('\n');
            let seq_ind = if r.chance(0.3) { ind } else { ind + w };
            block_seq(r, v, seq_ind, w, out);
        }
    }
}

fn block_map(r: &mut Rng, n: &Node, ind: usize, w: usize, out: &mut String, inline_first: bool) {
    let Node::Map(m, _) = n else { unreachable!() };
    let mut e: Vec<_> = m.iter().collect();
    r.shuffle(&mut e);
    for (i, (k, v)) in e.iter().enumerate() {
        if !(i == 0 && inline_first) {
            if r.chance(0.05) {
                out.push('\n');
            }
            if r.chance(0.05) {
                let _ = writeln!(out, "{}# agent note", " ".repeat(ind));
            }
            out.push_str(&" ".repeat(ind));
        }
        out.push_str(k);
        out.push(':');
        after_colon(r, v, ind, w, out);
    }
}

fn block_seq(r: &mut Rng, n: &Node, ind: usize, w: usize, out: &mut String) {
    let Node::Seq(items, _) = n else {
        unreachable!()
    };
    for it in items {
        out.push_str(&" ".repeat(ind));
        out.push('-');
        match it {
            Node::Map(m, _) if !m.is_empty() => {
                out.push(' ');
                block_map(r, it, ind + 2, w, out, true);
            }
            other => after_colon(r, other, ind, w, out),
        }
    }
}

fn random_spelling(r: &mut Rng, canonical: &str) -> String {
    let node = parse(canonical).unwrap();
    let w = [2, 3, 4][r.below(3) as usize];
    let mut out = String::new();
    if r.chance(0.2) {
        out.push_str("---\n");
    }
    if r.chance(0.3) {
        out.push_str("# written by an agent\n");
    }
    block_map(r, &node, 0, w, &mut out, false);
    out
}

// ======================= Part 3: seeded bugs =======================

const LABEL_SETS: [[&str; 3]; 5] = [
    ["cancel", "other", "refund"],
    ["refund", "cancel", "other"],
    ["other", "refund", "cancel"],
    ["cancel", "refund", "other"],
    ["refund", "other", "cancel"],
];

struct Bug {
    category: &'static str,
    yaml: String,
    py: String,
    /// phase the checker should report
    phase: Option<Phase>,
}

fn bugs() -> Vec<Bug> {
    let mut v = Vec::new();
    for i in 0..5 {
        let labels = LABEL_SETS[i];
        let yl = labels.join(", ");
        let pl = labels
            .iter()
            .map(|l| format!("\"{l}\""))
            .collect::<Vec<_>>()
            .join(", ");
        let llm = "effects:\n  net: true\n  llm: {model: openai/gpt-oss-120b, yields: Uncertain<Label>}\n";
        v.push(Bug {
            category: "model guess used as a decision",
            yaml: format!(
                "id: bad/route-{i}\nin: {{text: String}}\nout: {{label: Label}}\n{llm}\
                 body: {{call: host/llm.classify, args: {{text: $.text, labels: [{yl}]}}}}\n\
                 checks:\n  - in: {{text: \"x\"}}\n    out: {{label: {}}}\n",
                labels[0]
            ),
            py: format!(
                "def route_{i}(text: str) -> str:\n    return llm_classify(text, [{pl}])\n"
            ),
            phase: Some(Phase::Uncertain),
        });
        let partial = if i % 2 == 0 {
            ""
        } else {
            "effects: {net: true}\n"
        };
        v.push(Bug {
            category: "hidden effect (pure unit calls a model)",
            yaml: format!(
                "id: bad/offline-{i}\nin: {{text: String}}\nout: {{label: Label}}\n{partial}\
                 body: {{call: yabloko/classify-intent, args: {{text: $.text}}}}\n\
                 checks:\n  - in: {{text: \"x\"}}\n    out: {{label: {}}}\n",
                labels[0]
            ),
            py: format!(
                "def offline_{i}(text: str) -> str:\n    \"\"\"Pure: touches nothing.\"\"\"\n    return classify_intent(text)\n"
            ),
            phase: Some(Phase::Effects),
        });
        let t = format!("0.{}", 6 + i);
        v.push(Bug {
            category: "policy threshold hidden in code",
            yaml: format!(
                "id: bad/magic-{i}\nin: {{text: String}}\nout: {{label: Label}}\n{llm}\
                 body:\n  - {{call: host/llm.classify, args: {{text: $.text, labels: [{yl}]}}, as: guess}}\n  \
                 - {{call: yabloko/confirm-label, args: {{value: $guess, min_confidence: {t}}}, as: label}}\n\
                 checks:\n  - in: {{text: \"x\"}}\n    out: {{label: {}}}\n",
                labels[0]
            ),
            py: format!(
                "def magic_{i}(text: str) -> str:\n    return confirm_label(llm_classify(text, [{pl}]), {t})\n"
            ),
            phase: Some(Phase::Holes),
        });
        v.push(Bug {
            category: "guess unwrapped outside a checked unwraps unit",
            yaml: format!(
                "id: bad/sneaky-{i}\nin: {{guess: Uncertain<Label>, m: Confidence}}\nout: {{label: Label}}\n\
                 body: {{call: host/uncertain.at_least, args: {{value: $.guess, min_confidence: $.m, fallback: {}}}}}\n\
                 checks:\n  - in: {{guess: {{confidence: 0.9, value: {}}}, m: 0.5}}\n    out: {{label: {}}}\n",
                labels[1], labels[0], labels[0]
            ),
            py: format!(
                "def sneaky_{i}(guess: Uncertain[str], m: float) -> str:\n    return at_least(guess, m, \"{}\")\n",
                labels[1]
            ),
            phase: Some(Phase::Uncertain),
        });
        let year = 2030 + i;
        v.push(Bug {
            category: "example breaks the unit's own contract",
            yaml: format!(
                "id: bad/contract-{i}\nin: {{text: String}}\nout: {{at: Time<UTC>}}\ncontract: [\"at.year >= {year}\"]\n\
                 body: {{call: host/datetime.parse, args: {{text: $.text, zone: UTC}}}}\n\
                 checks:\n  - in: {{text: \"2026-12-13T00:47:00Z\"}}\n    out: {{at: \"2026-12-13T00:47:00Z\"}}\n"
            ),
            py: format!(
                "def contract_{i}(text: str) -> datetime.datetime:\n    \"\"\"Promises: year >= {year}.\"\"\"\n    return parse_ts(text)\n\n\
                 def test_contract_{i}() -> None:\n    assert contract_{i}(\"2026-12-13T00:47:00+00:00\").year >= {year}\n"
            ),
            phase: Some(Phase::Contracts),
        });
        let drift = ["no", "off", "yes", "2:30", "2026-12-13"][i];
        let (field_ty, line) = if i < 3 {
            ("Label", format!("out: {{label: {drift}}}"))
        } else {
            ("String", format!("out: {{label: {drift}}}"))
        };
        v.push(Bug {
            category: "YAML type drift (`no`, `2:30`, dates)",
            yaml: format!(
                "id: bad/drift-{i}\nin: {{text: String}}\nout: {{label: {field_ty}}}\n\
                 body: {{call: yabloko/parse-ts, args: {{text: $.text}}}}\n\
                 checks:\n  - in: {{text: \"x\"}}\n    {line}\n"
            ),
            py: String::new(),
            phase: Some(Phase::Load),
        });
        v.push(Bug {
            category: "clean control (no bug)",
            yaml: format!(
                "id: ok/clean-{i}\nin: {{text: String}}\nout: {{label: Label}}\n{llm}\
                 body: {{call: yabloko/classify-intent, args: {{text: $.text}}}}\n\
                 checks:\n  - in: {{text: \"x\"}}\n    out: {{label: {}}}\n",
                labels[0]
            ),
            py: format!("def clean_{i}(text: str) -> str:\n    return classify_intent(text)\n"),
            phase: None,
        });
    }
    v
}

const PY_PRELUDE: &str = r#"from typing import Generic, TypeVar
import datetime

T = TypeVar("T")


class Uncertain(Generic[T]):
    def __init__(self, value: T, confidence: float) -> None:
        self.value = value
        self.confidence = confidence


def llm_classify(text: str, labels: list[str]) -> Uncertain[str]:
    raise NotImplementedError


def at_least(value: Uncertain[str], min_confidence: float, fallback: str) -> str:
    return value.value if value.confidence >= min_confidence else fallback


def confirm_label(value: Uncertain[str], min_confidence: float) -> str:
    return at_least(value, min_confidence, "other")


THRESHOLD: float = 0.7


def classify_intent(text: str) -> str:
    return confirm_label(llm_classify(text, ["cancel", "other", "refund"]), THRESHOLD)


def parse_ts(text: str) -> datetime.datetime:
    return datetime.datetime.fromisoformat(text)


"#;

fn have_python_tools() -> bool {
    Command::new("python3")
        .args(["-c", "import mypy, yaml"])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

struct BugRow {
    total: usize,
    graft: usize,
    graft_right_phase: usize,
    baseline: Option<usize>,
}

fn part3(root: &Path) -> (BTreeMap<&'static str, BugRow>, bool) {
    let dir = tmpdir("bugs");
    let base = root.join("examples/intent");
    let host = fs::read_to_string(base.join("host.yaml")).unwrap();
    let good: Vec<(String, String)> = ["parse-ts", "classify-intent", "confirm-label"]
        .iter()
        .map(|f| {
            (
                format!("{f}.yaml"),
                fs::read_to_string(base.join(format!("units/{f}.yaml"))).unwrap(),
            )
        })
        .collect();
    let python = have_python_tools();
    let mut rows: BTreeMap<&'static str, BugRow> = BTreeMap::new();
    let all = bugs();

    // baseline: one mypy run over every Python variant
    let pydir = dir.join("py");
    fs::create_dir_all(&pydir).unwrap();
    let mut flagged: BTreeMap<usize, bool> = BTreeMap::new();
    if python {
        for (n, b) in all.iter().enumerate() {
            if !b.py.is_empty() {
                fs::write(
                    pydir.join(format!("case_{n}.py")),
                    format!("{PY_PRELUDE}{}", b.py),
                )
                .unwrap();
            }
        }
        let out = Command::new("python3")
            .args([
                "-m",
                "mypy",
                "--strict",
                "--no-incremental",
                "--no-error-summary",
            ])
            .arg(&pydir)
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        for line in text.lines() {
            if let Some(rest) = line.split("case_").nth(1) {
                if line.contains(": error:") {
                    if let Ok(n) = rest.split('.').next().unwrap_or("").parse::<usize>() {
                        flagged.insert(n, true);
                    }
                }
            }
        }
        // drift cases: does a plain YAML loader object?
        for (n, b) in all.iter().enumerate() {
            if b.py.is_empty() {
                let f = pydir.join(format!("drift_{n}.yaml"));
                fs::write(&f, &b.yaml).unwrap();
                let st = Command::new("python3")
                    .args(["-c", "import sys, yaml; yaml.safe_load(open(sys.argv[1]))"])
                    .arg(&f)
                    .output()
                    .unwrap();
                flagged.insert(n, !st.status.success());
            }
        }
    }

    for (n, b) in all.iter().enumerate() {
        let proj = dir.join(format!("case-{n}"));
        fs::create_dir_all(proj.join("units")).unwrap();
        fs::write(proj.join("host.yaml"), &host).unwrap();
        for (f, s) in &good {
            fs::write(proj.join("units").join(f), s).unwrap();
        }
        // agents hand in free YAML; the emitter writes the canonical form
        let canon = Unit::from_str(&b.yaml)
            .map(|u| u.canonical())
            .unwrap_or_else(|_| b.yaml.clone());
        fs::write(proj.join("units/case.yaml"), canon).unwrap();
        let p = Project::load(&proj);
        let r = check(&p);
        let errs: Vec<_> = r
            .diags
            .iter()
            .filter(|d| {
                d.severity == Severity::Error
                    && (d.unit.starts_with("bad/")
                        || d.unit.starts_with("ok/")
                        || d.unit.contains("case.yaml"))
            })
            .collect();
        let caught = !errs.is_empty();
        let right = match b.phase {
            Some(ph) => errs.iter().any(|d| d.phase == ph),
            None => errs.is_empty(),
        };
        let row = rows.entry(b.category).or_insert(BugRow {
            total: 0,
            graft: 0,
            graft_right_phase: 0,
            baseline: python.then_some(0),
        });
        row.total += 1;
        // for the control row, "caught" counts false alarms
        row.graft += caught as usize;
        row.graft_right_phase += right as usize;
        if let Some(bl) = row.baseline.as_mut() {
            *bl += *flagged.get(&n).unwrap_or(&false) as usize;
        }
    }
    let _ = fs::remove_dir_all(&dir);
    (rows, python)
}

// ======================= main =======================

fn main() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let seed = 20261212;
    let mut md = String::new();
    let git_version = Command::new("git")
        .arg("--version")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();

    let _ = writeln!(md, "# Benchmark results (synthetic)\n");
    let _ = writeln!(md, "> Part 1 below is a **simulation**: random small edits, not real agent work. It overstated Graft's lead. The real-agent merge benchmark is in [edits/RESULTS.md](edits/RESULTS.md), and a mutation benchmark with bugs Graft did not choose is in [mutants/RESULTS.md](mutants/RESULTS.md). Part 3's bugs were written to match Graft's checks.\n");
    let _ = writeln!(md, "Generated by `cargo run --release --example bench` (seed {seed}, {git_version}). Every number below comes from that run.\n");

    // ---- Part 1
    let pairs = 1000;
    let s = part1(pairs, seed);
    let pct = |n: usize, d: usize| format!("{:.1}%", 100.0 * n as f64 / d as f64);
    let _ = writeln!(md, "## 1. Two agents edit the same program at once\n");
    let _ = writeln!(md, "{pairs} simulated pairs. Each agent makes one random edit to a 12-function program: add a unit, change a constant, add a contract clause or add a check. The same edits are applied to a Python form (once as one module plus one test file, once as one file per function, merged with `git merge-file`) and to the Graft form (one canonical file per unit, merged both by line and with `graft merge`).\n");
    let _ = writeln!(md, "| Form | Pairs that conflict | Rate |\n|---|---:|---:|");
    let _ = writeln!(
        md,
        "| Python, one module, git line merge | {} | {} |",
        s.py,
        pct(s.py, s.pairs)
    );
    let _ = writeln!(
        md,
        "| Python, one file per function, git line merge | {} | {} |",
        s.py_split,
        pct(s.py_split, s.pairs)
    );
    let _ = writeln!(
        md,
        "| Graft canonical files, git line merge | {} | {} |",
        s.graft_lines,
        pct(s.graft_lines, s.pairs)
    );
    let _ = writeln!(
        md,
        "| Graft, field merge (`graft merge`) | {} | {} |\n",
        s.graft_fields,
        pct(s.graft_fields, s.pairs)
    );
    let _ = writeln!(md, "<details><summary>By edit pair</summary>\n\n| Edit pair | Pairs | Python module | Python per file | Graft lines | Graft fields |\n|---|---:|---:|---:|---:|---:|");
    for (k, v) in &s.by_kind {
        let _ = writeln!(
            md,
            "| {k} | {} | {} | {} | {} | {} |",
            v[0], v[1], v[2], v[3], v[4]
        );
    }
    let _ = writeln!(md, "\n</details>\n");
    let _ = writeln!(md, "The field-merge conflicts that remain are real: both agents set the same constant to different values.\n");

    // ---- Part 2
    let mut corpus: Vec<Unit> = ["parse-ts", "classify-intent", "confirm-label"]
        .iter()
        .map(|f| {
            Unit::from_str(
                &fs::read_to_string(root.join(format!("examples/intent/units/{f}.yaml"))).unwrap(),
            )
            .unwrap()
        })
        .collect();
    corpus.extend((0..FUNCS).map(graft_unit));
    let per_unit = 300;
    let mut r = Rng(seed ^ 0xabc);
    let (mut same_bytes, mut same_iface, mut total, mut distinct_inputs) =
        (0, 0, 0, std::collections::BTreeSet::new());
    for u in &corpus {
        let canon = u.canonical();
        for _ in 0..per_unit {
            let sp = random_spelling(&mut r, &canon);
            distinct_inputs.insert(sp.clone());
            total += 1;
            match Unit::from_str(&sp) {
                Ok(v) => {
                    same_bytes += (v.canonical() == canon) as usize;
                    same_iface += (v.compute_iface() == u.compute_iface()) as usize;
                }
                Err(e) => eprintln!("spelling failed to load: {e}\n{sp}"),
            }
        }
    }
    let _ = writeln!(md, "## 2. Same meaning, same bytes\n");
    let _ = writeln!(md, "{total} random spellings of {} units ({} distinct texts): shuffled keys at every level, block or flow collections, plain, single or double quotes, 2 to 4 space indents, comments, blank lines, other float spellings.\n", corpus.len(), distinct_inputs.len());
    let _ = writeln!(md, "| Result | Count |\n|---|---:|\n| Emitted bytes identical to the canonical form | {same_bytes} / {total} |\n| iface hash identical | {same_iface} / {total} |\n");

    // ---- Part 3
    let (rows, python) = part3(&root);
    let _ = writeln!(
        md,
        "## 3. Seeded bugs: model guesses, hidden effects, hidden defaults\n"
    );
    let _ = writeln!(md, "Each bug is written twice: as a Graft unit, and as typed Python with a generic `Uncertain[T]` class, checked with `mypy --strict` (the YAML drift cases use PyYAML `safe_load` as the baseline loader). Five variants per category; variants differ only in names, labels and values.\n");
    if python {
        let _ = writeln!(md, "| Category | Cases | Graft flags it | Graft, right phase | Baseline flags it |\n|---|---:|---:|---:|---:|");
    } else {
        let _ = writeln!(md, "Baseline skipped: python3 with mypy and pyyaml was not found.\n\n| Category | Cases | Graft flags it | Graft, right phase |\n|---|---:|---:|---:|");
    }
    let order = [
        "model guess used as a decision",
        "guess unwrapped outside a checked unwraps unit",
        "hidden effect (pure unit calls a model)",
        "policy threshold hidden in code",
        "example breaks the unit's own contract",
        "YAML type drift (`no`, `2:30`, dates)",
        "clean control (no bug)",
    ];
    let (mut tb, mut tg, mut tbl) = (0, 0, 0);
    for k in order {
        let row = &rows[k];
        let label = if k.starts_with("clean") {
            format!("{k}: false alarms")
        } else {
            k.to_string()
        };
        if !k.starts_with("clean") {
            tb += row.total;
            tg += row.graft;
            tbl += row.baseline.unwrap_or(0);
        }
        match row.baseline {
            Some(b) => {
                let _ = writeln!(
                    md,
                    "| {label} | {} | {} | {} | {b} |",
                    row.total, row.graft, row.graft_right_phase
                );
            }
            None => {
                let _ = writeln!(
                    md,
                    "| {label} | {} | {} | {} |",
                    row.total, row.graft, row.graft_right_phase
                );
            }
        }
    }
    if python {
        let _ = writeln!(md, "| **All bugs** | **{tb}** | **{tg}** | | **{tbl}** |\n");
    }
    let _ = writeln!(md, "The baseline is static only. A Python test run would catch the contract case once the code exists; Graft catches it from the declared example before any code runs.\n");

    // ---- Part 4
    let mut rt_ok = 0;
    let mut rt_total = 0;
    let mut rt_canon_ok = 0;
    let mut units_for_rt: Vec<Unit> = corpus.clone();
    for b in bugs() {
        if let Ok(u) = Unit::from_str(&b.yaml) {
            units_for_rt.push(u);
        }
    }
    let mut r2 = Rng(seed ^ 0x77);
    for u in corpus.iter() {
        for _ in 0..20 {
            if let Ok(v) = Unit::from_str(&random_spelling(&mut r2, &u.canonical())) {
                units_for_rt.push(v);
            }
        }
    }
    for u in &units_for_rt {
        rt_total += 1;
        let v1 = view::render(u);
        if let Ok(back) = view::parse(&v1) {
            rt_ok += (view::render(&back) == v1) as usize;
            let mut no_meta = u.clone();
            no_meta.meta = None;
            rt_canon_ok += (back.canonical() == no_meta.canonical()) as usize;
        }
    }
    let _ = writeln!(md, "## 4. Human view round trip\n");
    let _ = writeln!(md, "| Result | Count |\n|---|---:|\n| view -> canonical -> view gives identical bytes | {rt_ok} / {rt_total} |\n| view -> canonical equals the original canonical form (minus `meta`) | {rt_canon_ok} / {rt_total} |\n");

    let _ = writeln!(md, "## Limits\n");
    let _ = writeln!(
        md,
        "- The edits in part 1 are simulated and small. Real agent edits are larger and messier: see edits/RESULTS.md."
    );
    let _ = writeln!(md, "- Part 1 merges with plain `git merge-file`. A language-aware merge tool for Python would do better than the line merge shown here.");
    let _ = writeln!(md, "- Part 3 uses bugs written to match what Graft checks. It shows the checks work, not how often such bugs occur.");
    let _ = writeln!(
        md,
        "- The view drops `meta`, so part 4 compares canonical forms without it."
    );

    fs::create_dir_all(root.join("bench")).unwrap();
    fs::write(root.join("bench/RESULTS.md"), &md).unwrap();
    print!("{md}");
}
