//! Landlock scoping (decision 0037): the calling process and everything it
//! starts can't connect to abstract Unix sockets nor signal processes
//! created outside its domain. appd calls [`scope`] in crun's `pre_exec`.

const SYS_LANDLOCK_CREATE_RULESET: libc::c_long = 444;
const SYS_LANDLOCK_RESTRICT_SELF: libc::c_long = 446;
const LANDLOCK_CREATE_RULESET_VERSION: u32 = 1;
const LANDLOCK_SCOPE_ABSTRACT_UNIX_SOCKET: u64 = 1;
const LANDLOCK_SCOPE_SIGNAL: u64 = 2;
/// The first ABI with scopes (Linux 6.12).
pub const SCOPE_ABI: i64 = 6;

#[repr(C)]
struct RulesetAttr {
    handled_access_fs: u64,
    handled_access_net: u64,
    scoped: u64,
}

/// The Landlock ABI of the running kernel; 0 without Landlock.
pub fn abi() -> i64 {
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

/// Enter a Landlock domain scoped for abstract sockets and signals.
/// `Ok(false)`: the kernel can't (older than ABI 6), nothing done.
/// Async-signal-safe: no allocation, fit for `pre_exec`.
pub fn scope() -> std::io::Result<bool> {
    if abi() < SCOPE_ABI {
        return Ok(false);
    }
    let attr = RulesetAttr {
        handled_access_fs: 0,
        handled_access_net: 0,
        scoped: LANDLOCK_SCOPE_ABSTRACT_UNIX_SOCKET | LANDLOCK_SCOPE_SIGNAL,
    };
    let fd = unsafe {
        libc::syscall(
            SYS_LANDLOCK_CREATE_RULESET,
            &attr as *const RulesetAttr,
            std::mem::size_of::<RulesetAttr>(),
            0u32,
        )
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let r = unsafe { libc::syscall(SYS_LANDLOCK_RESTRICT_SELF, fd as libc::c_int, 0u32) };
    let e = std::io::Error::last_os_error();
    unsafe { libc::close(fd as libc::c_int) };
    if r != 0 {
        return Err(e);
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::{UnixListener, UnixStream};

    /// In a child (a domain can't be left): after scoping, an abstract
    /// socket made before can't be reached; one made after can.
    #[test]
    fn abstract_sockets_outside_are_unreachable() {
        if abi() < SCOPE_ABI {
            eprintln!("Landlock ABI {} < {SCOPE_ABI}: skipped", abi());
            return;
        }
        use std::os::linux::net::SocketAddrExt;
        let name = format!("matte-landlock-test-{}", std::process::id());
        let addr = std::os::unix::net::SocketAddr::from_abstract_name(name.as_bytes()).unwrap();
        let _outside = UnixListener::bind_addr(&addr).unwrap();
        let pid = unsafe { libc::fork() };
        if pid == 0 {
            unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) };
            let ok = scope().unwrap_or(false);
            let refused = UnixStream::connect_addr(&addr).is_err();
            let inside_name = format!("{name}-in");
            let a2 =
                std::os::unix::net::SocketAddr::from_abstract_name(inside_name.as_bytes()).unwrap();
            let _l = UnixListener::bind_addr(&a2).unwrap();
            let inside_ok = UnixStream::connect_addr(&a2).is_ok();
            unsafe { libc::_exit(if ok && refused && inside_ok { 0 } else { 1 }) };
        }
        let mut status = 0;
        unsafe { libc::waitpid(pid, &mut status, 0) };
        assert_eq!(libc::WEXITSTATUS(status), 0);
    }
}
