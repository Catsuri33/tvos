//! The box as a Bluetooth speaker (A2DP sink, decision 0021): a phone
//! plays to the box and it is heard on the active output.
//!
//! Only with `a2dp-sink` in bluetooth.toml's profiles (off by default).
//! bluez-alsa receives the stream; `bluealsa-aplay` plays every incoming
//! Bluetooth stream to one ALSA device. audiod runs one, pointed at the
//! active output, and starts it again when the output changes. It opens the
//! device only while a phone plays: while a video plays on the same output,
//! the device is busy and the phone isn't heard (they aren't mixed).

use std::process::{Child, Command};

#[derive(Default)]
pub struct Receiver {
    /// The running bluealsa-aplay and the device it plays to.
    child: Option<(Child, String)>,
}

/// The ALSA device bluealsa-aplay should open for `pcm`: a hardware device
/// through `plug`, which converts the phone's format to one it takes.
fn playback_device(pcm: &str) -> String {
    match pcm.strip_prefix("hw:") {
        Some(rest) => format!("plughw:{rest}"),
        None => pcm.to_string(),
    }
}

impl Receiver {
    /// Run it toward `active` (the active output's ALSA device), or not at
    /// all when the profile is off or no output is there.
    pub fn update(&mut self, enabled: bool, active: Option<&str>) {
        let want = active.filter(|_| enabled).map(playback_device);
        // One that exited by itself is started again below.
        if let Some((c, _)) = &mut self.child {
            if let Ok(Some(status)) = c.try_wait() {
                log::warn!("bluetooth receiver: bluealsa-aplay exited ({status})");
                self.child = None;
            }
        }
        if self.child.as_ref().map(|(_, d)| d) == want.as_ref() {
            return;
        }
        if let Some((mut c, d)) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
            log::info!("bluetooth receiver: stopped playing to {d}");
        }
        let Some(device) = want else { return };
        match Command::new("/usr/bin/bluealsa-aplay")
            .arg("--profile-a2dp")
            .arg(format!("--pcm={device}"))
            .spawn()
        {
            Ok(c) => {
                log::info!("bluetooth receiver: a phone's sound plays to {device}");
                self.child = Some((c, device));
            }
            Err(e) => log::warn!("bluetooth receiver: can't run bluealsa-aplay: {e}"),
        }
    }
}

impl Drop for Receiver {
    fn drop(&mut self) {
        if let Some((mut c, _)) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hardware_devices_go_through_plug() {
        assert_eq!(playback_device("hw:0,3"), "plughw:0,3");
        assert_eq!(
            playback_device("bluealsa:DEV=00:11:22:33:44:55,PROFILE=a2dp"),
            "bluealsa:DEV=00:11:22:33:44:55,PROFILE=a2dp"
        );
    }
}
