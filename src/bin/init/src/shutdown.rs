//! Stopping everything, then power off or reboot.

use super::*;

pub(super) fn shutdown(services: &mut [Service], mounts: &[MountSpec], reboot: bool) -> ! {
    log::info!("{}", if reboot { "rebooting" } else { "powering off" });
    // Each service leads its own session (setsid): its whole process group
    // is asked to stop, children included.
    for s in services.iter_mut().rev() {
        s.stopping = true;
        if let Some(pid) = s.pid {
            // A hangup too, as when a terminal closes: interactive shells
            // (the development serial shell) ignore SIGTERM.
            unsafe {
                libc::kill(-(pid as i32), libc::SIGTERM);
                libc::kill(-(pid as i32), libc::SIGHUP);
            }
        }
    }
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline && services.iter().any(|s| s.pid.is_some()) {
        let mut status = 0;
        let pid = unsafe { libc::waitpid(-1, &mut status, libc::WNOHANG) };
        if pid > 0 {
            for s in services.iter_mut() {
                if s.pid == Some(pid as u32) {
                    s.pid = None;
                }
            }
        } else {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    for s in services.iter() {
        if let Some(pid) = s.pid {
            log::warn!("{} did not stop; killing", s.spec.name);
            unsafe { libc::kill(-(pid as i32), libc::SIGKILL) };
        }
    }
    if !is_pid1() {
        std::process::exit(0);
    }
    // Then everything else (orphans, anything a service left behind): as
    // PID 1, kill(-1) reaches every process but us. Reap them all so no
    // file on /data is still open when it goes read-only.
    let reap_all = |within: Duration| {
        let end = Instant::now() + within;
        while Instant::now() < end {
            let pid = unsafe { libc::waitpid(-1, std::ptr::null_mut(), libc::WNOHANG) };
            if pid < 0 {
                return; // ECHILD: nothing left
            }
            if pid == 0 {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    };
    unsafe { libc::kill(-1, libc::SIGTERM) };
    reap_all(Duration::from_millis(500));
    unsafe { libc::kill(-1, libc::SIGKILL) };
    reap_all(Duration::from_secs(1));
    unsafe {
        libc::sync();
        // Remount every configured filesystem read-only so each is clean.
        for target in remount_order(mounts) {
            let Ok(t) = std::ffi::CString::new(target) else {
                continue;
            };
            let none = c"";
            if libc::mount(
                none.as_ptr(),
                t.as_ptr(),
                none.as_ptr(),
                libc::MS_REMOUNT | libc::MS_RDONLY,
                std::ptr::null(),
            ) != 0
            {
                log::warn!(
                    "{target} stays writable: {}",
                    std::io::Error::last_os_error()
                );
            }
        }
        libc::sync();
        libc::reboot(if reboot {
            libc::RB_AUTOBOOT
        } else {
            libc::RB_POWER_OFF
        });
    }
    loop {
        std::thread::sleep(Duration::from_secs(1));
    }
}
