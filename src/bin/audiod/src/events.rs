//! What tells audiod to look at its outputs again, instead of a timer:
//!
//! - a sound card coming or going (USB audio, an HDMI codec probed late):
//!   a kernel uevent of the `sound` subsystem;
//! - a control of a card changing: a jack plugged or unplugged, an HDMI
//!   sink's ELD (the TV or receiver connected, switched, or its formats);
//!   ALSA control events, subscribed on every card's control device.
//!
//! (Bluetooth outputs come from bluez-alsa's D-Bus signals, the settings
//! from the file's watch: see `main`.)
//!
//! Without the uevent socket (it needs a kernel with netlink), cards that
//! come and go would be missed: then the card list is looked at every
//! `NO_UEVENTS` instead, and the log says so.

use std::collections::HashMap;
use std::os::fd::AsRawFd;
use std::time::Duration;
use matte_alsa::ctl::Ctl;
use matte_ipc::Wake;
use matte_watch::Uevents;

const NO_UEVENTS: Duration = Duration::from_secs(2);

/// The cards present now (their numbers, from `/dev/snd/controlCN`).
fn cards() -> Vec<u32> {
    let mut v: Vec<u32> = std::fs::read_dir("/dev/snd")
        .map(|d| {
            d.flatten()
                .filter_map(|e| {
                    e.file_name()
                        .to_str()?
                        .strip_prefix("controlC")?
                        .parse()
                        .ok()
                })
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

/// Wake `wake` on every change above, forever (in its own thread).
pub fn spawn(wake: Wake) {
    let spawned = std::thread::Builder::new()
        .name("audio events".into())
        .spawn(move || run(&wake));
    if let Err(e) = spawned {
        log::error!("can't follow sound cards: {e}; outputs won't update");
    }
}

fn run(wake: &Wake) {
    let uevents = match Uevents::open() {
        Ok(u) => Some(u),
        Err(e) => {
            log::warn!("no kernel uevents ({e}): looking for sound cards every {NO_UEVENTS:?}");
            None
        }
    };
    let mut ctls: HashMap<u32, Ctl> = HashMap::new();
    loop {
        // Follow the cards there are now.
        let now = cards();
        let before = ctls.len();
        ctls.retain(|card, _| now.contains(card));
        let mut changed = ctls.len() != before;
        for card in now {
            if ctls.contains_key(&card) {
                continue;
            }
            match Ctl::events(card) {
                Ok(c) => {
                    ctls.insert(card, c);
                    changed = true;
                }
                Err(e) => log::warn!("card {card}: can't follow its controls: {e}"),
            }
        }
        if changed {
            wake.wake();
        }

        let order: Vec<u32> = ctls.keys().copied().collect();
        let mut fds: Vec<libc::pollfd> = order
            .iter()
            .map(|c| libc::pollfd {
                fd: ctls[c].as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            })
            .collect();
        if let Some(u) = &uevents {
            fds.push(libc::pollfd {
                fd: u.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            });
        }
        let timeout = if uevents.is_some() {
            -1
        } else {
            NO_UEVENTS.as_millis() as i32
        };
        let n = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, timeout) };
        if n < 0 {
            if std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
                std::thread::sleep(Duration::from_millis(100));
            }
            continue;
        }
        let mut woken = false;
        for (i, card) in order.iter().enumerate() {
            let r = fds[i].revents;
            if r & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
                // The card went away: its uevent says so too.
                ctls.remove(card);
                woken = true;
            } else if r & libc::POLLIN != 0 && ctls[card].drain_events() > 0 {
                woken = true;
            }
        }
        if let Some(u) = &uevents {
            if fds[order.len()].revents & libc::POLLIN != 0 && u.drain(&["sound"]) {
                woken = true;
            }
        }
        if woken {
            wake.wake();
        }
    }
}
