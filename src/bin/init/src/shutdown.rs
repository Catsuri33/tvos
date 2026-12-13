//! Stopping everything, then power off or reboot.

use super::*;

/// How the box goes down.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Halt {
    PowerOff,
    Reboot,
    /// A reboot with the argument `0 tryboot`: the Raspberry Pi 4 and 5's
    /// firmware then reads tryboot.txt instead of config.txt, for that one
    /// boot (a system update's trial, decision 0054).
    Tryboot,
}

pub(super) fn shutdown(services: &mut [Service], mounts: &[MountSpec], halt: Halt) -> ! {
    log::info!(
        "{}",
        match halt {
            Halt::PowerOff => "powering off",
            Halt::Reboot => "rebooting",
            Halt::Tryboot => "rebooting once into the other system (tryboot)",
        }
    );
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
        match halt {
            Halt::PowerOff => {
                libc::reboot(libc::RB_POWER_OFF);
            }
            Halt::Reboot => {
                libc::reboot(libc::RB_AUTOBOOT);
            }
            Halt::Tryboot => {
                let arg = c"0 tryboot";
                libc::syscall(
                    libc::SYS_reboot,
                    libc::LINUX_REBOOT_MAGIC1,
                    libc::LINUX_REBOOT_MAGIC2,
                    libc::LINUX_REBOOT_CMD_RESTART2,
                    arg.as_ptr(),
                );
                // A kernel that refuses the argument: a plain reboot, the
                // update is then tried at no boot and stays pending.
                libc::reboot(libc::RB_AUTOBOOT);
            }
        }
    }
    loop {
        std::thread::sleep(Duration::from_secs(1));
    }
}
