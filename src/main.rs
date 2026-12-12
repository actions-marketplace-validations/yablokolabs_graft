use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use graft::check::{check, Severity};
use graft::merge::merge3;
use graft::project::{unit_files, Project};
use graft::{view, Unit};

const USAGE: &str = "graft: a canonical program form for agents

usage:
  graft fmt [--check] <file|dir>...   rewrite units in canonical form (writes iface)
  graft check <dir>                   run every check: holes, effects, Uncertain<T>, checks, contracts
  graft ship <dir> <unit-id>          refuse if the unit has errors or depends on any hole
  graft view <file>                   print the human view
  graft unview <file>                 turn a human view back into canonical YAML
  graft iface <file>                  print the interface hash
  graft merge <base> <ours> <theirs>  three-way merge by field; prints the result
";

fn read(p: &Path) -> Result<String, String> {
    fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()))
}

fn load_unit(p: &Path) -> Result<Unit, String> {
    Unit::from_str(&read(p)?).map_err(|e| format!("{}:{e}", p.display()))
}

fn fmt(args: &[String]) -> Result<ExitCode, String> {
    let check_only = args.iter().any(|a| a == "--check");
    let paths: Vec<PathBuf> = args
        .iter()
        .filter(|a| *a != "--check")
        .map(PathBuf::from)
        .collect();
    if paths.is_empty() {
        return Err(USAGE.into());
    }
    let mut bad = 0;
    for root in paths {
        for f in unit_files(&root) {
            let src = read(&f)?;
            let unit = match Unit::from_str(&src) {
                Ok(u) => u,
                Err(e) => {
                    eprintln!("error: {}:{e}", f.display());
                    bad += 1;
                    continue;
                }
            };
            let canon = unit.canonical();
            if canon != src {
                if check_only {
                    println!("would reformat {}", f.display());
                    bad += 1;
                } else {
                    fs::write(&f, canon).map_err(|e| e.to_string())?;
                    println!("formatted {}", f.display());
                }
            }
        }
    }
    Ok(if bad > 0 {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    })
}

fn run_check(dir: &Path) -> (Project, graft::check::Report) {
    let p = Project::load(dir);
    let r = check(&p);
    (p, r)
}

fn print_report(r: &graft::check::Report, units: usize) {
    for d in &r.diags {
        println!("{d}");
    }
    let warnings = r
        .diags
        .iter()
        .filter(|d| d.severity == Severity::Warning)
        .count();
    let holed = r.holes.values().filter(|h| !h.is_empty()).count();
    println!(
        "\n{}, {}, {}, {} waiting on holes",
        count(units, "unit"),
        count(r.errors(), "error"),
        count(warnings, "warning"),
        count(holed, "unit")
    );
}

fn count(n: usize, word: &str) -> String {
    if n == 1 {
        format!("1 {word}")
    } else {
        format!("{n} {word}s")
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result: Result<ExitCode, String> = match args.first().map(String::as_str) {
        Some("fmt") => fmt(&args[1..]),
        Some("check") if args.len() == 2 => {
            let (p, r) = run_check(Path::new(&args[1]));
            print_report(&r, p.units.len());
            Ok(if r.errors() > 0 {
                ExitCode::from(1)
            } else {
                ExitCode::SUCCESS
            })
        }
        Some("ship") if args.len() == 3 => {
            let (p, r) = run_check(Path::new(&args[1]));
            let id = &args[2];
            if p.unit(id).is_none() {
                Err(format!("no unit `{id}`"))
            } else {
                let holes = r.holes.get(id).cloned().unwrap_or_default();
                let errors = r.errors();
                if errors > 0 {
                    for d in r.diags.iter().filter(|d| d.severity == Severity::Error) {
                        println!("{d}");
                    }
                    println!(
                        "\nrefused: {id} cannot ship while the project has {}",
                        count(errors, "error")
                    );
                    Ok(ExitCode::from(1))
                } else if !holes.is_empty() {
                    println!(
                        "refused: {id} depends on {}:",
                        count(holes.len(), "open hole")
                    );
                    for h in holes {
                        let (unit, hole) = h.split_once('#').unwrap_or((&h, ""));
                        let detail = p
                            .unit(unit)
                            .and_then(|u| u.holes.iter().find(|x| x.id == hole))
                            .map(|x| format!(" ({})", x.reason))
                            .unwrap_or_default();
                        println!("  {h}{detail}");
                    }
                    Ok(ExitCode::from(1))
                } else {
                    println!("ok: {id} has no errors and no open holes");
                    Ok(ExitCode::SUCCESS)
                }
            }
        }
        Some("view") if args.len() == 2 => load_unit(Path::new(&args[1])).map(|u| {
            print!("{}", view::render(&u));
            ExitCode::SUCCESS
        }),
        Some("unview") if args.len() == 2 => read(Path::new(&args[1]))
            .and_then(|s| view::parse(&s))
            .map(|u| {
                print!("{}", u.canonical());
                ExitCode::SUCCESS
            }),
        Some("iface") if args.len() == 2 => load_unit(Path::new(&args[1])).map(|u| {
            println!("{}", u.compute_iface());
            ExitCode::SUCCESS
        }),
        Some("merge") if args.len() == 4 => (|| {
            let m = merge3(
                &read(Path::new(&args[1]))?,
                &read(Path::new(&args[2]))?,
                &read(Path::new(&args[3]))?,
            )?;
            match m.text {
                Some(t) => {
                    print!("{t}");
                    Ok(ExitCode::SUCCESS)
                }
                None => {
                    for c in &m.conflicts {
                        eprintln!("conflict: {c}");
                    }
                    Ok(ExitCode::from(1))
                }
            }
        })(),
        Some("-h" | "--help" | "help") => {
            print!("{USAGE}");
            Ok(ExitCode::SUCCESS)
        }
        _ => Err(USAGE.into()),
    };
    match result {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::from(2)
        }
    }
}
