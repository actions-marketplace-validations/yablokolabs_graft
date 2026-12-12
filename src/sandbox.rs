//! Limits and a sandbox for process hosts.
//!
//! A process host is any program Graft starts to answer host calls. It is
//! code Graft did not write, so Graft limits what it can do:
//!
//! | protection        | Linux                    | macOS                        | Windows             |
//! |-------------------|--------------------------|------------------------------|---------------------|
//! | per-call timeout  | yes, kills the group     | yes, kills the group         | yes, kills the job  |
//! | memory limit      | yes (`RLIMIT_AS`)        | no (the kernel ignores it)   | yes (job object)    |
//! | CPU time limit    | yes (`RLIMIT_CPU`)       | yes (`RLIMIT_CPU`)           | yes (job object)    |
//! | network           | blocked unless declared (seccomp) | blocked unless declared (`sandbox-exec`) | not blocked |
//! | file reads        | system dirs, project, declared paths (Landlock) | home and temp dirs blocked except project and declared paths (`sandbox-exec`) | not blocked |
//! | file writes       | declared paths only (Landlock) | declared paths only (`sandbox-exec`) | not blocked |
//!
//! What the process may touch comes from the effects declared in
//! `host.yaml`: a process host gets network access only if some function it
//! may serve declares `net: true`, and file access only to the paths listed
//! under `read` and `write`, resolved against the project directory.
//!
//! Every protection that could not be applied on this machine is reported in
//! [`Protections::missing`], so callers can warn or refuse to start.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

/// What a process host may touch, and how much it may use.
#[derive(Debug, Clone)]
pub struct Policy {
    /// allow network access
    pub net: bool,
    /// files or directories the host may read (directories include everything beneath)
    pub read: Vec<PathBuf>,
    /// files or directories the host may write; it may also read them
    pub write: Vec<PathBuf>,
    /// address-space limit in bytes; `None` means no limit
    pub memory_bytes: Option<u64>,
    /// CPU time limit in seconds; `None` means no limit
    pub cpu_secs: Option<u64>,
    /// longest a single call may take before the process is stopped
    pub call_timeout: Option<Duration>,
    /// apply the network and file sandbox (limits apply either way)
    pub sandbox: bool,
}

/// Defaults: 2 GiB of address space, 60 s of CPU, 30 s per call, no
/// network, no file access beyond the system and the project.
pub const DEFAULT_MEMORY_MB: u64 = 2048;
pub const DEFAULT_CPU_SECS: u64 = 60;
pub const DEFAULT_CALL_TIMEOUT_MS: u64 = 30_000;

impl Default for Policy {
    fn default() -> Policy {
        Policy {
            net: false,
            read: vec![],
            write: vec![],
            memory_bytes: Some(DEFAULT_MEMORY_MB * 1024 * 1024),
            cpu_secs: Some(DEFAULT_CPU_SECS),
            call_timeout: Some(Duration::from_millis(DEFAULT_CALL_TIMEOUT_MS)),
            sandbox: true,
        }
    }
}

/// Which protections are in force for a process host.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Protections {
    pub timeout: bool,
    pub memory: bool,
    pub cpu: bool,
    /// network blocked (or allowed on purpose because it was declared)
    pub net: bool,
    /// file reads limited to the allowed paths
    pub read: bool,
    /// file writes limited to the declared paths
    pub write: bool,
}

impl Protections {
    /// Names of the protections the policy asked for but this machine could
    /// not apply.
    pub fn missing(&self, p: &Policy) -> Vec<&'static str> {
        let mut m = vec![];
        if p.call_timeout.is_some() && !self.timeout {
            m.push("call timeout");
        }
        if p.memory_bytes.is_some() && !self.memory {
            m.push("memory limit");
        }
        if p.cpu_secs.is_some() && !self.cpu {
            m.push("CPU limit");
        }
        if p.sandbox && !self.net {
            m.push("network sandbox");
        }
        if p.sandbox && !self.read {
            m.push("file read sandbox");
        }
        if p.sandbox && !self.write {
            m.push("file write sandbox");
        }
        m
    }
}

/// Resolve each path against `base`, make it absolute and follow symlinks
/// where the path exists.
pub fn resolve(base: &Path, paths: &[String]) -> Vec<PathBuf> {
    paths
        .iter()
        .map(|p| {
            let p = Path::new(p);
            let abs = if p.is_absolute() {
                p.to_path_buf()
            } else {
                base.join(p)
            };
            abs.canonicalize().unwrap_or(abs)
        })
        .collect()
}

/// What this machine can apply for `p`, without starting anything.
pub fn probe(p: &Policy) -> Protections {
    imp::probe(p)
}

/// Build the command that runs `cmd` through the system shell under `p`.
/// `project` is the project directory, which the host may read.
pub(crate) fn command(cmd: &str, p: &Policy, project: &Path) -> (Command, Protections, Guard) {
    imp::command(cmd, p, project)
}

pub(crate) use imp::Guard;

/// Stop a process host and everything it started.
#[cfg(unix)]
fn kill_tree(child: &mut std::process::Child) {
    // the child leads its own session and process group (setsid in pre_exec)
    if let Ok(pid) = i32::try_from(child.id()) {
        unsafe { libc::kill(-pid, libc::SIGKILL) };
    }
    let _ = child.kill();
}

#[cfg(unix)]
macro_rules! unix_guard_methods {
    () => {
        /// Called right after spawn. Unix applies its limits before exec.
        pub fn attach(&mut self, _child: &std::process::Child, _p: &Policy) {}
        /// Stop the host and everything it started.
        pub fn kill(&mut self, child: &mut std::process::Child) {
            super::kill_tree(child)
        }
    };
}

// ---------------------------------------------------------------- Linux

#[cfg(target_os = "linux")]
mod imp {
    use super::{Policy, Protections};
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::process::CommandExt;
    use std::path::Path;
    use std::process::Command;

    const SYS_LANDLOCK_CREATE_RULESET: libc::c_long = 444;
    const SYS_LANDLOCK_ADD_RULE: libc::c_long = 445;
    const SYS_LANDLOCK_RESTRICT_SELF: libc::c_long = 446;
    const LANDLOCK_CREATE_RULESET_VERSION: u32 = 1;
    const LANDLOCK_RULE_PATH_BENEATH: libc::c_int = 1;

    const FS_EXECUTE: u64 = 1 << 0;
    const FS_WRITE_FILE: u64 = 1 << 1;
    const FS_READ_FILE: u64 = 1 << 2;
    const FS_READ_DIR: u64 = 1 << 3;
    const FS_REMOVE_DIR: u64 = 1 << 4;
    const FS_REMOVE_FILE: u64 = 1 << 5;
    const FS_MAKE_CHAR: u64 = 1 << 6;
    const FS_MAKE_DIR: u64 = 1 << 7;
    const FS_MAKE_REG: u64 = 1 << 8;
    const FS_MAKE_SOCK: u64 = 1 << 9;
    const FS_MAKE_FIFO: u64 = 1 << 10;
    const FS_MAKE_BLOCK: u64 = 1 << 11;
    const FS_MAKE_SYM: u64 = 1 << 12;
    const FS_REFER: u64 = 1 << 13;
    const FS_TRUNCATE: u64 = 1 << 14;
    const NET_BIND_TCP: u64 = 1 << 0;
    const NET_CONNECT_TCP: u64 = 1 << 1;
    const SCOPE_ABSTRACT_UNIX_SOCKET: u64 = 1 << 0;

    /// Bits that make sense on a file rather than a directory.
    const FILE_BITS: u64 = FS_EXECUTE | FS_WRITE_FILE | FS_READ_FILE | FS_TRUNCATE;

    #[repr(C)]
    struct RulesetAttr {
        handled_access_fs: u64,
        handled_access_net: u64,
        scoped: u64,
    }

    #[repr(C, packed)]
    struct PathBeneathAttr {
        allowed_access: u64,
        parent_fd: libc::c_int,
    }

    /// The process-wide state a sandboxed child keeps after fork: the
    /// prepared Landlock ruleset and seccomp program, set up before fork so
    /// nothing allocates in the child.
    pub struct Guard {
        ruleset: Option<libc::c_int>,
    }

    impl Guard {
        unix_guard_methods!();
    }

    impl Drop for Guard {
        fn drop(&mut self) {
            if let Some(fd) = self.ruleset.take() {
                unsafe { libc::close(fd) };
            }
        }
    }

    fn landlock_abi() -> i64 {
        let r = unsafe {
            libc::syscall(
                SYS_LANDLOCK_CREATE_RULESET,
                std::ptr::null::<RulesetAttr>(),
                0usize,
                LANDLOCK_CREATE_RULESET_VERSION,
            )
        };
        if r < 0 {
            0
        } else {
            r
        }
    }

    fn seccomp_nr() -> Option<(u32, u32)> {
        // (audit arch, socket syscall number)
        if cfg!(target_arch = "x86_64") {
            Some((0xC000_003E, 41))
        } else if cfg!(target_arch = "aarch64") {
            Some((0xC000_00B7, 198))
        } else {
            None
        }
    }

    fn seccomp_available() -> bool {
        seccomp_nr().is_some() && unsafe { libc::prctl(libc::PR_GET_SECCOMP, 0, 0, 0, 0) } >= 0
    }

    /// A classic BPF program that refuses `socket()` for every address
    /// family except Unix and netlink, and refuses `io_uring_setup`.
    fn net_filter(arch: u32, sys_socket: u32) -> Vec<libc::sock_filter> {
        const LD_W_ABS: u16 = 0x20;
        const JEQ: u16 = 0x15;
        const JGE: u16 = 0x35;
        const RET: u16 = 0x06;
        const ALLOW: u32 = 0x7fff_0000;
        const KILL: u32 = 0x8000_0000;
        const ERRNO_EACCES: u32 = 0x0005_0000 | libc::EACCES as u32;
        const SYS_IO_URING_SETUP: u32 = 425;
        let s = |code, jt, jf, k| libc::sock_filter { code, jt, jf, k };
        vec![
            s(LD_W_ABS, 0, 0, 4),                  // 0 arch
            s(JEQ, 0, 10, arch),                   // 1 wrong arch -> 12
            s(LD_W_ABS, 0, 0, 0),                  // 2 nr
            s(JGE, 8, 0, 0x4000_0000),             // 3 x32 -> 12
            s(JEQ, 2, 0, sys_socket),              // 4 socket -> 7
            s(JEQ, 4, 0, SYS_IO_URING_SETUP),      // 5 io_uring -> 10
            s(RET, 0, 0, ALLOW),                   // 6
            s(LD_W_ABS, 0, 0, 16),                 // 7 args[0], the family
            s(JEQ, 2, 0, libc::AF_UNIX as u32),    // 8 -> 11
            s(JEQ, 1, 0, libc::AF_NETLINK as u32), // 9 -> 11
            s(RET, 0, 0, ERRNO_EACCES),            // 10
            s(RET, 0, 0, ALLOW),                   // 11
            s(RET, 0, 0, KILL),                    // 12
        ]
    }

    fn add_rule(ruleset: libc::c_int, path: &Path, access: u64) -> bool {
        let Ok(c) = CString::new(path.as_os_str().as_bytes()) else {
            return false;
        };
        let fd = unsafe { libc::open(c.as_ptr(), libc::O_PATH | libc::O_CLOEXEC) };
        if fd < 0 {
            return false;
        }
        let access = if path.is_dir() {
            access
        } else {
            access & FILE_BITS
        };
        let attr = PathBeneathAttr {
            allowed_access: access,
            parent_fd: fd,
        };
        let r = unsafe {
            libc::syscall(
                SYS_LANDLOCK_ADD_RULE,
                ruleset,
                LANDLOCK_RULE_PATH_BENEATH,
                &attr as *const PathBeneathAttr,
                0u32,
            )
        };
        unsafe { libc::close(fd) };
        r == 0
    }

    /// Directories every program needs to read in order to start.
    const SYSTEM_READ: &[&str] = &[
        "/bin", "/sbin", "/usr", "/lib", "/lib32", "/lib64", "/libx32", "/etc", "/opt", "/nix",
        "/snap",
    ];
    const DEV_RW: &[&str] = &["/dev/null", "/dev/zero", "/dev/full"];
    const DEV_R: &[&str] = &["/dev/urandom", "/dev/random"];

    fn build_ruleset(p: &Policy, project: &Path, abi: i64) -> Option<libc::c_int> {
        let mut handled = FS_EXECUTE
            | FS_WRITE_FILE
            | FS_READ_FILE
            | FS_READ_DIR
            | FS_REMOVE_DIR
            | FS_REMOVE_FILE
            | FS_MAKE_CHAR
            | FS_MAKE_DIR
            | FS_MAKE_REG
            | FS_MAKE_SOCK
            | FS_MAKE_FIFO
            | FS_MAKE_BLOCK
            | FS_MAKE_SYM;
        if abi >= 2 {
            handled |= FS_REFER;
        }
        if abi >= 3 {
            handled |= FS_TRUNCATE;
        }
        let attr = RulesetAttr {
            handled_access_fs: handled,
            handled_access_net: if abi >= 4 && !p.net {
                NET_BIND_TCP | NET_CONNECT_TCP
            } else {
                0
            },
            scoped: if abi >= 6 && !p.net {
                SCOPE_ABSTRACT_UNIX_SOCKET
            } else {
                0
            },
        };
        let size = if abi >= 6 {
            24
        } else if abi >= 4 {
            16
        } else {
            8
        };
        let fd = unsafe {
            libc::syscall(
                SYS_LANDLOCK_CREATE_RULESET,
                &attr as *const RulesetAttr,
                size as usize,
                0u32,
            )
        };
        if fd < 0 {
            return None;
        }
        let fd = fd as libc::c_int;
        let read = FS_EXECUTE | FS_READ_FILE | FS_READ_DIR;
        let write = read
            | FS_WRITE_FILE
            | FS_REMOVE_DIR
            | FS_REMOVE_FILE
            | FS_MAKE_DIR
            | FS_MAKE_REG
            | FS_MAKE_SYM
            | FS_MAKE_FIFO
            | FS_MAKE_SOCK
            | (handled & (FS_REFER | FS_TRUNCATE));
        for d in SYSTEM_READ {
            add_rule(fd, Path::new(d), read);
        }
        for d in DEV_R {
            add_rule(fd, Path::new(d), FS_READ_FILE);
        }
        for d in DEV_RW {
            add_rule(
                fd,
                Path::new(d),
                FS_READ_FILE | FS_WRITE_FILE | (handled & FS_TRUNCATE),
            );
        }
        add_rule(fd, project, read);
        for r in &p.read {
            add_rule(fd, r, read);
        }
        for w in &p.write {
            add_rule(fd, w, write);
        }
        Some(fd)
    }

    pub fn probe(p: &Policy) -> Protections {
        let abi = landlock_abi();
        Protections {
            timeout: p.call_timeout.is_some(),
            memory: p.memory_bytes.is_some(),
            cpu: p.cpu_secs.is_some(),
            net: p.sandbox && (p.net || seccomp_available()),
            read: p.sandbox && abi >= 1,
            write: p.sandbox && abi >= 1,
        }
    }

    pub fn command(cmd: &str, p: &Policy, project: &Path) -> (Command, Protections, Guard) {
        let mut prot = probe(p);
        let ruleset = if p.sandbox && prot.read {
            build_ruleset(p, project, landlock_abi())
        } else {
            None
        };
        if ruleset.is_none() {
            prot.read = false;
            prot.write = false;
        }
        let filter = match (p.sandbox && !p.net && prot.net, seccomp_nr()) {
            (true, Some((arch, sock))) => Some(net_filter(arch, sock)),
            _ => None,
        };
        let mem = p.memory_bytes;
        let cpu = p.cpu_secs;
        let mut c = Command::new("sh");
        c.args(["-c", cmd]);
        let rs = ruleset;
        unsafe {
            c.pre_exec(move || {
                // a new session, so a timeout can stop the shell and everything it started
                if libc::setsid() < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                if let Some(b) = mem {
                    let l = libc::rlimit {
                        rlim_cur: b as libc::rlim_t,
                        rlim_max: b as libc::rlim_t,
                    };
                    if libc::setrlimit(libc::RLIMIT_AS, &l) != 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                }
                if let Some(s) = cpu {
                    // soft limit sends SIGXCPU, hard limit one second later sends SIGKILL
                    let l = libc::rlimit {
                        rlim_cur: s as libc::rlim_t,
                        rlim_max: (s + 1) as libc::rlim_t,
                    };
                    if libc::setrlimit(libc::RLIMIT_CPU, &l) != 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                }
                if (rs.is_some() || filter.is_some())
                    && libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0
                {
                    return Err(std::io::Error::last_os_error());
                }
                if let Some(fd) = rs {
                    if libc::syscall(SYS_LANDLOCK_RESTRICT_SELF, fd, 0u32) != 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                }
                if let Some(f) = &filter {
                    let prog = libc::sock_fprog {
                        len: f.len() as libc::c_ushort,
                        filter: f.as_ptr() as *mut libc::sock_filter,
                    };
                    if libc::prctl(
                        libc::PR_SET_SECCOMP,
                        libc::SECCOMP_MODE_FILTER as libc::c_ulong,
                        &prog as *const libc::sock_fprog as libc::c_ulong,
                        0,
                        0,
                    ) != 0
                    {
                        return Err(std::io::Error::last_os_error());
                    }
                }
                Ok(())
            });
        }
        (c, prot, Guard { ruleset })
    }
}

// ---------------------------------------------------------------- macOS

#[cfg(target_os = "macos")]
mod imp {
    use super::{Policy, Protections};
    use std::os::unix::process::CommandExt;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    const SANDBOX_EXEC: &str = "/usr/bin/sandbox-exec";

    pub struct Guard;

    impl Guard {
        unix_guard_methods!();
    }

    fn quote(p: &Path) -> String {
        let s = p.to_string_lossy();
        format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
    }

    fn canon(p: &Path) -> PathBuf {
        p.canonicalize().unwrap_or_else(|_| p.to_path_buf())
    }

    /// A sandbox profile: allow by default, then take away network, writes
    /// outside the declared paths, and reads of home and temp directories
    /// outside the project and the declared paths. Later rules win.
    fn profile(p: &Policy, project: &Path) -> String {
        let mut s = String::from("(version 1)\n(allow default)\n");
        if !p.net {
            s.push_str("(deny network-outbound (remote ip))\n");
            s.push_str("(deny network-inbound (local ip))\n");
            s.push_str("(deny network-bind (local ip))\n");
        }
        s.push_str("(deny file-write*)\n");
        s.push_str("(allow file-write* (literal \"/dev/null\") (literal \"/dev/zero\") (literal \"/dev/dtracehelper\") (literal \"/dev/tty\"))\n");
        let mut private = vec![
            PathBuf::from("/Users"),
            PathBuf::from("/Volumes"),
            PathBuf::from("/private/tmp"),
            PathBuf::from("/private/var/folders"),
            PathBuf::from("/private/var/root"),
        ];
        if let Some(h) = std::env::var_os("HOME") {
            private.push(canon(Path::new(&h)));
        }
        for d in &private {
            s.push_str(&format!("(deny file-read-data (subpath {}))\n", quote(d)));
        }
        s.push_str(&format!(
            "(allow file-read-data (subpath {}))\n",
            quote(&canon(project))
        ));
        for r in &p.read {
            s.push_str(&format!(
                "(allow file-read-data (subpath {}))\n",
                quote(&canon(r))
            ));
        }
        for w in &p.write {
            let w = canon(w);
            s.push_str(&format!("(allow file-read-data (subpath {}))\n", quote(&w)));
            s.push_str(&format!("(allow file-write* (subpath {}))\n", quote(&w)));
        }
        s
    }

    pub fn probe(p: &Policy) -> Protections {
        let sb = p.sandbox && Path::new(SANDBOX_EXEC).exists();
        Protections {
            timeout: p.call_timeout.is_some(),
            // macOS accepts RLIMIT_AS but does not enforce it
            memory: false,
            cpu: p.cpu_secs.is_some(),
            net: sb,
            read: sb,
            write: sb,
        }
    }

    pub fn command(cmd: &str, p: &Policy, project: &Path) -> (Command, Protections, Guard) {
        let prot = probe(p);
        let mut c = if prot.net {
            let mut c = Command::new(SANDBOX_EXEC);
            c.args(["-p", &profile(p, project), "/bin/sh", "-c", cmd]);
            c
        } else {
            let mut c = Command::new("sh");
            c.args(["-c", cmd]);
            c
        };
        let cpu = p.cpu_secs;
        unsafe {
            c.pre_exec(move || {
                if libc::setsid() < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                if let Some(s) = cpu {
                    let l = libc::rlimit {
                        rlim_cur: s as libc::rlim_t,
                        rlim_max: (s + 1) as libc::rlim_t,
                    };
                    if libc::setrlimit(libc::RLIMIT_CPU, &l) != 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                }
                Ok(())
            });
        }
        (c, prot, Guard)
    }
}

// ---------------------------------------------------------------- Windows

#[cfg(windows)]
mod imp {
    use super::{Policy, Protections};
    use std::path::Path;
    use std::process::Command;

    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, TerminateJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_JOB_TIME, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOB_OBJECT_LIMIT_PROCESS_MEMORY,
    };

    /// The job object the host runs in. Closing it stops every process in it.
    pub struct Guard {
        job: Option<HANDLE>,
    }

    // the handle is only used from the thread that owns the Process
    unsafe impl Send for Guard {}

    impl Guard {
        /// Put the child in a job with the memory and CPU limits. Processes
        /// the child starts before this call are not in the job.
        pub fn attach(&mut self, child: &std::process::Child, p: &Policy) {
            use std::os::windows::io::AsRawHandle;
            unsafe {
                let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                if job.is_null() {
                    return;
                }
                let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
                let mut flags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                if let Some(b) = p.memory_bytes {
                    flags |= JOB_OBJECT_LIMIT_PROCESS_MEMORY;
                    info.ProcessMemoryLimit = b as usize;
                }
                if let Some(s) = p.cpu_secs {
                    flags |= JOB_OBJECT_LIMIT_JOB_TIME;
                    // 100-nanosecond units
                    info.BasicLimitInformation.PerJobUserTimeLimit = (s as i64) * 10_000_000;
                }
                info.BasicLimitInformation.LimitFlags = flags;
                let ok = SetInformationJobObject(
                    job,
                    JobObjectExtendedLimitInformation,
                    &info as *const _ as *const core::ffi::c_void,
                    std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                ) != 0
                    && AssignProcessToJobObject(job, child.as_raw_handle() as HANDLE) != 0;
                if ok {
                    self.job = Some(job);
                } else {
                    CloseHandle(job);
                }
            }
        }

        /// Stop the host and everything in its job.
        pub fn kill(&mut self, child: &mut std::process::Child) {
            if let Some(job) = self.job {
                unsafe { TerminateJobObject(job, 1) };
            }
            // anything the host started before it joined the job is outside
            // it, so also stop the process tree by parent id
            let _ = std::process::Command::new("taskkill")
                .args(["/T", "/F", "/PID", &child.id().to_string()])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
            let _ = child.kill();
        }

        pub fn attached(&self) -> bool {
            self.job.is_some()
        }
    }

    impl Drop for Guard {
        fn drop(&mut self) {
            if let Some(job) = self.job.take() {
                unsafe { CloseHandle(job) };
            }
        }
    }

    pub fn probe(p: &Policy) -> Protections {
        Protections {
            timeout: p.call_timeout.is_some(),
            memory: p.memory_bytes.is_some(),
            cpu: p.cpu_secs.is_some(),
            net: false,
            read: false,
            write: false,
        }
    }

    pub fn command(cmd: &str, p: &Policy, _project: &Path) -> (Command, Protections, Guard) {
        use std::os::windows::process::CommandExt;
        let mut c = Command::new("cmd");
        // pass the command line through untouched: Rust's own quoting turns
        // `"` into `\"`, which cmd.exe does not understand
        c.arg("/C").raw_arg(cmd);
        (c, probe(p), Guard { job: None })
    }
}

// ---------------------------------------------------------------- other

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
mod imp {
    use super::{Policy, Protections};
    use std::path::Path;
    use std::process::Command;

    pub struct Guard;

    impl Guard {
        unix_guard_methods!();
    }

    pub fn probe(p: &Policy) -> Protections {
        Protections {
            timeout: p.call_timeout.is_some(),
            ..Protections::default()
        }
    }

    pub fn command(cmd: &str, p: &Policy, _project: &Path) -> (Command, Protections, Guard) {
        let mut c = Command::new("sh");
        c.args(["-c", cmd]);
        (c, probe(p), Guard)
    }
}
