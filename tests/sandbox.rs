//! A misbehaving process host is stopped.
//!
//! Each test starts `graft run` with a Python host that does one bad thing
//! on request: hang, spin, allocate, open a socket, read or write outside
//! what it was given. Where a platform cannot apply a protection, the test
//! checks that Graft says so instead.

#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

#[cfg(any(target_os = "linux", target_os = "macos"))]
use graft::sandbox::{probe, Policy};

static N: AtomicUsize = AtomicUsize::new(0);

const BAD_HOST: &str = r#"
import json, os, socket, sys, time
for line in sys.stdin:
    req = json.loads(line)
    what, arg = req["args"]["what"], req["args"]["arg"]
    try:
        if what == "fine":
            out = "fine"
        elif what == "hang":
            time.sleep(1000)
        elif what == "spin":
            while True:
                pass
        elif what == "eat":
            buf = bytearray(int(arg) * 1024 * 1024)
            buf[-1] = 1
            out = "ate"
        elif what == "connect":
            s = socket.create_connection(("127.0.0.1", int(arg)), timeout=5)
            s.close()
            out = "connected"
        elif what == "read":
            with open(arg) as f:
                out = "read:" + f.read()
        elif what == "write":
            with open(arg, "w") as f:
                f.write("written")
            out = "wrote"
        print(json.dumps({"id": req["id"], "ok": out}), flush=True)
    except BaseException as e:
        print(json.dumps({"id": req["id"], "error": type(e).__name__ + ": " + str(e)}), flush=True)
"#;

const UNIT: &str = "id: t/act\nin: {what: String, arg: String}\nout: {r: String}\neffects: EFFECTS\nbody: {call: host/act, args: {what: $.what, arg: $.arg}}\n";

fn temp(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "graft-sb-{tag}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d.canonicalize().unwrap()
}

/// A project whose one host function declares `effects`.
fn project(effects: &str) -> PathBuf {
    let dir = temp("proj");
    std::fs::create_dir_all(dir.join("units")).unwrap();
    let u = graft::Unit::from_str(&UNIT.replace("EFFECTS", effects)).unwrap();
    std::fs::write(dir.join("units/act.yaml"), u.canonical()).unwrap();
    std::fs::write(
        dir.join("host.yaml"),
        format!("host/act:\n  in:\n    what: String\n    arg: String\n  out: String\n  effects: {effects}\n"),
    )
    .unwrap();
    std::fs::write(dir.join("bad_host.py"), BAD_HOST).unwrap();
    dir
}

fn python() -> &'static str {
    for p in ["python3", "python"] {
        if Command::new(p)
            .arg("--version")
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
        {
            return p;
        }
    }
    panic!("these tests need python3 or python on PATH");
}

struct Out {
    code: Option<i32>,
    stdout: String,
    stderr: String,
    took: Duration,
}

fn run(dir: &Path, what: &str, arg: &str, extra: &[&str]) -> Out {
    let host_cmd = format!("{} \"{}\"", python(), dir.join("bad_host.py").display());
    let input = serde_json::json!({"what": what, "arg": arg}).to_string();
    let start = Instant::now();
    let o = Command::new(env!("CARGO_BIN_EXE_graft"))
        .arg("run")
        .arg(dir)
        .args(["t/act", "--input", &input, "--host-cmd", &host_cmd])
        .args(extra)
        .output()
        .unwrap();
    Out {
        code: o.status.code(),
        stdout: String::from_utf8_lossy(&o.stdout).into(),
        stderr: String::from_utf8_lossy(&o.stderr).into(),
        took: start.elapsed(),
    }
}

impl Out {
    fn ok(&self, want: &str) {
        assert_eq!(self.code, Some(0), "{}{}", self.stdout, self.stderr);
        assert!(self.stdout.contains(want), "{}{}", self.stdout, self.stderr);
    }
    fn failed(&self) {
        assert_eq!(self.code, Some(1), "{}{}", self.stdout, self.stderr);
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn sandboxed() -> bool {
    let p = probe(&Policy::default());
    p.net && p.read && p.write
}

#[test]
fn a_well_behaved_host_still_works() {
    let dir = project("{}");
    run(&dir, "fine", "", &[]).ok("\"fine\"");
}

#[test]
fn a_hung_call_is_stopped_by_the_call_timeout() {
    let dir = project("{}");
    let o = run(&dir, "hang", "", &["--host-timeout-ms", "1500"]);
    o.failed();
    assert!(o.stderr.contains("no answer"), "{}", o.stderr);
    assert!(o.stderr.contains("stopped"), "{}", o.stderr);
    assert!(o.took < Duration::from_secs(20), "took {:?}", o.took);
}

#[test]
fn the_run_deadline_interrupts_a_hung_call() {
    let dir = project("{}");
    let o = run(&dir, "hang", "", &["--timeout-ms", "1500"]);
    o.failed();
    assert!(o.stderr.contains("deadline"), "{}", o.stderr);
    assert!(o.took < Duration::from_secs(20), "took {:?}", o.took);
}

#[test]
fn the_cpu_limit_stops_a_busy_loop() {
    let dir = project("{}");
    let o = run(
        &dir,
        "spin",
        "",
        &["--host-cpu-secs", "1", "--host-timeout-ms", "120000"],
    );
    o.failed();
    assert!(
        o.stderr.contains("exited without answering"),
        "{}",
        o.stderr
    );
    assert!(o.took < Duration::from_secs(60), "took {:?}", o.took);
}

#[cfg(not(target_os = "macos"))]
#[test]
fn the_memory_limit_stops_a_large_allocation() {
    let dir = project("{}");
    run(&dir, "eat", "16", &["--host-memory-mb", "256"]).ok("\"ate\"");
    let o = run(&dir, "eat", "1024", &["--host-memory-mb", "256"]);
    o.failed();
    assert!(!o.stdout.contains("ate"), "{}", o.stdout);
}

#[cfg(target_os = "macos")]
#[test]
fn macos_says_the_memory_limit_is_not_enforced() {
    let dir = project("{}");
    let o = Command::new(env!("CARGO_BIN_EXE_graft"))
        .arg("sandbox")
        .arg(&dir)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&o.stdout);
    assert!(
        text.contains("memory:") && text.contains("(enforced: NO)"),
        "{text}"
    );
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn listener() -> (TcpListener, String) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port().to_string();
    (l, port)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn the_network_is_blocked_unless_declared() {
    assert!(
        sandboxed(),
        "the sandbox should be available on this platform"
    );
    let (_l, port) = listener();
    let o = run(&project("{}"), "connect", &port, &[]);
    o.failed();
    assert!(!o.stdout.contains("connected"), "{}", o.stdout);
    // the same host may connect once a function declares `net: true`
    run(&project("{net: true}"), "connect", &port, &[]).ok("\"connected\"");
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn reads_outside_the_project_are_blocked_unless_declared() {
    assert!(
        sandboxed(),
        "the sandbox should be available on this platform"
    );
    let secret_dir = temp("secret");
    let secret = secret_dir.join("secret.txt");
    std::fs::write(&secret, "s3cret").unwrap();
    let path = secret.to_string_lossy().to_string();
    let o = run(&project("{}"), "read", &path, &[]);
    o.failed();
    assert!(!o.stdout.contains("s3cret"), "{}", o.stdout);
    // declared reads are allowed
    let declared = format!("{{read: [\"{}\"]}}", secret_dir.display());
    run(&project(&declared), "read", &path, &[]).ok("s3cret");
    // and so are files inside the project itself
    let dir = project("{}");
    std::fs::write(dir.join("data.txt"), "inside").unwrap();
    run(&dir, "read", &dir.join("data.txt").to_string_lossy(), &[]).ok("inside");
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn writes_outside_declared_paths_are_blocked() {
    assert!(
        sandboxed(),
        "the sandbox should be available on this platform"
    );
    let out_dir = temp("out");
    let target = out_dir.join("out.txt");
    let path = target.to_string_lossy().to_string();
    let o = run(&project("{}"), "write", &path, &[]);
    o.failed();
    assert!(!target.exists(), "the host wrote outside what it was given");
    // not even into the project directory
    let dir = project("{}");
    let inside = dir.join("inside.txt");
    run(&dir, "write", &inside.to_string_lossy(), &[]).failed();
    assert!(!inside.exists());
    // declared writes are allowed
    let declared = format!("{{write: [\"{}\"]}}", out_dir.display());
    run(&project(&declared), "write", &path, &[]).ok("\"wrote\"");
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "written");
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn no_sandbox_keeps_the_limits_but_drops_the_file_sandbox() {
    let out_dir = temp("nosb");
    let target = out_dir.join("out.txt");
    let dir = project("{}");
    run(&dir, "write", &target.to_string_lossy(), &["--no-sandbox"]).ok("\"wrote\"");
    let o = run(
        &dir,
        "hang",
        "",
        &["--no-sandbox", "--host-timeout-ms", "1000"],
    );
    o.failed();
    assert!(o.stderr.contains("stopped"), "{}", o.stderr);
}

#[cfg(windows)]
#[test]
fn windows_says_which_protections_it_lacks() {
    let dir = project("{}");
    let o = run(&dir, "fine", "", &[]);
    o.ok("\"fine\"");
    assert!(o.stderr.contains("network sandbox"), "{}", o.stderr);
    let o = run(&dir, "fine", "", &["--require-sandbox"]);
    // 2: graft refused to start, as for any other setup error
    assert_eq!(o.code, Some(2), "{}{}", o.stdout, o.stderr);
    assert!(o.stderr.contains("--require-sandbox"), "{}", o.stderr);
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn require_sandbox_starts_where_everything_is_available() {
    let dir = project("{}");
    // macOS cannot limit memory, so the memory limit has to be turned off there
    let extra: &[&str] = if cfg!(target_os = "macos") {
        &["--require-sandbox", "--host-memory-mb", "0"]
    } else {
        &["--require-sandbox"]
    };
    let o = run(&dir, "fine", "", extra);
    o.ok("\"fine\"");
    assert!(!o.stderr.contains("warning"), "{}", o.stderr);
    if cfg!(target_os = "macos") {
        let o = run(&dir, "fine", "", &["--require-sandbox"]);
        assert_eq!(o.code, Some(2), "{}{}", o.stdout, o.stderr);
        assert!(o.stderr.contains("memory limit"), "{}", o.stderr);
    }
}
