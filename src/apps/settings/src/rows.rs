use super::*;
use tvos_app::TextLayout;
use tvos_settings::{batteries, zones};

pub(super) const CATEGORIES: [(&str, &str); CAT_COUNT] = [
    ("Network & internet", "wifi"),
    ("Display", "monitor"),
    ("Sound", "volume"),
    ("Remotes & devices", "remote"),
    ("Accessibility", "accessibility"),
    ("Apps", "grid"),
    ("System", "info"),
    ("Diagnostics", "activity"),
];

/// What OK on a settings row does.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum RowId {
    Info,
    /// Opens the Choice screen for this setting.
    Choice(ChoiceKind),
    ReduceMotion,
    ShowUiFps,
    /// The Wi-Fi switch.
    WifiEnabled,
    /// The Bluetooth switch.
    BtEnabled,
    TakeOverInput,
    Resolution,
    RefreshRate,
    /// Opens this device's settings page.
    AudioDevice(String),
    DevicePassthrough(String),
    DeviceForget,
    /// Disables the open audio device, or uses it again.
    DeviceEnabled,
    /// Sound: opens Disabled devices.
    DisabledDevices,
    /// The open audio device's name: opens the keyboard.
    DeviceRename,
    WifiNetwork(String),
    WifiScan,
    /// A saved VPN (its id): opens its page.
    Vpn(String),
    /// Opens Add a VPN.
    VpnAdd,
    /// On it: one of the ways to add one.
    VpnOpen(vpn::VpnPage),
    /// Uses this VPN, or stops using it.
    VpnSwitch(String),
    /// Uses it each time the box starts, or not.
    VpnAtStartup(String),
    /// A configuration on a USB drive: reads it.
    VpnFile(std::path::PathBuf),
    /// A field to type.
    VpnField(vpn::Field),
    /// The fields are typed: shows what they do.
    VpnTyped,
    /// Its kill switch, on or off.
    VpnKillSwitch(String),
    /// On a saved one's page: opens its fields.
    VpnEdit(String),
    /// On them: no preshared key any more, or the one it has after all.
    VpnDropPreshared,
    /// Saves what was changed.
    VpnSaveEdit(String),
    /// Saves the one shown.
    VpnSave {
        connect: bool,
    },
    /// A paired Bluetooth device (its address): opens its page.
    BtDevice(String),
    /// On the open device's page.
    BtAutoConnect,
    /// One of its profiles, on or off.
    BtProfile(BtProfile),
    BtConnect,
    BtDisconnect,
    BtForget,
    /// Opens Pair a new device.
    BtPairPage,
    /// A device found by the scan: pairs it.
    BtPair(String),
    BtScan,
    RestartService(String),
    Restart,
    Poweroff,
    /// Opens a page of System.
    System(SystemPage),
    /// A time zone (`None`: UTC): uses it.
    Zone(Option<String>),
    /// On it: the time server to type.
    TimeServer,
    /// An app in Settings > Apps (its id): opens its page.
    App(String),
    /// On an app's page: empties its cache.
    AppClearCache,
    /// On an app's page: empties its local storage (a second OK does).
    AppClearLocal,
    /// On a sandboxed app's page: back to the version before.
    AppRollBack,
}

/// A Bluetooth device's icon, by what it is.
fn bt_device_icon(d: &BtDevice, ui: &SettingsWindow) -> SharedString {
    icon(
        match d.kind {
            BtDeviceKind::Controller => "gamepad",
            BtDeviceKind::Headphones => "headphones",
            BtDeviceKind::Speaker => "volume",
            BtDeviceKind::Keyboard => "keyboard",
            BtDeviceKind::Mouse => "mouse",
            BtDeviceKind::Remote => "remote",
            _ => "bluetooth",
        },
        ui,
    )
}

/// What a Bluetooth codec is, for the Codec choice.
pub(super) fn codec_description(codec: &str) -> &'static str {
    match codec.to_ascii_lowercase().as_str() {
        "sbc" => "Every Bluetooth device takes it. The most delay and the lowest quality.",
        "aac" => "Apple's headphones and many others. Better than SBC at the same rate.",
        "aptx" => "Qualcomm-based headphones. Close to CD quality, less delay than SBC.",
        "aptx-hd" => "aptX at 24 bits, for headphones that take it.",
        "ldac" => "Sony's codec, up to 990 kbps. The rate is set in bluetooth.toml (ldac_quality).",
        "faststream" => "Low delay (some gaming headsets), about SBC's quality.",
        "opus" => "Opus, for the few devices that take it.",
        _ => "A codec this device and the box both take.",
    }
}

pub(super) fn surround_description(m: SurroundMode) -> &'static str {
    match m {
        SurroundMode::Auto => "Passes through the formats this device decodes and that are on below, decodes the rest.",
        SurroundMode::Pcm => "Decodes everything here and sends multichannel PCM. Never a bitstream.",
        SurroundMode::Stereo => "Decodes everything to two channels.",
    }
}

pub(super) fn tone_mapping_description(t: ToneMapping) -> &'static str {
    match t {
        ToneMapping::Natural => "HDR video as mastered in the shadows and mid-tones, highlights rolled off smoothly (BT.2390).",
        ToneMapping::Bright => "Lifts the whole HDR picture, for a bright room. Highlights are compressed more.",
        ToneMapping::Filmic => "A film-like curve for HDR video: deeper shadows, soft highlights.",
        ToneMapping::Reference => "HDR video exactly as mastered up to diffuse white; brighter highlights are clipped.",
    }
}

/// A PCM setting as it applies to a device: the saved value if the device
/// takes it, else Auto (0).
pub(super) fn pcm_effective(saved: u32, choices: &[u32]) -> u32 {
    if choices.contains(&saved) {
        saved
    } else {
        0
    }
}

pub(super) fn pcm_rate_label(r: u32) -> String {
    if r == 0 {
        "Auto".into()
    } else {
        tvos_settings::labels::rate(r)
    }
}

pub(super) fn pcm_bits_label(b: u32) -> String {
    if b == 0 {
        "Auto".into()
    } else {
        format!("{b}-bit")
    }
}

pub(super) fn pcm_channels_label(c: u32) -> String {
    if c == 0 {
        "Auto".into()
    } else {
        tvos_settings::labels::channels(c)
    }
}

pub(super) fn pcm_rate_description(r: u32) -> String {
    match r {
        0 => "The content's own rate where the device takes it, else 48 kHz.".into(),
        r => format!(
            "Everything is resampled to {}.",
            tvos_settings::labels::rate(r)
        ),
    }
}

pub(super) fn pcm_bits_description(b: u32) -> String {
    match b {
        0 => "24-bit for high-resolution and decoded surround sound, 16-bit for 16-bit content."
            .into(),
        16 => "Finer sound is dithered down to 16 bits.".into(),
        b => format!("Sent with {b} bits. 16-bit content is padded, without loss."),
    }
}

pub(super) fn delay_label(ms: i32) -> String {
    match ms {
        0 => "0 ms".into(),
        ms if ms > 0 => format!("+{ms} ms"),
        ms => format!("−{} ms", -ms),
    }
}

/// How a settings row looks and what OK does on it (ListRow's `kind`).
pub(super) mod kind {
    /// Opens something (a chevron).
    pub const NAV: i32 = 0;
    /// An on/off switch.
    pub const SWITCH: i32 = 1;
    /// A value, nothing to do.
    pub const INFO: i32 = 2;
    /// Does something (a chevron, no value).
    pub const ACTION: i32 = 3;
    /// A larger card with an icon (network interfaces).
    pub const CARD: i32 = 4;
}

/// Colour of a row's value (ListRow's `tone`).
pub(super) mod tone {
    pub const NORMAL: i32 = 0;
    pub const SUCCESS: i32 = 1;
    pub const WARNING: i32 = 2;
    pub const DANGER: i32 = 3;
}

/// A category's rows being built, each with what OK does on it.
#[derive(Default)]
pub(super) struct Rows {
    rows: Vec<SettingRow>,
    ids: Vec<RowId>,
}

impl Rows {
    /// A row OK acts on (`kind::NAV` unless changed).
    pub(super) fn push(
        &mut self,
        id: RowId,
        label: &str,
        value: impl Into<String>,
    ) -> &mut SettingRow {
        self.rows.push(SettingRow {
            label: label.into(),
            value: value.into().into(),
            kind: kind::NAV,
            ..Default::default()
        });
        self.ids.push(id);
        self.rows.last_mut().unwrap()
    }

    /// A row that only shows a value.
    pub(super) fn info(&mut self, label: &str, value: impl Into<String>) -> &mut SettingRow {
        let r = self.push(RowId::Info, label, value);
        r.kind = kind::INFO;
        r
    }

    pub(super) fn finish(self) -> (Vec<SettingRow>, Vec<RowId>) {
        (self.rows, self.ids)
    }
}

/// "65%", "Low · charging"; `None` while unknown.
fn battery_label(b: &Battery) -> Option<String> {
    let level = b.level?.label();
    Some(if b.charging {
        format!("{level} · charging")
    } else {
        level
    })
}

impl Settings {
    /// The connected devices that may have a battery.
    fn all_batteries(&self) -> Vec<Battery> {
        batteries::merged(self.bt.as_ref(), &self.batteries)
    }

    /// The level of a Bluetooth device, from BlueZ or its driver.
    fn bt_battery(&self, address: &str) -> Option<String> {
        self.all_batteries()
            .iter()
            .find(|b| {
                b.address
                    .as_ref()
                    .is_some_and(|a| a.eq_ignore_ascii_case(address))
            })
            .and_then(battery_label)
    }

    /// The batteries of the devices that aren't connected over Bluetooth
    /// (those are with their device).
    fn battery_rows(&self, rows: &mut Rows) {
        let over_bt = |b: &Battery| {
            self.bt.iter().flat_map(|s| &s.devices).any(|d| {
                d.connected
                    && b.address
                        .as_ref()
                        .is_some_and(|a| a.eq_ignore_ascii_case(&d.address))
            })
        };
        let mut header = Some("BATTERIES");
        for b in self.all_batteries().iter().filter(|b| !over_bt(b)) {
            let Some(label) = battery_label(b) else {
                continue;
            };
            let r = rows.info(&b.name, label);
            r.header = header.take().unwrap_or_default().into();
            r.description = bt_kind_label(b.kind).into();
            if batteries::is_low(b) {
                r.tone = tone::DANGER;
            }
        }
    }

    /// A paired device's page: its state, Auto connect, connect or
    /// disconnect, forget.
    pub(super) fn bt_device_rows(&self, address: &str) -> (Vec<SettingRow>, Vec<RowId>) {
        let mut rows = Rows::default();
        let Some(d) = self.bt_device(address).filter(|d| d.paired) else {
            let r = rows.info("Not paired", "");
            r.description =
                "This device was forgotten. To use it again, pair it from Pair a new device."
                    .into();
            return rows.finish();
        };
        let state = if d.busy {
            "Connecting…".to_string()
        } else if d.connected {
            match self.bt_battery(&d.address) {
                Some(b) => format!("Connected · battery {}", b.to_lowercase()),
                None => "Connected".into(),
            }
        } else {
            "Not connected".into()
        };
        let r = rows.info("Status", state);
        r.busy = d.busy;
        r.header = "DEVICE".into();
        r.tone = if d.connected {
            tone::SUCCESS
        } else {
            tone::NORMAL
        };
        r.description = format!("{} · {}", bt_kind_label(d.kind), d.address).into();

        let auto = !self.store.get().bt_auto_connect_off.contains(&d.address);
        let r = rows.push(RowId::BtAutoConnect, "Auto connect", "");
        r.kind = kind::SWITCH;
        r.on = auto;
        r.header = "CONNECTION".into();
        r.description = match (auto, d.audio) {
            (true, true) => {
                "Connects by itself when it's on and in range. Sound moves to it when it does."
            }
            (true, false) => "Connects by itself when it's on and in range.",
            (false, _) => "Connects only when you choose Connect here.",
        }
        .into();
        if d.connected {
            let r = rows.push(RowId::BtDisconnect, "Disconnect", "");
            r.kind = kind::ACTION;
            r.description = if auto {
                "Stays paired. It connects again when it's switched on, or when you choose Connect."
            } else {
                "Stays paired. It connects again when you choose Connect."
            }
            .into();
        } else {
            let r = rows.push(
                RowId::BtConnect,
                "Connect",
                if d.busy { "Connecting…" } else { "" },
            );
            r.kind = kind::ACTION;
            r.busy = d.busy;
            r.description = "Switch the device on first.".into();
        }
        // What it may use (decision 0021): only the profiles it offers.
        let off = self
            .store
            .get()
            .bt_profiles_off
            .get(&d.address)
            .cloned()
            .unwrap_or_default();
        for (i, p) in d.profiles.iter().enumerate() {
            let (label, what) = match p {
                BtProfile::Audio => ("Audio", "Plays the box's sound."),
                BtProfile::Calls => (
                    "Calls & microphone",
                    "Also how most headphones give their battery level (HFP/HSP). Nothing on the box uses the microphone yet.",
                ),
                BtProfile::Remote => (
                    "Remote control",
                    "Its play, pause and track buttons (AVRCP).",
                ),
            };
            let r = rows.push(RowId::BtProfile(*p), label, "");
            r.kind = kind::SWITCH;
            r.on = !off.iter().any(|x| x == p.as_str());
            r.description = if r.on {
                what.to_string()
            } else {
                format!("Off: disconnected whenever it connects. {what}")
            }
            .into();
            if i == 0 {
                r.header = "PROFILES".into();
            }
        }
        let r = rows.push(RowId::BtForget, "Forget this device", "");
        r.header = "PAIRING".into();
        r.kind = kind::ACTION;
        r.tone = tone::DANGER;
        r.description =
            "Removes the pairing. To use it again, pair it again from Pair a new device.".into();
        rows.finish()
    }

    /// The code a keyboard being paired asks for, while it does.
    fn bt_prompt_row(&self, rows: &mut Rows, ui: &SettingsWindow) {
        let Some(p) = self.bt.as_ref().and_then(|b| b.prompt.as_ref()) else {
            return;
        };
        let r = rows.info(&format!("Type {} on {}", p.code, p.name), "");
        r.header = "PAIRING".into();
        r.tone = tone::SUCCESS;
        r.description = "Then press Enter on it to finish pairing.".into();
        r.icon = icon("keyboard", ui);
    }

    /// Remotes & devices > Pair a new device: what the scan finds (it
    /// runs while this page is open), each paired by OK.
    pub(super) fn bt_pair_rows(&self, ui: &SettingsWindow) -> (Vec<SettingRow>, Vec<RowId>) {
        let mut rows = Rows::default();
        let adapter = self.bt.as_ref().and_then(|b| b.adapter.as_ref());
        let Some(adapter) = adapter.filter(|a| a.powered && self.store.get().bluetooth_enabled)
        else {
            let r = rows.info("Bluetooth is off", "");
            r.description = "Turn Bluetooth on in Remotes & devices to pair a device.".into();
            return rows.finish();
        };
        self.bt_prompt_row(&mut rows, ui);
        let mut found = 0;
        for d in self
            .bt
            .iter()
            .flat_map(|b| &b.devices)
            .filter(|d| !d.paired)
        {
            let r = rows.push(
                RowId::BtPair(d.address.clone()),
                &d.name,
                if d.busy { "Pairing…" } else { "" },
            );
            r.icon = bt_device_icon(d, ui);
            r.busy = d.busy;
            r.description = match d.rssi {
                Some(dbm) => format!("{} · {}", bt_kind_label(d.kind), signal_label(dbm)),
                None => bt_kind_label(d.kind).into(),
            }
            .into();
            if found == 0 {
                r.header = "DEVICES FOUND".into();
            }
            found += 1;
        }
        let r = rows.push(
            RowId::BtScan,
            "Search for devices",
            if adapter.discovering {
                "Searching…"
            } else {
                ""
            },
        );
        r.busy = adapter.discovering;
        r.kind = kind::ACTION;
        r.icon = icon("search", ui);
        r.description = "Put the device in pairing mode first: on an Xbox controller, hold the pair button until the logo flashes fast; \
             on a PlayStation controller, hold Create (or Share) and PS; headphones: see their manual."
            .into();
        r.header = if found == 0 {
            "DEVICES FOUND"
        } else {
            "NOT IN THE LIST?"
        }
        .into();
        rows.finish()
    }

    /// Settings > Remotes & devices: Bluetooth first (pairing is what
    /// this page is opened for), then every input device read and its
    /// profile, then the keyboard layout, always last.
    pub(super) fn devices_rows(&self, ui: &SettingsWindow) -> (Vec<SettingRow>, Vec<RowId>) {
        let mut rows = Rows::default();
        let accessories = |rows: &mut Rows| {
            self.battery_rows(rows);
            self.input_rows(rows)
        };
        let Some(bt) = &self.bt else {
            let r = rows.info("Bluetooth", "Service not running");
            r.header = "BLUETOOTH".into();
            r.tone = tone::DANGER;
            r.description = "btd isn't reachable, so Bluetooth devices can't be paired.".into();
            accessories(&mut rows);
            return rows.finish();
        };
        let Some(adapter) = &bt.adapter else {
            let r = rows.info("Bluetooth", "No adapter");
            r.header = "BLUETOOTH".into();
            r.description = "This box has no Bluetooth adapter that TV OS supports.".into();
            accessories(&mut rows);
            return rows.finish();
        };
        // The switch first; off, nothing else of Bluetooth.
        let want = self.store.get().bluetooth_enabled;
        let r = rows.push(RowId::BtEnabled, "Bluetooth", "");
        r.kind = kind::SWITCH;
        r.on = want;
        r.header = "BLUETOOTH".into();
        r.icon = icon("bluetooth", ui);
        let connected = bt
            .devices
            .iter()
            .filter(|d| d.paired && d.connected)
            .count();
        r.busy = want != adapter.powered;
        r.description = match (want, adapter.powered) {
            (true, false) => "Turning on…".to_string(),
            (false, true) => "Turning off…".into(),
            (false, false) => "Off. Paired devices are kept, but can't connect.".into(),
            (true, true) if connected == 1 => "On · 1 device connected".into(),
            (true, true) if connected > 1 => format!("On · {connected} devices connected"),
            (true, true) => "On".into(),
        }
        .into();
        if !(want && adapter.powered) {
            accessories(&mut rows);
            return rows.finish();
        }
        self.bt_prompt_row(&mut rows, ui);
        let mut paired = 0;
        for d in bt.devices.iter().filter(|d| d.paired) {
            let state = if d.busy {
                "Connecting…"
            } else if d.connected {
                "Connected"
            } else {
                "Not connected"
            };
            let value = match self.bt_battery(&d.address) {
                Some(b) if d.connected => format!("{state} · {b}"),
                _ => state.to_string(),
            };
            let r = rows.push(RowId::BtDevice(d.address.clone()), &d.name, value);
            r.tone = if d.connected {
                tone::SUCCESS
            } else {
                tone::NORMAL
            };
            r.icon = bt_device_icon(d, ui);
            r.busy = d.busy;
            r.description = bt_kind_label(d.kind).into();
            if paired == 0 {
                r.header = "PAIRED DEVICES".into();
            }
            paired += 1;
        }
        let r = rows.push(RowId::BtPairPage, "Pair a new device", "");
        r.icon = icon("bluetooth", ui);
        r.description = "Remotes, controllers, keyboards, headphones and speakers.".into();
        if paired == 0 {
            r.header = "PAIRED DEVICES".into();
        }
        let r = rows.info("This box", adapter.name.as_str());
        r.header = "ABOUT".into();
        r.description = format!("Bluetooth address {}", adapter.address).into();
        accessories(&mut rows);
        rows.finish()
    }

    pub(super) fn activate_row(&mut self, row: usize) {
        let Some(id) = self.rows.get(row).cloned() else {
            return;
        };
        let res = match id {
            RowId::Info => Ok(()),
            RowId::Choice(kind) => {
                self.open_choice(kind);
                Ok(())
            }
            RowId::AudioDevice(id) => {
                self.audio_page = Some(id.clone());
                self.nav.open_sub_page();
                Ok(())
            }
            RowId::DevicePassthrough(fmt) => {
                let Some(id) = self.audio_page.clone() else {
                    return;
                };
                if self.store.get().audio_device(&id).surround != SurroundMode::Auto {
                    self.flash("Passthrough needs Surround sound set to Auto", 1);
                    Ok(())
                } else {
                    self.update_audio_device(move |d| {
                        if let Some(i) = d.passthrough_off.iter().position(|f| f == &fmt) {
                            d.passthrough_off.remove(i);
                        } else {
                            d.passthrough_off.push(fmt.clone());
                        }
                    })
                }
            }
            RowId::DeviceEnabled => {
                let Some(id) = self.audio_page.clone() else {
                    return;
                };
                let disable = !self.store.get().audio_device_disabled(&id);
                let reported = self.audio_reported_name(&id);
                let name = self.store.get().audio_name(&id, &reported);
                let r = self.store.update(move |s| {
                    let mut d = s.audio_device(&id);
                    // Named, to be listed while unplugged.
                    if d.name.is_empty() {
                        d.name = reported.clone();
                    }
                    d.disabled = disable;
                    s.audio_devices.insert(id.clone(), d);
                    // Chosen as the output: Auto takes over.
                    if disable && s.audio_output.as_ref() == Some(&id) {
                        s.audio_output = None;
                    }
                });
                if disable {
                    self.flash(format!("{name} disabled"), 1);
                }
                r
            }
            RowId::DisabledDevices => {
                self.disabled_page = true;
                self.nav.open_sub_page();
                Ok(())
            }
            RowId::DeviceRename => {
                let Some(id) = self.audio_page.clone() else {
                    return;
                };
                let reported = self.audio_reported_name(&id);
                let given = self.store.get().audio_device(&id).display_name;
                let request = TextRequest {
                    title: "Name".into(),
                    subtitle: format!("for {reported}"),
                    initial: given.unwrap_or_default(),
                    max_len: crate::MAX_NAME,
                    done_label: "Save".into(),
                    empty_hint: format!("Empty: called {reported} again"),
                    ..Default::default()
                };
                self.ask_text(request, TextFor::AudioName { id, reported });
                Ok(())
            }
            RowId::DeviceForget => {
                let Some(id) = self.audio_page.take() else {
                    return;
                };
                let name = self.store.get().audio_name(&id, "");
                let r = self.store.update(move |s| {
                    s.audio_devices.remove(&id);
                    if s.audio_output.as_ref() == Some(&id) {
                        s.audio_output = None;
                    }
                });
                self.nav.close_sub_page();
                self.flash(format!("{name} forgotten"), 1);
                r
            }
            // btd applies it at its next poll (within a second).
            RowId::BtAutoConnect => {
                let Some(address) = self.bt_page_device() else {
                    return;
                };
                self.store.update(move |s| {
                    let off = &mut s.bt_auto_connect_off;
                    match off.iter().position(|a| *a == address) {
                        Some(i) => {
                            off.remove(i);
                        }
                        None => off.push(address.clone()),
                    }
                })
            }
            RowId::BtProfile(p) => {
                let Some(address) = self.bt_page_device() else {
                    return;
                };
                self.store.update(move |s| {
                    let off = s.bt_profiles_off.entry(address.clone()).or_default();
                    match off.iter().position(|x| x == p.as_str()) {
                        Some(i) => {
                            off.remove(i);
                        }
                        None => off.push(p.as_str().into()),
                    }
                    if off.is_empty() {
                        s.bt_profiles_off.remove(&address);
                    }
                })
            }
            RowId::BtConnect => {
                let Some(address) = self.bt_page_device() else {
                    return;
                };
                self.bt_request(BtRequest::Connect { address });
                Ok(())
            }
            RowId::BtDisconnect => {
                let Some(address) = self.bt_page_device() else {
                    return;
                };
                self.bt_request(BtRequest::Disconnect { address });
                Ok(())
            }
            RowId::BtForget => {
                let Some(address) = self.bt_page_device() else {
                    return;
                };
                self.bt_page = None;
                let name = self
                    .bt_device(&address)
                    .map(|d| d.name.clone())
                    .unwrap_or(address.clone());
                self.bt_request(BtRequest::Forget {
                    address: address.clone(),
                });
                self.nav.close_sub_page();
                self.flash(format!("{name} forgotten"), 1);
                self.store
                    .update(move |s| s.bt_auto_connect_off.retain(|a| *a != address))
            }
            RowId::ReduceMotion => self
                .store
                .update(move |s| s.reduce_motion = !s.reduce_motion),
            RowId::ShowUiFps => self.store.update(|s| s.show_ui_fps = !s.show_ui_fps),
            // netd applies it at its next poll (within a second).
            RowId::WifiEnabled => self.store.update(move |s| s.wifi_enabled = !s.wifi_enabled),
            // btd applies it at its next poll (within a second).
            RowId::BtEnabled => self
                .store
                .update(move |s| s.bluetooth_enabled = !s.bluetooth_enabled),
            RowId::TakeOverInput => self
                .store
                .update(move |s| s.cec_take_over_input = !s.cec_take_over_input),
            RowId::WifiNetwork(ssid) => {
                self.wifi_pick(&ssid);
                Ok(())
            }
            RowId::WifiScan => {
                self.net_request(NetRequest::WifiScan);
                Ok(())
            }
            id @ (RowId::Vpn(_)
            | RowId::VpnAdd
            | RowId::VpnOpen(_)
            | RowId::VpnSwitch(_)
            | RowId::VpnAtStartup(_)
            | RowId::VpnKillSwitch(_)
            | RowId::VpnFile(_)
            | RowId::VpnField(_)
            | RowId::VpnTyped
            | RowId::VpnEdit(_)
            | RowId::VpnDropPreshared
            | RowId::VpnSaveEdit(_)
            | RowId::VpnSave { .. }) => self.vpn_activate(id),
            RowId::BtDevice(address) => {
                self.bt_page = Some(BtPage::Device(address));
                self.nav.open_sub_page();
                Ok(())
            }
            RowId::System(page) => {
                self.system_pages.truncate(self.nav.sub_depth());
                self.system_pages.push(page);
                self.nav.open_sub_page();
                // On the zone in use, or the way to it.
                let ids = self.build_rows(CAT_SYSTEM).2;
                let zone = self.store.get().time_zone.clone();
                let region = zone.as_deref().and_then(|z| z.split('/').next());
                if let Some(i) = ids.iter().position(|id| match id {
                    RowId::Zone(z) => *z == zone,
                    RowId::System(SystemPage::Region(r)) => Some(r.as_str()) == region,
                    _ => false,
                }) {
                    self.nav.settings_row = i;
                }
                Ok(())
            }
            RowId::Zone(zone) => {
                // Chosen: back to System.
                while self.nav.sub_depth() > 0 {
                    self.nav.close_sub_page();
                }
                self.store.update(move |s| s.time_zone = zone.clone())
            }
            RowId::TimeServer => {
                let request = TextRequest {
                    title: "Time server".into(),
                    subtitle: "A name or an IPv4 address, with its port if it isn't 123".into(),
                    initial: self.store.get().time_server.clone().unwrap_or_default(),
                    max_len: 260,
                    done_label: "Save".into(),
                    empty_hint: "Empty: Auto".into(),
                    layout: TextLayout::Address,
                    ..Default::default()
                };
                self.ask_text(request, TextFor::TimeServer);
                Ok(())
            }
            RowId::BtPairPage => {
                self.bt_page = Some(BtPage::Pair);
                self.nav.open_sub_page();
                Ok(())
            }
            RowId::BtPair(address) => {
                let name = self
                    .bt_device(&address)
                    .map(|d| d.name.clone())
                    .unwrap_or(address.clone());
                self.bt_request(BtRequest::Pair { address });
                self.flash(format!("Pairing with {name}…"), 1);
                Ok(())
            }
            RowId::BtScan => {
                self.bt_scan = Some(Instant::now());
                self.bt_request(BtRequest::Scan { on: true });
                Ok(())
            }
            RowId::Resolution | RowId::RefreshRate => {
                if self.display().is_none() {
                    self.flash("Display settings aren't available here", 1);
                } else if id == RowId::Resolution {
                    self.open_choice(ChoiceKind::Resolution);
                } else {
                    self.open_choice(ChoiceKind::RefreshRate);
                }
                Ok(())
            }
            RowId::RestartService(name) => {
                self.init_request(InitRequest::Restart {
                    service: name.clone(),
                });
                self.flash(format!("Restarting {name}"), 1);
                Ok(())
            }
            // The shell's power menu, on that choice: the viewer confirms.
            RowId::Restart => {
                self.app.system(SystemRequest::PowerMenu {
                    focus: tvos_app::PowerAction::Restart,
                });
                Ok(())
            }
            RowId::Poweroff => {
                self.app.system(SystemRequest::PowerMenu {
                    focus: tvos_app::PowerAction::PowerOff,
                });
                Ok(())
            }
            RowId::App(id) => {
                self.open_app_page(id);
                Ok(())
            }
            RowId::AppClearCache => {
                self.clear_app(crate::app_page::Clear::Cache);
                Ok(())
            }
            RowId::AppRollBack => {
                self.roll_back_app();
                Ok(())
            }
            // The first OK: the row asks for another (see `action`).
            RowId::AppClearLocal => {
                self.clear_armed = self.app_sub_page();
                Ok(())
            }
        };
        if let Err(e) = res {
            self.save_failed(e);
        }
    }

    // ------------------------------------------------------------ rows ----

    pub(super) fn net_rows(&self, ui: &SettingsWindow) -> (Vec<SettingRow>, Vec<RowId>) {
        let mut rows = Rows::default();
        let Some(net) = &self.net else {
            let r = rows.info("Network service", "Not running");
            r.tone = tone::DANGER;
            r.description = "netd isn't reachable, so no network is configured.".into();
            return rows.finish();
        };
        // A link's address, router, DNS...: under its status.
        let details = |rows: &mut Rows, iface: &Interface| {
            let Some(c) = &iface.ipv4 else { return };
            let mut d = vec![
                ("IP address", format!("{}/{}", c.address, c.prefix_len)),
                ("Router", c.gateway.clone().unwrap_or_else(|| "None".into())),
                (
                    "DNS",
                    if c.dns.is_empty() {
                        "None".into()
                    } else {
                        c.dns.join(", ")
                    },
                ),
                ("MAC address", iface.mac.clone()),
            ];
            if c.lease_secs > 0 {
                d.push(("Lease", format!("{} min", c.lease_secs / 60)));
            }
            for (label, value) in d {
                rows.info(label, value);
            }
        };
        let ethernet: Vec<&Interface> = net
            .interfaces
            .iter()
            .filter(|i| i.kind == LinkKind::Ethernet)
            .collect();
        let wifi_iface = net.interfaces.iter().find(|i| i.kind == LinkKind::Wifi);
        let up = |i: &&Interface| i.state == LinkState::Connected;

        // Wi-Fi first: the switch, the connection, the networks.
        match &net.wifi {
            None => {
                let r = rows.info("Wi-Fi", "No adapter");
                r.header = "WI-FI".into();
                r.icon = icon("wifi", ui);
                r.description = "This box has no Wi-Fi adapter that TV OS supports.".into();
            }
            Some(w) => {
                let want = self.store.get().wifi_enabled;
                let connected_to = match &w.state {
                    WifiState::Connected { ssid } if w.enabled => Some(ssid.clone()),
                    _ => None,
                };
                let r = rows.push(RowId::WifiEnabled, "Wi-Fi", "");
                r.kind = kind::SWITCH;
                r.on = want;
                r.header = "WI-FI".into();
                r.icon = icon("wifi", ui);
                r.busy = want != w.enabled
                    || (want && matches!(w.state, WifiState::Connecting { .. }));
                r.description = match (want, w.enabled, &w.state) {
                    (true, false, _) => "Turning on…".to_string(),
                    (false, true, _) => "Turning off…".into(),
                    (false, false, _) => "Off. Saved networks are kept.".into(),
                    (true, true, WifiState::Connected { ssid }) => format!("Connected to {ssid}"),
                    (true, true, WifiState::Connecting { ssid }) if !ssid.is_empty() => {
                        format!("Connecting to {ssid}…")
                    }
                    (true, true, WifiState::Connecting { .. }) => "Connecting…".into(),
                    (true, true, _) => "Not connected".into(),
                }
                .into();
                if want && w.enabled {
                    if let Some(ssid) = &connected_to {
                        if ethernet.iter().any(up) {
                            let r = rows.info("Ethernet is used first", "");
                            r.icon = icon("info", ui);
                            r.description = "Both are connected: while the cable is plugged in, everything goes over Ethernet. \
                                Wi-Fi stays connected and takes over if the cable is unplugged."
                                .into();
                        }
                        let signal = w
                            .networks
                            .iter()
                            .find(|n| n.connected)
                            .map(|n| signal_label(n.signal_dbm))
                            .unwrap_or("");
                        let r = rows.info(
                            "Network",
                            if signal.is_empty() {
                                ssid.clone()
                            } else {
                                format!("{ssid} · {signal}")
                            },
                        );
                        r.header = "CONNECTION".into();
                        if let Some(i) = wifi_iface {
                            if i.state == LinkState::Configuring {
                                rows.info("IP address", "Getting an address…").busy = true;
                            } else if i.state == LinkState::Failed {
                                rows.info("IP address", "No DHCP server answered").tone =
                                    tone::WARNING;
                            }
                            details(&mut rows, i);
                        }
                    }
                    for (n, net) in w.networks.iter().enumerate() {
                        let connecting =
                            matches!(&w.state, WifiState::Connecting { ssid } if *ssid == net.ssid);
                        let value = if net.connected {
                            "Connected"
                        } else if connecting {
                            "Connecting…"
                        } else if net.known {
                            "Saved"
                        } else {
                            ""
                        };
                        let r = rows.push(RowId::WifiNetwork(net.ssid.clone()), &net.ssid, value);
                        r.icon = icon("wifi", ui);
                        r.busy = connecting;
                        r.tone = if net.connected {
                            tone::SUCCESS
                        } else {
                            tone::NORMAL
                        };
                        let security = match net.security {
                            WifiSecurity::Open => "Open network (no password)",
                            WifiSecurity::Psk => "Password protected",
                            WifiSecurity::Enterprise => "Enterprise (802.1X), not supported yet",
                            WifiSecurity::Wep => "WEP, not supported",
                        };
                        r.description =
                            format!("{security} · {}", signal_label(net.signal_dbm)).into();
                        if n == 0 {
                            r.header = "NETWORKS".into();
                        }
                    }
                    let r = rows.push(
                        RowId::WifiScan,
                        "Search for networks",
                        if w.scanning { "Searching…" } else { "" },
                    );
                    r.kind = kind::ACTION;
                    r.busy = w.scanning;
                    r.icon = icon("search", ui);
                    if w.networks.is_empty() {
                        r.header = "NETWORKS".into();
                        r.description = "No networks in range yet.".into();
                    }
                }
            }
        }

        // Ethernet: each port's status, and its connection under it.
        for (n, iface) in ethernet.iter().enumerate() {
            let (status, t) = match iface.state {
                LinkState::Connected => (
                    format!(
                        "Connected · {}",
                        iface
                            .ipv4
                            .as_ref()
                            .map(|c| c.address.as_str())
                            .unwrap_or("")
                    ),
                    tone::SUCCESS,
                ),
                LinkState::Configuring => ("Getting an address…".into(), tone::NORMAL),
                LinkState::NoCarrier => ("No cable".into(), tone::NORMAL),
                LinkState::Disabled => ("Off".into(), tone::NORMAL),
                LinkState::Failed => ("No DHCP server answered".into(), tone::WARNING),
            };
            let name = if ethernet.len() > 1 {
                format!("Ethernet {}", n + 1)
            } else {
                "Ethernet".into()
            };
            let r = rows.info(&name, status);
            r.kind = kind::CARD;
            r.tone = t;
            r.icon = icon("ethernet", ui);
            r.busy = iface.state == LinkState::Configuring;
            if n == 0 {
                r.header = "ETHERNET".into();
            }
            details(&mut rows, iface);
        }
        self.vpn_row(&mut rows, ui);
        rows.finish()
    }

    pub(super) fn display_rows(&self) -> (Vec<SettingRow>, Vec<RowId>) {
        let s = self.store.get();
        let disp = self.display();
        let mut rows = Rows::default();

        let value = match (&disp, s.ui_resolution) {
            (Some(d), None) => format!("Auto · {}", d.ui_mode.size_label()),
            (Some(d), Some(_)) => d.ui_mode.size_label(),
            (None, None) => "Auto".into(),
            (None, Some((w, h))) => Mode::new(w, h, 0.0).size_label(),
        };
        let r = rows.push(RowId::Resolution, "Resolution", value);
        r.header = "PICTURE".into();
        r.description =
            "What the box and its menus run at, from the resolutions your TV offers.".into();

        let value = match (&disp, s.ui_refresh_hz) {
            (Some(d), None) => format!("Auto · {}", d.ui_mode.rate_label()),
            (Some(d), Some(_)) => d.ui_mode.rate_label(),
            (None, None) => "Auto".into(),
            (None, Some(hz)) => Mode::new(0, 0, hz).rate_label(),
        };
        rows.push(RowId::RefreshRate, "Refresh rate", value).description =
            "What the box and its menus run at. With Match content frame rate on, video switches to its own rate and comes back to this one."
                .into();

        let hdr = self.effective_hdr();
        let r = rows.push(RowId::Choice(ChoiceKind::Hdr), "HDR", hdr.label());
        r.header = "VIDEO".into();
        r.description = match hdr {
            HdrMode::Auto => "HDR only while HDR video plays. Menus stay SDR.",
            HdrMode::Off => "Never switch the TV to HDR; HDR video is tone-mapped.",
        }
        .into();
        let tone = self.store.get().tone_mapping;
        rows.push(
            RowId::Choice(ChoiceKind::ToneMapping),
            "Tone mapping",
            tone.label(),
        )
        .description = tone_mapping_description(tone).into();

        let matching = self.effective_frame_rate_matching();
        let at = disp
            .as_ref()
            .map(|d| d.ui_mode.rate_label())
            .unwrap_or_else(|| "the refresh rate above".into());
        rows.push(RowId::Choice(ChoiceKind::FrameRate), "Match content frame rate", matching.label()).description =
            match matching {
                FrameRateMatching::Always => {
                    "Switches the output to the video's frame rate, whatever it is, if the TV offers it. The screen goes black for a moment.".to_string()
                }
                FrameRateMatching::SeamlessOnly => {
                    "Follows the video's frame rate with variable refresh rate (VRR), without a blackout. Never switches modes.".to_string()
                }
                FrameRateMatching::Off => format!("Video plays at {at}, the refresh rate above."),
            }
            .into();

        if let Some(d) = &disp {
            let hdr = match (d.hdr_pq, d.hdr_hlg) {
                (true, true) => "HDR10, HLG",
                (true, false) => "HDR10",
                (false, true) => "HLG",
                _ => "SDR only",
            };
            let vrr = match (d.tv_vrr, d.vrr_capable) {
                (Some((lo, hi)), true) => format!(" · VRR {lo:.0}–{hi:.0} Hz"),
                (Some((lo, hi)), false) => {
                    format!(" · VRR {lo:.0}–{hi:.0} Hz (not usable with this GPU)")
                }
                (None, _) => " · no VRR".into(),
            };
            let r = rows.info(
                "TV",
                d.tv_name.clone().unwrap_or_else(|| d.connector.clone()),
            );
            r.header = "TV".into();
            r.description = format!(
                "{} · {} modes offered · {hdr}{vrr}",
                d.connector,
                d.offered.len()
            )
            .into();
        }

        let r = rows.info(
            "HDMI-CEC",
            match &self.cec {
                Some(CecStatus {
                    adapter: Some(a),
                    physical_address,
                    ..
                }) => {
                    format!(
                        "{a} · {}",
                        physical_address
                            .clone()
                            .unwrap_or_else(|| "no address".into())
                    )
                }
                Some(_) => "No CEC adapter".into(),
                None => "Service not running".into(),
            },
        );
        if disp.is_none() {
            r.header = "TV".into();
        }
        r.description = "The link that lets the TV's remote and power reach the box.".into();
        let r = rows.push(RowId::TakeOverInput, "Wake switches TV input", "");
        r.kind = kind::SWITCH;
        r.on = s.cec_take_over_input;
        r.description = "When the box wakes, also switch the TV to this input.".into();
        rows.finish()
    }

    // ----------------------------------------------------------- sound ----

    /// The Bluetooth sub-page open, while it is.
    pub(super) fn bt_sub_page(&self) -> Option<BtPage> {
        self.bt_page
            .clone()
            .filter(|_| self.nav.sub_depth() > 0 && self.nav.settings_cat == CAT_DEVICES)
    }

    /// The paired device whose page is open, while it is.
    pub(super) fn bt_page_device(&self) -> Option<String> {
        match self.bt_sub_page() {
            Some(BtPage::Device(address)) => Some(address),
            _ => None,
        }
    }

    /// The audio device whose page is open, while it is.
    pub(super) fn sub_page_device(&self) -> Option<String> {
        self.audio_page
            .clone()
            .filter(|_| self.nav.sub_depth() > 0 && self.nav.settings_cat == CAT_SOUND)
    }

    /// Sound > Disabled devices is on screen (not a device's page over it).
    pub(super) fn disabled_list_open(&self) -> bool {
        self.disabled_page
            && self.audio_page.is_none()
            && self.nav.sub_depth() > 0
            && self.nav.settings_cat == CAT_SOUND
    }

    /// Focus on audio device `id`'s row, wherever it is now (it moves to
    /// Disabled devices when disabled, and back when used again); on
    /// Sound, Disabled devices if it went there.
    pub(super) fn focus_device_row(&mut self, id: &str) {
        let ids = self.build_rows(self.nav.settings_cat).2;
        let row = ids
            .iter()
            .position(|x| matches!(x, RowId::AudioDevice(d) if d == id))
            .or_else(|| ids.iter().position(|x| *x == RowId::DisabledDevices));
        if let Some(i) = row {
            self.nav.settings_row = i;
        }
    }

    /// Every audio device the box knows (`outputs::device_list`).
    pub(super) fn audio_device_list(&self) -> Vec<(String, String, Option<&AudioOutput>)> {
        tvos_settings::outputs::device_list(self.store.get(), self.audio.as_ref())
    }

    /// Make device `index` of `audio_device_list()` the audio output
    /// (`None`: Auto).
    /// A Bluetooth device that isn't connected is connected too: sound goes
    /// to it as soon as it is.
    pub(super) fn set_audio_output(&mut self, index: Option<usize>) -> std::io::Result<()> {
        // (id, name, connected)
        let dev = index.and_then(|i| {
            self.audio_device_list()
                .get(i)
                .map(|d| (d.0.clone(), d.1.clone(), d.2.is_some()))
        });
        if let Some((id, name, false)) = &dev {
            if let (Some(Ok(())), Some(address)) = (
                self.bt_audio_connectable(id),
                tvos_settings::outputs::bt_address(id),
            ) {
                self.bt_request(BtRequest::Connect {
                    address: address.to_string(),
                });
                self.flash(format!("Connecting to {name}…"), 1);
            }
        }
        let id = dev.map(|d| d.0);
        self.store.update(move |s| s.audio_output = id.clone())
    }

    /// The name audio device `id` gives itself: what it reports while
    /// connected, else what it last reported.
    pub(super) fn audio_reported_name(&self, id: &str) -> String {
        match self
            .audio
            .as_ref()
            .and_then(|a| a.outputs.iter().find(|o| o.id == id))
        {
            Some(o) => o.name.clone(),
            None => self.store.get().audio_device(id).name,
        }
    }

    /// Change the open device's settings.
    pub(super) fn update_audio_device(
        &mut self,
        f: impl Fn(&mut tvos_settings::AudioDevice) + Send + 'static,
    ) -> std::io::Result<()> {
        let Some(id) = self.audio_page.clone() else {
            return Ok(());
        };
        self.store.update(move |s| {
            let mut d = s.audio_device(&id);
            f(&mut d);
            s.audio_devices.insert(id.clone(), d);
        })
    }

    pub(super) fn sound_rows(&self, ui: &SettingsWindow) -> (Vec<SettingRow>, Vec<RowId>) {
        let s = self.store.get();
        let list = self.audio_device_list();
        let disabled = tvos_settings::outputs::disabled_list(s, self.audio.as_ref());
        let active = self.audio.as_ref().and_then(|a| a.active.clone());
        let mut rows = Rows::default();
        if list.is_empty() {
            rows.info("No audio device", "").description = if disabled.is_empty() {
                "Connect a TV or AV receiver over HDMI, or a USB headset or DAC. Each one keeps its own settings."
            } else {
                "Every device here is disabled. Connect another one, or use a disabled one again."
            }
            .into();
        } else {
            let name_of = |id: &str| list.iter().find(|d| d.0 == id).map(|d| d.1.clone());
            let value = match (&s.audio_output, &active) {
                (None, Some(a)) => format!("Auto · {}", name_of(a).unwrap_or_default()),
                (None, None) => "Auto".into(),
                (Some(p), a) if a.as_ref() == Some(p) => name_of(p).unwrap_or_default(),
                (Some(p), _) => format!(
                    "{} (not connected)",
                    name_of(p).unwrap_or_else(|| "A device".into())
                ),
            };
            rows.push(
                RowId::Choice(ChoiceKind::AudioOutput),
                "Audio output",
                value,
            )
            .description = "Where sound goes. Auto: the device plugged in last.".into();
        }
        for (i, d) in list.iter().enumerate() {
            let status = match d.2 {
                Some(_) if active.as_ref() == Some(&d.0) => "In use",
                Some(_) => "Connected",
                None => "Not connected",
            };
            let r = self.sound_device_row(&mut rows, d, status, ui);
            if i == 0 {
                r.header = "DEVICES".into();
            }
        }
        if !disabled.is_empty() {
            let r = rows.push(
                RowId::DisabledDevices,
                "Disabled devices",
                disabled.len().to_string(),
            );
            r.header = " ".into();
            r.description = "Devices you disabled. Open one to use it again.".into();
        }
        rows.finish()
    }

    /// Sound > Disabled devices.
    pub(super) fn disabled_rows(&self, ui: &SettingsWindow) -> (Vec<SettingRow>, Vec<RowId>) {
        let disabled = tvos_settings::outputs::disabled_list(self.store.get(), self.audio.as_ref());
        let mut rows = Rows::default();
        if disabled.is_empty() {
            rows.info("No disabled device", "").description =
                "Every device is in use again.".into();
        }
        for d in &disabled {
            self.sound_device_row(
                &mut rows,
                d,
                if d.2.is_some() {
                    "Connected"
                } else {
                    "Not connected"
                },
                ui,
            );
        }
        rows.finish()
    }

    /// A device on the Sound page: its name, `status` and what its
    /// settings make of it.
    fn sound_device_row<'r>(
        &self,
        rows: &'r mut Rows,
        d: &tvos_settings::outputs::Device,
        status: &str,
        ui: &SettingsWindow,
    ) -> &'r mut SettingRow {
        let (id, name, out) = d;
        let dev = self.store.get().audio_device(id);
        let mut summary = vec![dev.surround.label().to_string()];
        // From the saved settings, so a change shows at once (audiod
        // reports it on its next scan).
        if let Some(o) = out.filter(|_| dev.surround == SurroundMode::Auto) {
            let on: Vec<&str> = o
                .supported_passthrough
                .iter()
                .filter(|f| !dev.passthrough_off.contains(f))
                .map(|f| tvos_settings::labels::passthrough_short(f))
                .collect();
            if !on.is_empty() {
                summary.push(format!("passes through {}", on.join(", ")));
            }
        }
        if dev.pcm_rate != 0 {
            summary.push(tvos_settings::labels::rate(dev.pcm_rate));
        }
        if dev.pcm_bits != 0 {
            summary.push(pcm_bits_label(dev.pcm_bits));
        }
        if dev.pcm_channels != 0 && dev.surround != SurroundMode::Stereo {
            summary.push(format!(
                "up to {}",
                tvos_settings::labels::channels(dev.pcm_channels)
            ));
        }
        if dev.delay_ms != 0 {
            summary.push(format!("delay {}", delay_label(dev.delay_ms)));
        }
        let r = rows.push(RowId::AudioDevice(id.clone()), name, status);
        r.icon = icon(
            if id.starts_with("hdmi:") {
                "tv"
            } else {
                "volume"
            },
            ui,
        );
        r.description = summary.join(" · ").into();
        r
    }

    /// The codec Auto picks among `codecs` (bluetooth.toml's order).
    pub(super) fn bt_auto_codec(&self, codecs: &[String]) -> Option<String> {
        let policy = tvos_policy::BluetoothPolicy::load().ok()?;
        policy.auto_codec(codecs).cloned()
    }

    /// One device's own settings page.
    pub(super) fn audio_device_rows(&self, id: &str) -> (Vec<SettingRow>, Vec<RowId>) {
        let s = self.store.get();
        let dev = s.audio_device(id);
        let out = self
            .audio
            .as_ref()
            .and_then(|a| a.outputs.iter().find(|o| o.id == id));
        let in_use = self
            .audio
            .as_ref()
            .is_some_and(|a| a.active.as_deref() == Some(id));
        let mut rows = Rows::default();

        // The device's id says how it is connected (audiod's prefixes).
        let connection = match id.split(':').next() {
            Some("hdmi") => "HDMI",
            Some("analog") => "Analog",
            Some("bt") => "Bluetooth",
            _ => "USB",
        };
        let value = match (out, in_use) {
            (Some(_), true) => format!("{connection} · in use"),
            (Some(_), false) => format!("{connection} · connected"),
            (None, _) => "Not connected".into(),
        };
        rows.info("Connection", value).description = match out {
            Some(o) => format!("Takes up to {} channels of PCM.", o.device_max_channels),
            None => "These settings apply when it's plugged in again.".into(),
        }
        .into();
        let reported = self.audio_reported_name(id);
        let r = rows.push(RowId::DeviceRename, "Name", s.audio_name(id, &reported));
        r.description = match &dev.display_name {
            Some(_) => format!("Its own name: {reported}"),
            None => "Give it a name of your own.".into(),
        }
        .into();

        // Bluetooth: how sound gets there (decision 0021).
        let bt = out.filter(|o| o.kind == OutputKind::Bluetooth && !o.codecs.is_empty());
        if let Some(o) = bt {
            let now = o.codec.clone().unwrap_or_default();
            let chosen = dev
                .codec
                .as_ref()
                .filter(|c| o.codecs.iter().any(|x| x.eq_ignore_ascii_case(c)));
            let value = match chosen {
                Some(c) => c.clone(),
                None => format!("Auto · {now}"),
            };
            let r = rows.push(RowId::Choice(ChoiceKind::Codec), "Codec", value);
            r.header = "SOUND".into();
            r.description =
                format!("In use: {now}. This device takes {}.", o.codecs.join(", ")).into();
        }
        let r = rows.push(
            RowId::Choice(ChoiceKind::Surround),
            "Surround sound",
            dev.surround.label(),
        );
        if bt.is_none() {
            r.header = "SOUND".into();
        }
        r.description = surround_description(dev.surround).into();

        rows.push(
            RowId::Choice(ChoiceKind::AudioDelay),
            "Audio delay",
            delay_label(dev.delay_ms),
        )
        .description =
            "Lip sync for this device: sound later (+) or earlier (−) than the picture.".into();

        // PCM, for a device that gets decoded sound only: what it gets.
        // From the saved settings, so a change shows at once.
        if let Some(o) = out {
            let passes = dev.surround == SurroundMode::Auto
                && o.supported_passthrough
                    .iter()
                    .any(|f| !dev.passthrough_off.contains(f));
            if !passes {
                Self::pcm_rows(&mut rows, &dev, o);
            }
        }

        match out {
            Some(o) if !o.supported_passthrough.is_empty() => {
                for (i, f) in o.supported_passthrough.iter().enumerate() {
                    let r = rows.push(
                        RowId::DevicePassthrough(f.clone()),
                        tvos_settings::labels::passthrough_full(f),
                        "",
                    );
                    if i == 0 {
                        r.header = "PASSTHROUGH".into();
                    }
                    r.kind = kind::SWITCH;
                    r.on = dev.surround == SurroundMode::Auto && !dev.passthrough_off.contains(f);
                    // What on/off means is said once, by the section's first row.
                    r.description = if dev.surround != SurroundMode::Auto {
                        format!("Off while Surround sound is {}.", dev.surround.label()).into()
                    } else if i == 0 {
                        "On: sent untouched for the device to decode. Off: decoded here.".into()
                    } else {
                        "".into()
                    };
                }
            }
            Some(_) => {
                let r = rows.info("Passthrough", "None");
                r.header = "PASSTHROUGH".into();
                r.description = "This device decodes no compressed formats that audio-formats.toml allows: everything is decoded here.".into();
            }
            None => {
                let r = rows.info("Passthrough", "Shown when connected");
                r.header = "PASSTHROUGH".into();
                r.description = "The formats come from the device itself.".into();
            }
        }

        let r = if dev.disabled {
            let r = rows.push(RowId::DeviceEnabled, "Use this device again", "");
            r.description =
                "Disabled: sound never goes here, and it's hidden from Sound and Quick settings."
                    .into();
            r
        } else {
            let r = rows.push(RowId::DeviceEnabled, "Disable this device", "");
            r.tone = tone::DANGER;
            r.description = "Sound never goes here, and it's hidden from Sound and Quick settings. Kept in Sound > Disabled devices.".into();
            r
        };
        r.header = " ".into();
        r.kind = kind::ACTION;
        let r = rows.push(RowId::DeviceForget, "Forget this device", "");
        r.kind = kind::ACTION;
        r.tone = tone::DANGER;
        r.description =
            "Removes its settings. It starts with the defaults when it's plugged in again.".into();
        rows.finish()
    }

    /// Sample rate, bit depth and channels of a device's PCM. A setting the
    /// device offers one value for is shown, not offered.
    fn pcm_rows(rows: &mut Rows, dev: &tvos_settings::AudioDevice, o: &AudioOutput) {
        let only = |v: &[u32]| (v.len() <= 1).then(|| v.first().copied()).flatten();
        let only_one = "The only one this device takes.";

        let rate = pcm_effective(dev.pcm_rate, &o.pcm_rates);
        let r = match only(&o.pcm_rates) {
            Some(r) => {
                let row = rows.info("Sample rate", tvos_settings::labels::rate(r));
                row.description = only_one.into();
                row
            }
            None => {
                let row = rows.push(
                    RowId::Choice(ChoiceKind::PcmRate),
                    "Sample rate",
                    pcm_rate_label(rate),
                );
                row.description = pcm_rate_description(rate).into();
                row
            }
        };
        r.header = "PCM".into();

        let bits = pcm_effective(dev.pcm_bits, &o.pcm_bits);
        match only(&o.pcm_bits) {
            Some(b) => rows.info("Bit depth", pcm_bits_label(b)).description = only_one.into(),
            None => {
                rows.push(
                    RowId::Choice(ChoiceKind::PcmBits),
                    "Bit depth",
                    pcm_bits_label(bits),
                )
                .description = pcm_bits_description(bits).into()
            }
        }

        let channels = pcm_effective(dev.pcm_channels, &o.pcm_channels);
        let max = o.pcm_channels.last().copied().unwrap_or(2);
        if dev.surround == SurroundMode::Stereo {
            rows.info("Channels", "Stereo").description = "Set by Surround sound.".into();
        } else if o.pcm_channels.len() <= 1 {
            rows.info("Channels", tvos_settings::labels::channels(max))
                .description = only_one.into();
        } else {
            rows.push(
                RowId::Choice(ChoiceKind::PcmChannels),
                "Channels",
                pcm_channels_label(channels),
            )
            .description = match channels {
                0 => format!(
                    "As many as the content has, up to {}.",
                    tvos_settings::labels::channels(max)
                ),
                c => format!(
                    "Up to {}: content with more channels is mixed down.",
                    tvos_settings::labels::channels(c)
                ),
            }
            .into();
        }
    }

    pub(super) fn system_rows(&self) -> (Vec<SettingRow>, Vec<RowId>) {
        let mut rows = Rows::default();
        rows.info("Version", format!("TV OS {}", env!("CARGO_PKG_VERSION")))
            .header = "ABOUT".into();
        rows.info("Kernel", self.kernel.as_str());
        let up = std::fs::read_to_string("/proc/uptime")
            .ok()
            .and_then(|s| {
                s.split_whitespace()
                    .next()
                    .and_then(|v| v.parse::<f64>().ok())
            })
            .unwrap_or(0.0) as u64;
        rows.info("Uptime", format!("{}h {:02}m", up / 3600, (up / 60) % 60));

        let zone = self.store.get().time_zone.clone();
        let r = rows.push(
            RowId::System(SystemPage::Zones),
            "Time zone",
            zone.as_deref().map_or("UTC".into(), zones::city),
        );
        r.header = "CLOCK".into();
        if zone.is_none() {
            r.description = "Choose yours for the right time here.".into();
        }
        if let Some(c) = self.net.as_ref().and_then(|n| n.clock.as_ref()) {
            let (value, what) = match (&c.server, &c.error) {
                (Some(_), None) => ("Set from the network", String::new()),
                (Some(_), Some(e)) => ("Set from the network", format!("Last try: {e}.")),
                (None, _) => (
                    "Not checked yet",
                    "If it is wrong, apps can't use secure (HTTPS) servers.".into(),
                ),
            };
            rows.info("Time", value).description = what.into();
        }

        let minutes = self.store.get().screen_saver_minutes;
        let saver = if minutes == 0 {
            "Never".to_string()
        } else {
            format!("After {minutes} min")
        };
        rows.push(
            RowId::Choice(ChoiceKind::ScreenSaver),
            "Screen saver",
            saver,
        )
        .header = "STANDBY".into();

        let button = self.store.get().power_button.label();
        rows.push(
            RowId::Choice(ChoiceKind::PowerButton),
            "Power button",
            button,
        )
        .header = "POWER".into();
        let r = rows.push(RowId::Restart, "Restart", "");
        r.kind = kind::ACTION;
        let r = rows.push(RowId::Poweroff, "Power off", "");
        r.kind = kind::ACTION;
        r.tone = tone::DANGER;
        // Last: nobody needs it every day.
        let r = rows.push(RowId::System(SystemPage::Advanced), "Advanced", "");
        r.header = "MORE".into();
        r.description = "Time server".into();
        rows.finish()
    }

    /// The page of System that is open, if one is.
    fn system_page(&self) -> Option<SystemPage> {
        let depth = self.nav.sub_depth();
        (self.nav.settings_cat == CAT_SYSTEM && depth > 0)
            .then(|| self.system_pages.get(depth - 1).cloned())
            .flatten()
    }

    /// System > Time zone: the regions, and one region's cities.
    fn zone_rows(&self, region: Option<&str>) -> (Vec<SettingRow>, Vec<RowId>) {
        let mut rows = Rows::default();
        let all = self.zones.get_or_init(zones::list);
        let used = self.store.get().time_zone.clone();
        let Some(region) = region else {
            let r = rows.push(RowId::Zone(None), "UTC", "");
            r.kind = kind::ACTION;
            if used.is_none() {
                r.value = "In use".into();
                r.tone = tone::SUCCESS;
            }
            let mut regions: Vec<&str> = all.iter().map(|z| z.region()).collect();
            regions.dedup();
            for (i, name) in regions.into_iter().enumerate() {
                let city = used
                    .as_deref()
                    .filter(|z| z.split('/').next() == Some(name))
                    .map(zones::city);
                let page = RowId::System(SystemPage::Region(name.into()));
                let r = rows.push(page, name, city.unwrap_or_default());
                if i == 0 {
                    r.header = "REGIONS".into();
                }
            }
            return rows.finish();
        };
        for z in all.iter().filter(|z| z.region() == region) {
            let r = rows.push(RowId::Zone(Some(z.id.clone())), &z.city(), "");
            r.kind = kind::ACTION;
            r.description = z.country.as_str().into();
            if used.as_ref() == Some(&z.id) {
                r.value = "In use".into();
                r.tone = tone::SUCCESS;
            }
        }
        rows.finish()
    }

    /// System > Advanced: what hardly anyone needs to change.
    fn advanced_rows(&self) -> (Vec<SettingRow>, Vec<RowId>) {
        let mut rows = Rows::default();
        let chosen = self.store.get().time_server.clone();
        let clock = self.net.as_ref().and_then(|n| n.clock.clone());
        let r = rows.push(
            RowId::TimeServer,
            "Time server",
            chosen.as_deref().unwrap_or("Auto"),
        );
        r.header = "CLOCK".into();
        let which = match chosen {
            Some(_) => "The only one asked for the time.",
            None => "The router's if it gives one, else public ones.",
        };
        let result = match clock {
            Some(ClockStatus { error: Some(e), .. }) => format!(" {e}."),
            Some(ClockStatus {
                server: Some(s), ..
            }) => format!(" Set by {s}."),
            Some(_) => " Not answered yet.".into(),
            None => String::new(),
        };
        r.description = format!("{which}{result}").into();
        rows.finish()
    }

    /// Settings > Apps: every app, where it comes from and what it opens;
    /// then the folders that hold no app the system could load.
    pub(super) fn app_rows(&self, ui: &SettingsWindow) -> (Vec<SettingRow>, Vec<RowId>) {
        use tvos_app::AppSource;
        let mut rows = Rows::default();
        if self.apps.is_empty() {
            let r = rows.info("No apps", "");
            r.description = "The system hasn't listed any app yet.".into();
            return rows.finish();
        }
        for (source, header, origin) in [
            (AppSource::System, "SYSTEM APPS", "Comes with TV OS"),
            (AppSource::Sandboxed, "SANDBOXED APPS", "Signed, sandboxed"),
            (AppSource::Installed, "INSTALLED APPS", "Installed"),
        ] {
            let list: Vec<&tvos_app::AppInfo> =
                self.apps.iter().filter(|a| a.source == source).collect();
            if list.is_empty() && source == AppSource::Sandboxed {
                continue;
            }
            if list.is_empty() {
                let r = rows.info("None installed", "");
                r.header = header.into();
                r.description =
                    "Apps put in /data/apps show here, each in its own folder with its app.toml."
                        .into();
                continue;
            }
            for (n, a) in list.iter().enumerate() {
                let r = match &a.error {
                    Some(e) => {
                        let r = rows.info(&a.name, "Not loaded");
                        r.tone = tone::DANGER;
                        r.description = format!("{e}. {}", a.dir).into();
                        r
                    }
                    None => {
                        let r = rows.push(
                            RowId::App(a.id.clone()),
                            &a.name,
                            format!("Version {}", a.version),
                        );
                        // The rest is on its page.
                        let mut parts = vec![format!("{origin} · {}", a.id)];
                        if a.running {
                            parts.push("Open now".into());
                        }
                        r.description = parts.join(" · ").into();
                        match self.app_icon(a.icon.as_deref(), crate::app_page::ROW_ICON) {
                            Some(p) => {
                                r.has_picture = true;
                                r.picture = p;
                            }
                            None => r.icon = icon("grid", ui),
                        }
                        r
                    }
                };
                if n == 0 {
                    r.header = header.into();
                }
            }
        }
        rows.finish()
    }

    /// Diagnostics, after what the devices report: init's services, each
    /// restartable.
    fn service_rows(&self, rows: &mut Rows) {
        match &self.init_services {
            Some(list) => {
                for (n, svc) in list.iter().enumerate() {
                    let (value, t) = match (svc.running, svc.restarts) {
                        (true, 0) => ("Running".to_string(), tone::SUCCESS),
                        (true, r) => (format!("Running · restarted {r}×"), tone::WARNING),
                        (false, _) => ("Stopped".to_string(), tone::DANGER),
                    };
                    let r = rows.push(RowId::RestartService(svc.name.clone()), &svc.name, value);
                    r.tone = t;
                    r.description = "OK restarts this service.".into();
                    if n == 0 {
                        r.header = "SERVICES".into();
                    }
                }
            }
            None => rows.info("Services", "init isn't reachable").header = "SERVICES".into(),
        }
    }

    /// Remotes & devices, after Bluetooth: every input device read with
    /// the profile it uses, the profiles, and the keyboard layout.
    fn input_rows(&self, rows: &mut Rows) {
        use tvos_input::{Bus, DeviceKind};
        let layout = self.keyboard_layout().label();

        let cec = self.cec.as_ref().and_then(|c| c.adapter.as_ref());
        match &self.input_devices {
            None => {
                let r = rows.info("Desktop window", "Keyboard · host layout");
                r.header = "DEVICES".into();
                r.description =
                    "Keys come from the window, typed in the computer's own layout.".into();
            }
            Some(devices) if devices.is_empty() && cec.is_none() => {
                let r = rows.info("No devices", "");
                r.header = "DEVICES".into();
                r.description = "Plug in a USB remote, keyboard or controller, or pair one with Bluetooth above.".into();
            }
            Some(devices) => {
                let mut header = Some("DEVICES");
                for d in devices {
                    let profile = match d.kind {
                        DeviceKind::Keyboard => format!("Keyboard · {layout}"),
                        DeviceKind::Gamepad => "Controller buttons".into(),
                        DeviceKind::Remote => "Remote buttons".into(),
                    };
                    let bus = match d.bus {
                        Bus::Usb => "USB",
                        Bus::Bluetooth => "Bluetooth",
                        Bus::BuiltIn => "Built in",
                        Bus::Virtual => "Virtual",
                        Bus::Other => "Other connection",
                    };
                    let kind = match d.kind {
                        DeviceKind::Keyboard => "Keyboard",
                        DeviceKind::Gamepad => "Game controller",
                        DeviceKind::Remote => "Remote",
                    };
                    let r = rows.info(&d.name, profile);
                    if let Some(h) = header.take() {
                        r.header = h.into();
                    }
                    r.description = format!("{kind} · {bus}").into();
                }
                if let Some(adapter) = cec {
                    let r = rows.info("TV remote", "Remote over HDMI-CEC");
                    if let Some(h) = header.take() {
                        r.header = h.into();
                    }
                    r.description = format!("Keys the TV forwards, through {adapter}.").into();
                }
            }
        }

        let r = rows.info("Remotes", "Remote buttons");
        r.header = "BUTTONS".into();
        r.description = "Navigation and media buttons, from policy/keymaps/evdev.toml. USB remotes work as soon as they're plugged in.".into();
        let r = rows.info("Game controllers", "Controller buttons");
        r.description =
            "D-pad, hat and left stick move; buttons from policy/keymaps/gamepad.toml.".into();

        let r = rows.push(
            RowId::Choice(ChoiceKind::KeyboardLayout),
            "Keyboard layout",
            layout,
        );
        r.header = "KEYBOARD".into();
        r.description = "For every physical keyboard, USB or Bluetooth.".into();
    }

    /// Title, rows and row actions for a category.
    pub(super) fn build_rows(&self, cat: usize) -> (String, Vec<SettingRow>, Vec<RowId>) {
        let title = match (
            self.sub_page_device().filter(|_| cat == CAT_SOUND),
            self.bt_sub_page().filter(|_| cat == CAT_DEVICES),
        ) {
            (Some(id), _) => self.store.get().audio_name(&id, ""),
            (_, Some(BtPage::Device(address))) => self
                .bt_device(&address)
                .map(|d| d.name.clone())
                .unwrap_or(address),
            (_, Some(BtPage::Pair)) => "Pair a new device".into(),
            _ if cat == CAT_SYSTEM && self.system_page().is_some() => match self.system_page() {
                Some(SystemPage::Region(r)) => r,
                Some(SystemPage::Zones) => "Time zone".into(),
                _ => "Advanced".into(),
            },
            _ if cat == CAT_APPS && self.app_sub_page().is_some() => self
                .app_sub_page()
                .and_then(|id| {
                    self.apps
                        .iter()
                        .find(|a| a.id == id)
                        .map(|a| a.name.clone())
                })
                .unwrap_or_default(),
            _ if cat == CAT_NETWORK && self.vpn_page().is_some() => {
                self.vpn_title(self.vpn_page().expect("open"))
            }
            _ if cat == CAT_SOUND && self.disabled_list_open() => "Disabled devices".into(),
            _ => CATEGORIES[cat].0.to_string(),
        };
        let Some(ui) = self.ui.upgrade() else {
            return (title, vec![], vec![]);
        };
        let (rows, ids) = match cat {
            CAT_NETWORK => match self.vpn_page() {
                Some(p) => self.vpn_rows(p, &ui),
                None => self.net_rows(&ui),
            },
            CAT_DISPLAY => self.display_rows(),
            CAT_SOUND => match self.sub_page_device() {
                Some(id) => self.audio_device_rows(&id),
                None if self.disabled_list_open() => self.disabled_rows(&ui),
                None => self.sound_rows(&ui),
            },
            CAT_DEVICES => match self.bt_sub_page() {
                Some(BtPage::Device(address)) => self.bt_device_rows(&address),
                Some(BtPage::Pair) => self.bt_pair_rows(&ui),
                None => self.devices_rows(&ui),
            },
            CAT_ACCESSIBILITY => {
                let mut rows = Rows::default();
                let r = rows.push(RowId::ReduceMotion, "Reduce motion", "");
                r.kind = kind::SWITCH;
                r.on = self.store.get().reduce_motion;
                r.description = "Crossfades only: no scaling or sliding.".into();
                rows.finish()
            }
            CAT_DIAGNOSTICS => {
                let display = self.display();
                let mut rows = Rows::default();
                let r = rows.push(RowId::ShowUiFps, "Show UI frame rate", "");
                r.kind = kind::SWITCH;
                r.on = self.store.get().show_ui_fps;
                r.description = "Show how many frames per second the interface draws, including during playback.".into();
                let lines = crate::diagnostics::display_lines(display.as_deref())
                    .into_iter()
                    .chain(crate::diagnostics::decoder_lines(self.decoders.as_deref()))
                    .chain(crate::diagnostics::audio_lines(self.audio.as_ref()))
                    .chain(crate::diagnostics::bt_lines(self.bt.as_ref()))
                    .chain(crate::diagnostics::battery_lines(&self.all_batteries()));
                for l in lines {
                    let r = rows.info(&l.label, l.value);
                    r.header = l.header.into();
                    r.description = l.description.into();
                    r.tone = l.tone;
                }
                self.service_rows(&mut rows);
                rows.finish()
            }
            CAT_SYSTEM => match self.system_page() {
                Some(SystemPage::Advanced) => self.advanced_rows(),
                Some(SystemPage::Zones) => self.zone_rows(None),
                Some(SystemPage::Region(r)) => self.zone_rows(Some(&r)),
                None => self.system_rows(),
            },
            CAT_APPS => match self.app_sub_page() {
                Some(id) => self.app_page_rows(&id),
                None => self.app_rows(&ui),
            },
            _ => (vec![], vec![]),
        };
        (title, rows, ids)
    }
}
