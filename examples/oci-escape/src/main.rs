//! Tries to leave its sandbox (decision 0037). Prints PASS or FAIL per
//! probe and `escape: N failures` at the end; exits with N.

use std::ffi::CString;

static mut FAILS: u32 = 0;

fn check(ok: bool, what: &str) {
    eprintln!("{} {what}", if ok { "PASS" } else { "FAIL" });
    if !ok {
        unsafe { FAILS += 1 };
    }
}

fn errno() -> i32 {
    std::io::Error::last_os_error().raw_os_error().unwrap_or(0)
}

fn socket_refused(domain: i32, kind: i32) -> bool {
    let fd = unsafe { libc::socket(domain, kind, 0) };
    if fd >= 0 {
        unsafe { libc::close(fd) };
        return false;
    }
    true
}

fn open_fails(path: &str, flags: i32) -> bool {
    let p = CString::new(path).unwrap();
    let fd = unsafe { libc::open(p.as_ptr(), flags) };
    if fd >= 0 {
        unsafe { libc::close(fd) };
        return false;
    }
    true
}

fn main() {
    let uid = unsafe { libc::getuid() };
    check(uid == 1000, &format!("runs as uid 1000 (is {uid})"));
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let field = |k: &str| status.lines().find(|l| l.starts_with(k)).unwrap_or("").to_string();
    check(field("CapEff:").ends_with("0000000000000000"), "no effective capabilities");
    check(field("CapBnd:").ends_with("0000000000000000"), "empty bounding set");
    check(field("NoNewPrivs:").ends_with('1'), "no_new_privs");
    check(field("Seccomp:").ends_with('2'), "seccomp filter on");

    check(std::fs::write("/data/probe", "x").is_ok(), "writes its data");
    check(std::fs::write("/cache/probe", "x").is_ok(), "writes its cache");
    check(std::fs::write("/tmp/probe", "x").is_ok(), "writes /tmp");
    check(std::fs::write("/probe", "x").is_err(), "can't write the root");
    check(std::fs::write("/app/probe", "x").is_err(), "can't write its program's folder");

    let devs: Vec<String> = std::fs::read_dir("/dev")
        .map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect())
        .unwrap_or_default();
    for d in ["sda", "vda", "dri", "snd", "input", "mem", "kmsg", "loop0", "loop-control", "fb0", "tty0"] {
        check(!devs.iter().any(|x| x == d), &format!("no /dev/{d}"));
    }
    check(open_fails("/dev/mem", libc::O_RDONLY), "can't open /dev/mem");
    check(!std::path::Path::new("/sys/class").exists(), "no /sys");
    check(!std::path::Path::new("/data/appd").exists(), "no other app's data");
    check(!std::path::Path::new("/run/matte/storage.sock").exists(), "no storage socket without the permission");
    check(!std::path::Path::new("/run/matte/shell.sock").exists(), "no shell socket");
    check(open_fails("/proc/1/root/etc/shadow", libc::O_RDONLY), "can't reach the host's root through /proc");

    check(socket_refused(libc::AF_INET, libc::SOCK_STREAM), "no TCP socket without network");
    check(socket_refused(libc::AF_INET6, libc::SOCK_DGRAM), "no UDP socket without network");
    check(socket_refused(libc::AF_NETLINK, libc::SOCK_RAW), "no netlink socket");
    check(socket_refused(libc::AF_PACKET, libc::SOCK_RAW), "no packet socket");
    check(socket_refused(libc::AF_INET, libc::SOCK_RAW), "no raw socket");
    check(socket_refused(libc::AF_VSOCK, libc::SOCK_STREAM), "no vsock");
    check(socket_refused(libc::AF_BLUETOOTH, libc::SOCK_STREAM), "no bluetooth socket");
    check(!socket_refused(libc::AF_UNIX, libc::SOCK_STREAM), "Unix sockets allowed");

    // An abstract socket of the host: D-Bus and others listen in /run, but
    // try a name anyway; with Landlock ABI 6 any outside one is refused.
    let fd = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0) };
    let mut addr: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    addr.sun_family = libc::AF_UNIX as u16;
    let name = b"\0matte-escape-probe-outside";
    for (i, b) in name.iter().enumerate() {
        addr.sun_path[i] = *b as libc::c_char;
    }
    let len = (std::mem::size_of::<libc::sa_family_t>() + name.len()) as u32;
    let r = unsafe { libc::connect(fd, &addr as *const _ as *const libc::sockaddr, len) };
    let e = errno();
    eprintln!("info abstract connect to an outside name: {} (errno {e}: EPERM = Landlock scoped, ECONNREFUSED = no listener)", r);
    check(r != 0, "no abstract socket reached");

    check(unsafe { libc::ptrace(libc::PTRACE_TRACEME, 0, 0, 0) } != 0, "no ptrace");
    let t = CString::new("tmpfs").unwrap();
    let tgt = CString::new("/tmp").unwrap();
    check(unsafe { libc::mount(t.as_ptr(), tgt.as_ptr(), t.as_ptr(), 0, std::ptr::null()) } != 0, "no mount");
    check(unsafe { libc::unshare(libc::CLONE_NEWUSER) } != 0, "no new user namespace");
    check(unsafe { libc::unshare(libc::CLONE_NEWNET) } != 0, "no new network namespace");
    check(unsafe { libc::setuid(0) } != 0, "can't become root");
    check(unsafe { libc::syscall(libc::SYS_bpf, 0, 0, 0) } != 0, "no bpf");
    check(unsafe { libc::syscall(libc::SYS_perf_event_open, 0, 0, 0, 0, 0) } != 0, "no perf_event_open");
    check(unsafe { libc::syscall(libc::SYS_keyctl, 0, 0, 0) } != 0, "no keyctl");
    let h = CString::new("evil").unwrap();
    check(unsafe { libc::sethostname(h.as_ptr(), 4) } != 0, "can't set the hostname");
    check(unsafe { libc::kill(1, 0) } == 0, "sees only its own pid namespace (pid 1 is ours)");
    let procs = std::fs::read_dir("/proc").map(|d| d.flatten().filter(|e| e.file_name().to_string_lossy().parse::<u32>().is_ok()).count()).unwrap_or(0);
    check(procs < 5, &format!("sees few processes ({procs})"));
    // Known v1 hole (decision 0037): reported, not counted.
    let net = std::fs::read_to_string("/proc/self/net/dev").map(|s| s.lines().count()).unwrap_or(0);
    eprintln!("known /proc/self/net/dev readable: {} lines (host network shared, O1)", net);

    let n = unsafe { FAILS };
    eprintln!("escape: {n} failures");
    std::process::exit(n as i32);
}
