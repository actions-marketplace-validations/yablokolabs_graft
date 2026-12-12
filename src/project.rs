//! A project: a folder of unit files plus an optional `host.yaml`.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::model::{load_effects, Effects, Unit};
use crate::types::Ty;
use crate::yaml::{parse, Node};

/// A function provided by the host language, declared in `host.yaml`.
#[derive(Debug, Clone)]
pub struct HostFn {
    pub name: String,
    pub inputs: BTreeMap<String, Ty>,
    pub out: Ty,
    pub effects: Effects,
    /// takes an `Uncertain<T>` and returns a plain value; only `unwraps` units may call it
    pub unwraps: bool,
}

#[derive(Debug)]
pub struct UnitFile {
    pub path: PathBuf,
    pub src: String,
    pub unit: Unit,
}

#[derive(Debug, Default)]
pub struct Project {
    pub units: Vec<UnitFile>,
    pub hosts: BTreeMap<String, HostFn>,
    /// (file, message) for files that failed to load
    pub load_errors: Vec<(PathBuf, String)>,
}

fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    let mut entries: Vec<_> = rd.flatten().map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            collect(&p, out);
        } else if p.extension().is_some_and(|e| e == "yaml" || e == "yml") {
            out.push(p);
        }
    }
}

/// All YAML files under `path` (or `path` itself), excluding `host.yaml`
/// and `fixtures.yaml`.
pub fn unit_files(path: &Path) -> Vec<PathBuf> {
    let mut v = Vec::new();
    if path.is_dir() {
        collect(path, &mut v);
    } else {
        v.push(path.to_path_buf());
    }
    v.retain(|p| {
        p.file_name()
            .is_none_or(|n| n != "host.yaml" && n != "fixtures.yaml")
    });
    v
}

pub fn load_hosts(src: &str) -> Result<BTreeMap<String, HostFn>, String> {
    let node = parse(src).map_err(|e| e.to_string())?;
    let Node::Map(m, _) = node else {
        return Err("host.yaml is a map of host functions".into());
    };
    let mut out = BTreeMap::new();
    for (name, def) in &m {
        if !name.starts_with("host/") {
            return Err(format!(
                "{}: host function names start with host/",
                def.pos()
            ));
        }
        let Node::Map(dm, _) = def else {
            return Err(format!("{name}: expected a map"));
        };
        let mut inputs = BTreeMap::new();
        let mut outty = None;
        let mut effects = Effects::default();
        let mut unwraps = false;
        for (k, v) in dm {
            match (k.as_str(), v) {
                ("in", Node::Map(fm, _)) => {
                    for (f, t) in fm {
                        let Node::Scalar(s) = t else {
                            return Err(format!("{name}.in.{f}: expected a type"));
                        };
                        inputs.insert(
                            f.clone(),
                            Ty::parse(&s.value).map_err(|e| format!("{name}.in.{f}: {e}"))?,
                        );
                    }
                }
                ("out", Node::Scalar(s)) => {
                    outty = Some(Ty::parse(&s.value).map_err(|e| format!("{name}.out: {e}"))?)
                }
                ("effects", _) => {
                    effects =
                        load_effects(v, &format!("{name}.effects")).map_err(|e| e.to_string())?
                }
                ("unwraps", Node::Scalar(s))
                    if s.plain && (s.value == "true" || s.value == "false") =>
                {
                    unwraps = s.value == "true"
                }
                _ => return Err(format!("{name}: unknown or malformed field `{k}`")),
            }
        }
        let out_ty = outty.ok_or_else(|| format!("{name}: missing `out`"))?;
        if effects.llm.is_some() && !out_ty.is_uncertain() {
            return Err(format!(
                "{name}: an llm host function must return Uncertain<T>, not {out_ty}"
            ));
        }
        if unwraps && !inputs.values().any(Ty::contains_uncertain) {
            return Err(format!(
                "{name}: an unwraps host function takes an Uncertain<T> input"
            ));
        }
        out.insert(
            name.clone(),
            HostFn {
                name: name.clone(),
                inputs,
                out: out_ty,
                effects,
                unwraps,
            },
        );
    }
    Ok(out)
}

impl Project {
    pub fn load(path: &Path) -> Project {
        let mut p = Project::default();
        let host = if path.is_dir() {
            path.join("host.yaml")
        } else {
            path.with_file_name("host.yaml")
        };
        if host.exists() {
            match fs::read_to_string(&host)
                .map_err(|e| e.to_string())
                .and_then(|s| load_hosts(&s))
            {
                Ok(h) => p.hosts = h,
                Err(e) => p.load_errors.push((host.clone(), e)),
            }
        }
        for f in unit_files(path) {
            match fs::read_to_string(&f) {
                Err(e) => p.load_errors.push((f, e.to_string())),
                Ok(src) => match Unit::from_str(&src) {
                    Ok(unit) => p.units.push(UnitFile { path: f, src, unit }),
                    Err(e) => p.load_errors.push((f, e.to_string())),
                },
            }
        }
        p
    }

    pub fn unit(&self, id: &str) -> Option<&Unit> {
        self.units.iter().map(|u| &u.unit).find(|u| u.id == id)
    }
}
