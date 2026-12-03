use super::*;

/// What kind of Bluetooth device it is, in words.
pub(super) fn bt_kind_label(k: BtDeviceKind) -> &'static str {
    match k {
        BtDeviceKind::Controller => "Game controller",
        BtDeviceKind::Headphones => "Headphones",
        BtDeviceKind::Speaker => "Speaker",
        BtDeviceKind::Keyboard => "Keyboard",
        BtDeviceKind::Mouse => "Mouse",
        BtDeviceKind::Remote => "Remote",
        BtDeviceKind::Phone => "Phone",
        BtDeviceKind::Computer => "Computer",
        BtDeviceKind::Other => "Bluetooth device",
    }
}

/// The Bluetooth address in an audio device id ("bt:AA:BB:CC:DD:EE:FF:Name",
/// as audiod makes them); None for other devices.
pub(super) fn bt_audio_address(id: &str) -> Option<&str> {
    let a = id.strip_prefix("bt:")?.get(..17)?;
    (a.bytes().enumerate().all(|(i, b)| if i % 3 == 2 { b == b':' } else { b.is_ascii_hexdigit() })).then_some(a)
}

/// Signal strength in words, from dBm.
pub(super) fn signal_label(dbm: i16) -> &'static str {
    match dbm {
        -55.. => "Excellent signal",
        -67..=-56 => "Good signal",
        -75..=-68 => "Fair signal",
        _ => "Weak signal",
    }
}

impl Shell {
    // ----------------------------------------------------------- wi-fi ----

    /// A request to netd; only a refusal comes back here (the outcome of a
    /// connection attempt arrives with the status).
    pub(super) fn net_request(&self, req: NetRequest) {
        self.request("netd", req, |r| match r {
            Ok(NetResponse::Error { message }) => Some((message, 2)),
            Err(e) => {
                log::warn!("netd unreachable: {e}");
                Some(("The network service isn't responding. Try again.".to_string(), 2))
            }
            _ => None,
        });
    }

    // ------------------------------------------------------- bluetooth ----

    /// A request to btd; only a refusal comes back here (pairing and
    /// connection outcomes arrive with the status).
    pub(super) fn bt_request(&self, req: BtRequest) {
        // Scans start and stop by themselves with the page: no toast.
        let quiet = matches!(req, BtRequest::Scan { .. });
        self.request("btd", req, move |r| match r {
            _ if quiet => None,
            Ok(BtResponse::Error { message }) => Some((message, 2)),
            Err(e) => {
                log::warn!("btd unreachable: {e}");
                Some(("The Bluetooth service isn't responding. Try again.".to_string(), 2))
            }
            _ => None,
        });
    }

    /// A Bluetooth audio device that isn't connected, picked as the audio
    /// output: Ok if btd can be asked to connect it (paired, Bluetooth on),
    /// else why not. None for other devices.
    pub(super) fn bt_audio_connectable(&self, id: &str) -> Option<Result<(), String>> {
        let address = bt_audio_address(id)?;
        let bt = self.bt.as_ref();
        Some(if !self.store.get().bluetooth_enabled || !bt.and_then(|b| b.adapter.as_ref()).is_some_and(|a| a.powered) {
            Err("Not connected, and Bluetooth is off.".into())
        } else if !self.bt_device(address).is_some_and(|d| d.paired) {
            Err("Not paired any more. Pair it again in Remotes & devices.".into())
        } else {
            Ok(())
        })
    }

    pub(super) fn bt_device(&self, address: &str) -> Option<&BtDevice> {
        self.bt.as_ref()?.devices.iter().find(|d| d.address == address)
    }

    /// New status from btd: say what connected, what failed, and what code
    /// to type.
    pub(super) fn bt_changed(&mut self, new: Option<BtStatus>) {
        let mut toasts = Vec::new();
        if let (Some(old), Some(new)) = (&self.bt, &new) {
            for d in new.devices.iter().filter(|d| d.paired) {
                let was = old.devices.iter().find(|o| o.address == d.address);
                match (was.map(|o| o.connected), d.connected) {
                    // Kept: a device dropping out is worth finding later.
                    (Some(false) | None, true) => toasts.push((format!("{} connected", d.name), 0, false)),
                    (Some(true), false) => toasts.push((format!("{} disconnected", d.name), 1, true)),
                    _ => {}
                }
            }
            if let Some(p) = &new.prompt {
                if old.prompt.as_ref() != Some(p) {
                    toasts.push((format!("Type {} on {}, then press Enter", p.code, p.name), 1, false));
                }
            }
        }
        for (text, tone, keep) in toasts {
            if keep {
                self.toast(text, tone);
            } else {
                self.flash(text, tone);
            }
        }
        if let Some(e) = new.as_ref().and_then(|b| b.last_error.as_ref()) {
            if e.seq > self.bt_error_seq {
                // The first status after (re)connecting to btd: an old
                // failure, already shown or not worth showing now.
                if self.bt.is_some() {
                    self.toast(format!("{}: {}", e.name, e.message), 2);
                }
                self.bt_error_seq = e.seq;
            }
        }
        self.bt = new;
    }

    pub(super) fn wifi(&self) -> Option<&WifiStatus> {
        self.net.as_ref()?.wifi.as_ref()
    }

    pub(super) fn wifi_choice_page(&self, ssid: &str) -> ChoicePage {
        let net = self.wifi().and_then(|w| w.networks.iter().find(|n| n.ssid == ssid));
        let connected = net.is_some_and(|n| n.connected);
        let opt = |label: &str, description: &str, value: ChoiceValue| ChoiceOption {
            label: label.into(),
            description: description.into(),
            unavailable: None,
            value,
        };
        let mut options = Vec::new();
        if connected {
            options.push(opt("Disconnect", "Stays saved: join it again from the list.", ChoiceValue::WifiDisconnect));
        } else {
            options.push(opt("Connect", "Uses the saved password.", ChoiceValue::WifiConnect));
        }
        options.push(opt(
            "Forget this network",
            "Deletes its saved password. The box won't join it by itself again.",
            ChoiceValue::WifiForget,
        ));
        let intro = match net {
            Some(n) if n.connected => format!("Connected · {}", signal_label(n.signal_dbm)),
            Some(n) => format!("Saved · {}", signal_label(n.signal_dbm)),
            None => "Saved · out of range".into(),
        };
        ChoicePage { title: ssid.into(), intro, options, current: usize::MAX }
    }

    /// OK on a Wi-Fi network in Settings.
    pub(super) fn wifi_pick(&mut self, ssid: &str) {
        let Some(net) = self.wifi().and_then(|w| w.networks.iter().find(|n| n.ssid == ssid)).cloned() else {
            return self.flash(format!("{ssid} is out of range"), 2);
        };
        if net.known || net.connected {
            return self.open_choice(ChoiceKind::Wifi(ssid.into()));
        }
        match net.security {
            WifiSecurity::Open => {
                self.net_request(NetRequest::WifiConnect { ssid: ssid.into(), passphrase: None });
                self.flash(format!("Connecting to {ssid}…"), 1);
            }
            WifiSecurity::Psk => {
                self.keyboard = KeyboardView { purpose: KeyboardFor::WifiPassword { ssid: ssid.into() }, ..Default::default() };
                self.nav.open_keyboard();
            }
            WifiSecurity::Enterprise => self.flash("Enterprise (802.1X) networks aren't supported yet", 1),
            WifiSecurity::Wep => self.flash("WEP networks aren't supported: WEP is no longer secure", 1),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::bt_audio_address;

    #[test]
    fn bluetooth_audio_ids() {
        assert_eq!(bt_audio_address("bt:00:AA:01:01:00:01:TVOS Test Speaker"), Some("00:AA:01:01:00:01"));
        assert_eq!(bt_audio_address("bt:00:AA:01:01:00:01:JBL#2"), Some("00:AA:01:01:00:01"));
        assert_eq!(bt_audio_address("usb:1234:5678:QEMU USB Audio"), None);
        assert_eq!(bt_audio_address("bt:short"), None);
    }
}
