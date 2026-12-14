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

/// Signal strength in words, from dBm.
pub(super) fn signal_label(dbm: i16) -> &'static str {
    match dbm {
        -55.. => "Excellent signal",
        -67..=-56 => "Good signal",
        -75..=-68 => "Fair signal",
        _ => "Weak signal",
    }
}

impl Settings {
    // ----------------------------------------------------------- wi-fi ----

    /// A request to netd; only a refusal comes back here (the outcome of a
    /// connection attempt arrives with the status).
    pub(super) fn net_request(&self, req: NetRequest) {
        self.request("netd", req, |r| match r {
            // Already said for the viewer: netd keeps the technical reason
            // for error details (decision 0062).
            Ok(NetResponse::Error { message }) => Some((message, 2)),
            Err(e) => {
                log::warn!("netd unreachable: {e}");
                Some((
                    "The network service isn't responding. Try again.".to_string(),
                    2,
                ))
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
                Some((
                    "The Bluetooth service isn't responding. Try again.".to_string(),
                    2,
                ))
            }
            _ => None,
        });
    }

    /// A Bluetooth audio device that isn't connected, picked as the audio
    /// output: Ok if btd can be asked to connect it, else why not. None for
    /// other devices.
    pub(super) fn bt_audio_connectable(&self, id: &str) -> Option<Result<(), String>> {
        matte_settings::outputs::bt_connectable(self.store.get(), self.bt.as_ref(), id)
    }

    pub(super) fn bt_device(&self, address: &str) -> Option<&BtDevice> {
        self.bt
            .as_ref()?
            .devices
            .iter()
            .find(|d| d.address == address)
    }

    pub(super) fn wifi(&self) -> Option<&WifiStatus> {
        self.net.as_ref()?.wifi.as_ref()
    }

    pub(super) fn wifi_choice_page(&self, ssid: &str) -> ChoicePage {
        let net = self
            .wifi()
            .and_then(|w| w.networks.iter().find(|n| n.ssid == ssid));
        let connected = net.is_some_and(|n| n.connected);
        let opt = |label: &str, description: &str, value: ChoiceValue| ChoiceOption {
            label: label.into(),
            description: description.into(),
            unavailable: None,
            value,
        };
        let mut options = Vec::new();
        if connected {
            options.push(opt(
                "Disconnect",
                "Stays saved: join it again from the list.",
                ChoiceValue::WifiDisconnect,
            ));
        } else {
            options.push(opt(
                "Connect",
                "Uses the saved password.",
                ChoiceValue::WifiConnect,
            ));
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
        ChoicePage {
            title: ssid.into(),
            intro,
            options,
            current: usize::MAX,
        }
    }

    /// OK on a Wi-Fi network in Settings.
    pub(super) fn wifi_pick(&mut self, ssid: &str) {
        let Some(net) = self
            .wifi()
            .and_then(|w| w.networks.iter().find(|n| n.ssid == ssid))
            .cloned()
        else {
            return self.flash(format!("{ssid} is out of range"), 2);
        };
        if net.known || net.connected {
            return self.open_choice(ChoiceKind::Wifi(ssid.into()));
        }
        match net.security {
            WifiSecurity::Open => {
                self.net_request(NetRequest::WifiConnect {
                    ssid: ssid.into(),
                    passphrase: None,
                });
                self.flash(format!("Connecting to {ssid}…"), 1);
            }
            WifiSecurity::Psk => {
                let request = TextRequest {
                    title: "Wi-Fi password".into(),
                    subtitle: format!("for {ssid}"),
                    secret: true,
                    min_len: crate::MIN_PASSPHRASE,
                    max_len: crate::MAX_PASSPHRASE,
                    done_label: "Join".into(),
                    ..Default::default()
                };
                self.ask_text(request, TextFor::WifiPassword { ssid: ssid.into() });
            }
            WifiSecurity::Enterprise => {
                self.flash("Enterprise (802.1X) networks aren't supported yet", 1)
            }
            WifiSecurity::Wep => {
                self.flash("WEP networks aren't supported: WEP is no longer secure", 1)
            }
        }
    }
}
