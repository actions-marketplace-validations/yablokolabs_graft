//! Three-way merge by field, not by line.
//!
//! Two edits conflict only when they change the same field to different
//! values. When both sides only append to the same list, both appends are
//! kept (ours first). The result is re-emitted in canonical form.

use std::collections::{BTreeMap, BTreeSet};

use crate::emit::Out;
use crate::model::Unit;
use crate::yaml::{classify_plain, parse, Node, Plain};

#[derive(Debug, Clone, PartialEq)]
enum G {
    Map(BTreeMap<String, G>),
    Seq(Vec<G>),
    Scalar(String, bool),
}

fn to_g(n: &Node) -> G {
    match n {
        Node::Map(m, _) => G::Map(m.iter().map(|(k, v)| (k.clone(), to_g(v))).collect()),
        Node::Seq(s, _) => G::Seq(s.iter().map(to_g).collect()),
        Node::Scalar(s) => G::Scalar(s.value.clone(), s.plain),
    }
}

fn to_out(g: &G) -> Out {
    match g {
        G::Map(m) => Out::Map(m.iter().map(|(k, v)| (k.clone(), to_out(v))).collect()),
        G::Seq(s) => Out::Seq(s.iter().map(to_out).collect()),
        G::Scalar(v, true) if !matches!(classify_plain(v), Plain::Str) => Out::Raw(v.clone()),
        G::Scalar(v, _) => Out::Str(v.clone()),
    }
}

fn join(p: &str, k: &str) -> String {
    if p.is_empty() {
        k.to_string()
    } else {
        format!("{p}.{k}")
    }
}

fn merge_opt(
    base: Option<&G>,
    ours: Option<&G>,
    theirs: Option<&G>,
    path: &str,
    conflicts: &mut Vec<String>,
) -> Option<G> {
    if ours == theirs {
        return ours.cloned();
    }
    if ours == base {
        return theirs.cloned();
    }
    if theirs == base {
        return ours.cloned();
    }
    match (base, ours, theirs) {
        (b, Some(G::Map(o)), Some(G::Map(t))) => {
            let empty = BTreeMap::new();
            let bm = match b {
                Some(G::Map(m)) => m,
                _ => &empty,
            };
            let keys: BTreeSet<&String> = bm.keys().chain(o.keys()).chain(t.keys()).collect();
            let mut out = BTreeMap::new();
            for k in keys {
                if let Some(v) = merge_opt(bm.get(k), o.get(k), t.get(k), &join(path, k), conflicts)
                {
                    out.insert(k.clone(), v);
                }
            }
            Some(G::Map(out))
        }
        (Some(G::Seq(b)), Some(G::Seq(o)), Some(G::Seq(t)))
            if o.starts_with(b) && t.starts_with(b) =>
        {
            let mut out = o.clone();
            for x in &t[b.len()..] {
                if !out.contains(x) {
                    out.push(x.clone());
                }
            }
            Some(G::Seq(out))
        }
        _ => {
            conflicts.push(path.to_string());
            ours.cloned()
        }
    }
}

#[derive(Debug)]
pub struct Merged {
    /// canonical text, when there were no conflicts
    pub text: Option<String>,
    /// field paths that both sides changed differently
    pub conflicts: Vec<String>,
}

/// Merge three versions of one unit file.
pub fn merge3(base: &str, ours: &str, theirs: &str) -> Result<Merged, String> {
    let p = |s: &str| parse(s).map(|n| to_g(&n)).map_err(|e| e.to_string());
    let (b, o, t) = (p(base)?, p(ours)?, p(theirs)?);
    // iface is derived; ignore it while merging and recompute after.
    let strip = |g: G| match g {
        G::Map(mut m) => {
            m.remove("iface");
            G::Map(m)
        }
        other => other,
    };
    let (b, o, t) = (strip(b), strip(o), strip(t));
    let mut conflicts = Vec::new();
    let merged = merge_opt(Some(&b), Some(&o), Some(&t), "", &mut conflicts)
        .unwrap_or(G::Map(BTreeMap::new()));
    if !conflicts.is_empty() {
        return Ok(Merged {
            text: None,
            conflicts,
        });
    }
    let Out::Map(m) = to_out(&merged) else {
        return Err("a unit is a map".into());
    };
    let text = crate::emit::emit(&m);
    let unit = Unit::from_str(&text).map_err(|e| format!("merged unit does not load: {e}"))?;
    Ok(Merged {
        text: Some(unit.canonical()),
        conflicts,
    })
}
