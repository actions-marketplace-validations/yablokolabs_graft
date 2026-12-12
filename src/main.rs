use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use graft::check::{check, Severity};
use graft::host::{from_json, process_policy, project_dir, to_json, Process, Registry};
use graft::merge::merge3;
use graft::project::{unit_files, Project};
use graft::run::{Limits, Runtime};
use graft::sandbox::{self, Policy};
use graft::types::Value;
use graft::verify::{self, Status};
use graft::{view, Unit};

const USAGE: &str = "graft: a canonical program form for agents

usage:
  graft fmt [--check] <file|dir>...   rewrite units in canonical form (writes iface)
  graft check <dir>                   run every check: holes, effects, Uncertain<T>, checks, contracts
  graft run <dir> <unit-id> [options] run a unit and print its outputs as JSON
  graft test <dir> [unit-id] [options] run example and property checks
  graft ship <dir> <unit-id>          refuse if the unit has errors or depends on any hole
  graft view <file>                   print the human view
  graft unview <file>                 turn a human view back into canonical YAML
  graft iface <file>                  print the interface hash
  graft merge <base> <ours> <theirs>  three-way merge by field; prints the result
  graft sandbox <dir> [options]       show the limits and sandbox a --host-cmd would run under
  graft --version

options for run and test:
  --input JSON | --input @file.json   inputs as a JSON object (run only)
  --hole unit#hole=VALUE              fill a hole; VALUE is JSON, or else a string
  --host-cmd CMD                      answer host calls with a JSON-lines program
  --no-builtins                       do not use the built-in host functions
  --budget-usd N                      refuse calls that would spend more than N
  --timeout-ms N                      stop a run after N milliseconds
  --trace                             print every host call to stderr (run only)
  --cases N --seed N                  property cases and seed (test only)

limits and sandbox for --host-cmd (0 turns a limit off):
  --host-timeout-ms N                 stop the process if one call takes longer (default 30000)
  --host-memory-mb N                  address-space limit (default 2048; not on macOS)
  --host-cpu-secs N                   CPU time limit (default 60)
  --allow-read PATH                   let the process read PATH too (repeatable)
  --allow-write PATH                  let the process write PATH too (repeatable)
  --no-sandbox                        keep the limits but drop the network and file sandbox
  --require-sandbox                   refuse to start if any protection is unavailable here

The process may use the network only if a function it may serve declares
`net: true`, and may touch files only under the project directory (read)
and the `read` and `write` paths declared in host.yaml.

Host functions are answered by fixtures.yaml in the project, then the
built-ins, then --host-cmd. Exit codes: 0 ok, 1 checks or run failed,
2 bad usage.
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

struct RunOpts {
    pos: Vec<String>,
    input: Option<String>,
    holes: BTreeMap<String, Value>,
    host_cmd: Option<String>,
    builtins: bool,
    budget: Option<f64>,
    timeout_ms: Option<u64>,
    trace: bool,
    cases: Option<usize>,
    seed: Option<u64>,
    host_timeout_ms: u64,
    host_memory_mb: u64,
    host_cpu_secs: u64,
    allow_read: Vec<String>,
    allow_write: Vec<String>,
    sandbox: bool,
    require_sandbox: bool,
}

fn parse_opts(args: &[String]) -> Result<RunOpts, String> {
    let mut o = RunOpts {
        pos: Vec::new(),
        input: None,
        holes: BTreeMap::new(),
        host_cmd: None,
        builtins: true,
        budget: None,
        timeout_ms: None,
        trace: false,
        cases: None,
        seed: None,
        host_timeout_ms: sandbox::DEFAULT_CALL_TIMEOUT_MS,
        host_memory_mb: sandbox::DEFAULT_MEMORY_MB,
        host_cpu_secs: sandbox::DEFAULT_CPU_SECS,
        allow_read: Vec::new(),
        allow_write: Vec::new(),
        sandbox: true,
        require_sandbox: false,
    };
    let num = |name: &str, v: String| -> Result<u64, String> {
        v.parse()
            .map_err(|_| format!("{name}: `{v}` is not a whole number"))
    };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut val = |name: &str| {
            it.next()
                .cloned()
                .ok_or_else(|| format!("{name} needs a value"))
        };
        match a.as_str() {
            "--input" => o.input = Some(val("--input")?),
            "--hole" => {
                let h = val("--hole")?;
                let (k, v) = h
                    .split_once('=')
                    .filter(|(k, _)| k.contains('#'))
                    .ok_or_else(|| format!("--hole takes unit#hole=VALUE, got `{h}`"))?;
                let v = match serde_json::from_str::<serde_json::Value>(v) {
                    Ok(j) => from_json(&j)?,
                    Err(_) => Value::Str(v.to_string()),
                };
                o.holes.insert(k.to_string(), v);
            }
            "--host-cmd" => o.host_cmd = Some(val("--host-cmd")?),
            "--no-builtins" => o.builtins = false,
            "--budget-usd" => {
                let v = val("--budget-usd")?;
                o.budget = Some(
                    v.parse()
                        .ok()
                        .filter(|x: &f64| *x >= 0.0)
                        .ok_or_else(|| format!("--budget-usd: `{v}` is not a number >= 0"))?,
                )
            }
            "--timeout-ms" => {
                let v = val("--timeout-ms")?;
                o.timeout_ms = Some(
                    v.parse()
                        .map_err(|_| format!("--timeout-ms: `{v}` is not a whole number"))?,
                )
            }
            "--cases" => {
                let v = val("--cases")?;
                o.cases = Some(
                    v.parse()
                        .map_err(|_| format!("--cases: `{v}` is not a whole number"))?,
                )
            }
            "--seed" => {
                let v = val("--seed")?;
                o.seed = Some(
                    v.parse()
                        .map_err(|_| format!("--seed: `{v}` is not a whole number"))?,
                )
            }
            "--trace" => o.trace = true,
            "--host-timeout-ms" => o.host_timeout_ms = num(a, val(a)?)?,
            "--host-memory-mb" => o.host_memory_mb = num(a, val(a)?)?,
            "--host-cpu-secs" => o.host_cpu_secs = num(a, val(a)?)?,
            "--allow-read" => o.allow_read.push(val(a)?),
            "--allow-write" => o.allow_write.push(val(a)?),
            "--no-sandbox" => o.sandbox = false,
            "--require-sandbox" => o.require_sandbox = true,
            s if s.starts_with("--") => return Err(format!("unknown option `{s}`\n\n{USAGE}")),
            _ => o.pos.push(a.clone()),
        }
    }
    Ok(o)
}

fn policy(dir: &Path, p: &Project, o: &RunOpts) -> Policy {
    let mut pol = process_policy(dir, &p.hosts, o.builtins);
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    pol.read.extend(sandbox::resolve(&cwd, &o.allow_read));
    pol.write.extend(sandbox::resolve(&cwd, &o.allow_write));
    let on = |n: u64| (n > 0).then_some(n);
    pol.call_timeout = on(o.host_timeout_ms).map(Duration::from_millis);
    pol.memory_bytes = on(o.host_memory_mb).map(|m| m * 1024 * 1024);
    pol.cpu_secs = on(o.host_cpu_secs);
    pol.sandbox = o.sandbox;
    pol
}

fn registry(dir: &Path, p: &Project, o: &RunOpts) -> Result<Registry, String> {
    let mut r = Registry::new().with_project_fixtures(dir, &p.hosts)?;
    r.use_builtins = o.builtins;
    if let Some(cmd) = &o.host_cmd {
        let pol = policy(dir, p, o);
        let missing = sandbox::probe(&pol).missing(&pol);
        if !missing.is_empty() && o.require_sandbox {
            return Err(format!(
                "--require-sandbox: this machine cannot apply: {}",
                missing.join(", ")
            ));
        }
        let proc = Process::spawn_with(cmd, &pol, &project_dir(dir))?;
        let missing = proc.protections().missing(&pol);
        if !missing.is_empty() {
            if o.require_sandbox {
                return Err(format!(
                    "--require-sandbox: this machine cannot apply: {}",
                    missing.join(", ")
                ));
            }
            eprintln!(
                "warning: the host process runs without: {} (see `graft sandbox`)",
                missing.join(", ")
            );
        }
        r.process = Some(proc);
    }
    Ok(r)
}

fn sandbox_cmd(args: &[String]) -> Result<ExitCode, String> {
    let o = parse_opts(args)?;
    let [dir] = o.pos.as_slice() else {
        return Err(USAGE.into());
    };
    let dir = Path::new(dir);
    let p = load_for_run(dir)?;
    let pol = policy(dir, &p, &o);
    let got = sandbox::probe(&pol);
    let yn = |b: bool| if b { "yes" } else { "NO" };
    let lim = |v: Option<u64>, unit: &str| match v {
        Some(n) => format!("{n} {unit}"),
        None => "off".into(),
    };
    println!("platform:      {}", std::env::consts::OS);
    println!(
        "call timeout:  {} (enforced: {})",
        lim(pol.call_timeout.map(|d| d.as_millis() as u64), "ms"),
        yn(got.timeout || pol.call_timeout.is_none())
    );
    println!(
        "memory:        {} (enforced: {})",
        lim(pol.memory_bytes.map(|b| b / 1024 / 1024), "MiB"),
        yn(got.memory || pol.memory_bytes.is_none())
    );
    println!(
        "cpu time:      {} (enforced: {})",
        lim(pol.cpu_secs, "s"),
        yn(got.cpu || pol.cpu_secs.is_none())
    );
    println!(
        "network:       {} (enforced: {})",
        if pol.net {
            "allowed (declared)"
        } else {
            "blocked"
        },
        yn(got.net || !pol.sandbox)
    );
    println!(
        "file reads:    system, {} and {} declared (enforced: {})",
        project_dir(dir).display(),
        pol.read.len(),
        yn(got.read || !pol.sandbox)
    );
    for r in &pol.read {
        println!("               {}", r.display());
    }
    println!(
        "file writes:   {} declared (enforced: {})",
        pol.write.len(),
        yn(got.write || !pol.sandbox)
    );
    for w in &pol.write {
        println!("               {}", w.display());
    }
    if !pol.sandbox {
        println!("sandbox:       off (--no-sandbox)");
    }
    let missing = got.missing(&pol);
    Ok(if missing.is_empty() || !o.require_sandbox {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    })
}

fn load_for_run(dir: &Path) -> Result<Project, String> {
    let p = Project::load(dir);
    if let Some((f, e)) = p.load_errors.first() {
        return Err(format!("{}: {e}", f.display()));
    }
    Ok(p)
}

fn run_cmd(args: &[String]) -> Result<ExitCode, String> {
    let o = parse_opts(args)?;
    let [dir, id] = o.pos.as_slice() else {
        return Err(USAGE.into());
    };
    let dir = Path::new(dir);
    let p = load_for_run(dir)?;
    let raw = match o.input.as_deref() {
        None => "{}".to_string(),
        Some(s) if s.starts_with('@') => read(Path::new(&s[1..]))?,
        Some(s) => s.to_string(),
    };
    let j: serde_json::Value =
        serde_json::from_str(&raw).map_err(|e| format!("--input is not JSON: {e}"))?;
    let Value::Map(input) = from_json(&j)? else {
        return Err("--input must be a JSON object of the unit's inputs".into());
    };
    let mut host = registry(dir, &p, &o)?;
    let deadline = o
        .timeout_ms
        .map(|ms| Instant::now() + Duration::from_millis(ms));
    if let Some(proc) = host.process.as_mut() {
        proc.set_deadline(deadline);
    }
    let limits = Limits {
        budget_usd: o.budget,
        deadline,
    };
    let r = Runtime::new(&p, &mut host)
        .limits(limits)
        .holes(o.holes.clone())
        .run(id, &input);
    match r {
        Ok(out) => {
            if o.trace {
                for c in &out.calls {
                    eprintln!(
                        "call {} in {} args {} -> {} (${})",
                        c.name,
                        c.at,
                        to_json(&Value::Map(c.args.clone())),
                        to_json(&c.out),
                        c.usd
                    );
                }
                eprintln!("spent ${}", out.spent_usd);
            }
            println!(
                "{}",
                serde_json::to_string_pretty(&to_json(&Value::Map(out.outputs)))
                    .map_err(|e| e.to_string())?
            );
            Ok(ExitCode::SUCCESS)
        }
        Err(e) => {
            eprintln!("error: {e}");
            Ok(ExitCode::from(1))
        }
    }
}

fn test_cmd(args: &[String]) -> Result<ExitCode, String> {
    let o = parse_opts(args)?;
    let (dir, unit) = match o.pos.as_slice() {
        [d] => (d, None),
        [d, u] => (d, Some(u.as_str())),
        _ => return Err(USAGE.into()),
    };
    let dir = Path::new(dir);
    let p = load_for_run(dir)?;
    if let Some(u) = unit {
        if p.unit(u).is_none() {
            return Err(format!("no unit `{u}`"));
        }
    }
    let mut host = registry(dir, &p, &o)?;
    let mut opts = verify::Options {
        fixed_holes: o.holes.clone(),
        budget_usd: o.budget,
        ..verify::Options::default()
    };
    if let Some(c) = o.cases {
        opts.cases = c;
    }
    if let Some(s) = o.seed {
        opts.seed = s;
    }
    if o.timeout_ms.is_some() {
        opts.timeout_ms = o.timeout_ms;
    }
    let results = verify::test(&p, &mut host, unit, &opts);
    let (mut pass, mut fail, mut skip) = (0, 0, 0);
    for r in &results {
        println!("{r}");
        match r.status {
            Status::Pass => pass += 1,
            Status::Fail(_) => fail += 1,
            Status::Skip(_) => skip += 1,
        }
    }
    println!("\n{pass} passed, {fail} failed, {skip} skipped");
    Ok(if fail > 0 {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    })
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result: Result<ExitCode, String> = match args.first().map(String::as_str) {
        Some("fmt") => fmt(&args[1..]),
        Some("run") => run_cmd(&args[1..]),
        Some("test") => test_cmd(&args[1..]),
        Some("sandbox") => sandbox_cmd(&args[1..]),
        Some("-V" | "--version") => {
            println!("graft {}", env!("CARGO_PKG_VERSION"));
            Ok(ExitCode::SUCCESS)
        }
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
