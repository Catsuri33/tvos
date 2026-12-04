use super::*;

/// Settings with several values, each shown on the Choice screen.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum ChoiceKind {
    Hdr,
    ToneMapping,
    FrameRate,
    /// The open audio device's settings.
    Surround,
    AudioDelay,
    PcmRate,
    PcmBits,
    PcmChannels,
    /// The open Bluetooth device's A2DP codec.
    Codec,
    /// Which device sound goes to.
    AudioOutput,
    ScreenSaver,
    KeyboardLayout,
    Resolution,
    RefreshRate,
    /// What to do with a saved or connected Wi-Fi network.
    Wifi(String),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum ChoiceValue {
    Hdr(HdrMode),
    ToneMapping(ToneMapping),
    FrameRate(FrameRateMatching),
    Surround(SurroundMode),
    AudioDelay(i32),
    /// PCM settings; 0 = Auto.
    PcmRate(u32),
    PcmBits(u32),
    PcmChannels(u32),
    /// None = Auto; else an index in the open device's `codecs`.
    Codec(Option<usize>),
    /// None = Auto; else an index in `audio_device_list()`.
    AudioOutput(Option<usize>),
    ScreenSaver(u32),
    KeyboardLayout(KeyboardLayout),
    /// The UI mode: the settings to save (None = Auto) and the TV's mode
    /// they give.
    UiMode { size: Option<(u32, u32)>, hz: Option<f64>, mode: Mode },
    WifiConnect,
    WifiDisconnect,
    WifiForget,
}

#[derive(Debug, Clone)]
pub(super) struct ChoiceOption {
    pub(super) label: String,
    pub(super) description: String,
    /// Why it can't be chosen here; shown instead of the description.
    pub(super) unavailable: Option<String>,
    pub(super) value: ChoiceValue,
}

pub(super) struct ChoicePage {
    pub(super) title: String,
    pub(super) intro: String,
    pub(super) options: Vec<ChoiceOption>,
    /// The option in effect (unavailable saved values show as their fallback).
    pub(super) current: usize,
}

/// Choice screen geometry, matching ui/choice.slint.
/// A page's options for the window. `descriptions`: the Choice screen
/// shows what each option does; the quick settings list only why one
/// can't be chosen.
pub(super) fn choice_rows(page: &ChoicePage, descriptions: bool) -> Vec<ChoiceRow> {
    page.options
        .iter()
        .enumerate()
        .map(|(i, o)| ChoiceRow {
            label: o.label.as_str().into(),
            description: match &o.unavailable {
                Some(why) => why.as_str().into(),
                None if descriptions => o.description.as_str().into(),
                None => "".into(),
            },
            available: o.unavailable.is_none(),
            selected: i == page.current,
        })
        .collect()
}

pub(super) const CHOICE_VIEWPORT: f32 = 1080.0 - 184.0;
pub(super) fn choice_row_height(o: &ChoiceOption) -> f32 {
    if o.description.is_empty() && o.unavailable.is_none() { 72.0 } else { 96.0 }
}

/// A resolution or refresh-rate change waiting for "Keep".
#[derive(Debug, Clone)]
pub(super) struct ModeConfirm {
    pub(super) previous: Mode,
    pub(super) new_mode: Mode,
    /// Settings to save if kept (None = Auto): resolution, refresh rate.
    pub(super) new_size: Option<(u32, u32)>,
    pub(super) new_hz: Option<f64>,
    pub(super) deadline: Instant,
}

/// How long "Keep this refresh rate?" waits before going back.
pub(super) const MODE_CONFIRM_SECS: u64 = 15;

pub(super) const SCREEN_SAVER_STEPS: [u32; 5] = [0, 5, 10, 30, 60];

/// A mode change in words: the rate alone when only it changes ("50 Hz"),
/// else the whole mode ("2160p 60 Hz").
pub(super) fn mode_change_label(from: Mode, to: Mode) -> String {
    if from.size() == to.size() { to.rate_label() } else { to.label() }
}

impl Shell {
    // -------------------------------------------------------- choices ----

    /// Why HDR "Auto" can't work on this TV, if it can't.
    pub(super) fn hdr_unavailable(&self) -> Option<String> {
        let d = self.display()?;
        if !d.hdr_pq && !d.hdr_hlg {
            return Some("Your TV doesn't accept HDR: it reports neither HDR10 nor HLG.".into());
        }
        if !d.hdr_metadata {
            return Some(format!("Your TV accepts HDR, but the GPU driver ({}) can't send HDR on this output.", d.driver));
        }
        if d.max_bpc.is_none_or(|(_, max)| max < 10) {
            return Some("Your TV accepts HDR, but this output can't send 10 bits per colour.".into());
        }
        None
    }

    /// Why a frame-rate matching option can't work with this TV and GPU.
    pub(super) fn frame_rate_unavailable(&self, m: FrameRateMatching) -> Option<String> {
        let disp = self.display();
        match m {
            FrameRateMatching::Always => {
                let d = disp?;
                let choices = tvos_display::modes::rates_at(&d.offered, d.ui_mode.size());
                (choices.len() <= 1).then(|| {
                    format!(
                        "Your TV offers only {} at {}, so there is no other rate to switch to.",
                        d.ui_mode.rate_label(),
                        d.ui_mode.size_label()
                    )
                })
            }
            FrameRateMatching::SeamlessOnly => {
                if !self.display_policy.as_ref().is_some_and(|p| p.refresh_matching.vrr) {
                    return Some("Turned off for this box in display-modes.toml.".into());
                }
                let Some(d) = disp else { return Some("No display is owned in this mode.".into()) };
                match (d.tv_vrr, d.vrr_capable) {
                    (_, true) if d.vrr().is_some() => None,
                    (None, _) => Some("Your TV doesn't report variable refresh rate (VRR).".into()),
                    (Some((lo, hi)), _) => Some(format!(
                        "Your TV supports VRR ({lo:.0}–{hi:.0} Hz), but the GPU driver can't drive it on this output."
                    )),
                }
            }
            FrameRateMatching::Off => None,
        }
    }

    /// The matching setting as it applies here: a saved option that can't
    /// work with this TV and GPU behaves, and shows, as Off. It stays saved
    /// for when the box is back on a TV and GPU where it works.
    pub(super) fn effective_frame_rate_matching(&self) -> FrameRateMatching {
        let m = self.store.get().match_frame_rate;
        if self.frame_rate_unavailable(m).is_some() { FrameRateMatching::Off } else { m }
    }

    /// HDR as it applies here: Auto on a TV without HDR is Off.
    pub(super) fn effective_hdr(&self) -> HdrMode {
        match self.store.get().hdr {
            HdrMode::Auto if self.hdr_unavailable().is_some() => HdrMode::Off,
            h => h,
        }
    }

    /// The rate Auto gives at `size`: Auto's own at its resolution, else
    /// the TV's rate closest to it.
    pub(super) fn auto_at(d: &DisplayState, size: (u32, u32)) -> Option<Mode> {
        if size == d.auto_mode.size() {
            Some(d.auto_mode)
        } else {
            tvos_display::modes::closest_rate(&d.offered, size, d.auto_mode.refresh)
        }
    }

    /// Resolution options: Auto, then every resolution the TV offers,
    /// largest first. The refresh rate setting is kept where the TV offers
    /// it at the new resolution, else it goes back to Auto.
    pub(super) fn resolution_options(&self) -> Vec<ChoiceOption> {
        let Some(d) = self.display() else { return vec![] };
        let hz = self.store.get().ui_refresh_hz;
        let at = |size: (u32, u32)| -> Option<(Option<f64>, Mode)> {
            let kept = hz.and_then(|hz| tvos_display::modes::find_refresh(&tvos_display::modes::rates_at(&d.offered, size), hz));
            match kept {
                Some(m) => Some((hz, m)),
                None => Some((None, Self::auto_at(&d, size)?)),
            }
        };
        let mut v = Vec::new();
        if let Some((hz, mode)) = at(d.auto_mode.size()) {
            v.push(ChoiceOption {
                label: format!("Auto · {}", d.auto_mode.size_label()),
                description: "Picked from what your TV offers, by display-modes.toml.".into(),
                unavailable: None,
                value: ChoiceValue::UiMode { size: None, hz, mode },
            });
        }
        for size in tvos_display::modes::resolutions(&d.offered) {
            let Some((hz, mode)) = at(size) else { continue };
            let rates = tvos_display::modes::rates_at(&d.offered, size);
            let top = rates.last().map(|m| m.rate_label()).unwrap_or_default();
            // 16:9 labels say "1080p"; the description gives the pixels.
            let mut description = if mode.size_label().ends_with('p') {
                format!("{} × {}, up to {top}", size.0, size.1)
            } else {
                format!("Up to {top}")
            };
            if d.native == Some(size) {
                description = format!("Your TV's native resolution. {description}");
            }
            if size.0 * 9 != size.1 * 16 {
                description.push_str(". Not 16:9: the menus keep their shape, with black bars");
            }
            v.push(ChoiceOption {
                label: mode.size_label(),
                description,
                unavailable: None,
                value: ChoiceValue::UiMode { size: Some(size), hz, mode },
            });
        }
        v
    }

    /// Refresh rate options: Auto, then every rate the TV offers at the
    /// UI's resolution, fastest first.
    pub(super) fn refresh_options(&self) -> Vec<ChoiceOption> {
        let Some(d) = self.display() else { return vec![] };
        let size = d.ui_mode.size();
        let saved_size = self.store.get().ui_resolution;
        let mut v = Vec::new();
        if let Some(auto) = Self::auto_at(&d, size) {
            v.push(ChoiceOption {
                label: format!("Auto · {}", auto.rate_label()),
                description: "Picked from what your TV offers, by display-modes.toml.".into(),
                unavailable: None,
                value: ChoiceValue::UiMode { size: saved_size, hz: None, mode: auto },
            });
        }
        for mode in tvos_display::modes::rates_at(&d.offered, size).into_iter().rev() {
            let description = if mode.refresh < 40.0 { "Menus animate less smoothly at this rate." } else { "" };
            v.push(ChoiceOption {
                label: mode.rate_label(),
                description: description.into(),
                unavailable: None,
                value: ChoiceValue::UiMode { size: saved_size, hz: Some(mode.refresh), mode },
            });
        }
        v
    }

    /// Everything the Choice screen shows for one setting.
    pub(super) fn choice_page(&self, kind: ChoiceKind) -> ChoicePage {
        if let ChoiceKind::Wifi(ssid) = &kind {
            return self.wifi_choice_page(ssid);
        }
        let s = self.store.get();
        let at = self.display().map(|d| d.ui_mode.rate_label()).unwrap_or_else(|| "the Refresh rate setting".into());
        let opt = |label: &str, description: String, unavailable: Option<String>, value: ChoiceValue| ChoiceOption {
            label: label.into(),
            description,
            unavailable,
            value,
        };
        // The open device page's output, for its PCM choices.
        let pcm = self.audio_page.as_ref().and_then(|id| self.audio.as_ref()?.outputs.iter().find(|o| &o.id == id));
        // Listed once: the options and the current one both need it.
        let audio_list = if kind == ChoiceKind::AudioOutput { self.audio_device_list() } else { vec![] };
        let (title, intro, options) = match kind {
            ChoiceKind::Hdr => (
                "HDR",
                "Whether the TV is switched to HDR for HDR video.",
                vec![
                    opt("Auto", "HDR only while HDR video plays. Menus stay SDR.".into(), self.hdr_unavailable(), ChoiceValue::Hdr(HdrMode::Auto)),
                    opt("Off", "Never switches the TV to HDR. HDR video is tone-mapped to SDR.".into(), None, ChoiceValue::Hdr(HdrMode::Off)),
                ],
            ),
            ChoiceKind::ToneMapping => (
                "Tone mapping",
                "How HDR video is shown while the TV isn't in HDR: its brightness, up to the peak it was mastered for, is brought into the TV's SDR range. Changes show at once, even while a video plays.",
                ToneMapping::ALL
                    .into_iter()
                    .map(|t| opt(t.label(), tone_mapping_description(t).into(), None, ChoiceValue::ToneMapping(t)))
                    .collect(),
            ),
            ChoiceKind::FrameRate => (
                "Match content frame rate",
                "How the output follows the frame rate of the video you watch.",
                vec![
                    opt(
                        "Always",
                        "Switches the TV to the video's frame rate, whatever it is. The screen goes black for a moment.".into(),
                        self.frame_rate_unavailable(FrameRateMatching::Always),
                        ChoiceValue::FrameRate(FrameRateMatching::Always),
                    ),
                    opt(
                        "Seamless only",
                        "Follows the video's frame rate with variable refresh rate (VRR), without a blackout. Never switches modes.".into(),
                        self.frame_rate_unavailable(FrameRateMatching::SeamlessOnly),
                        ChoiceValue::FrameRate(FrameRateMatching::SeamlessOnly),
                    ),
                    opt("Off", format!("Video plays at {at}, the Refresh rate setting."), None, ChoiceValue::FrameRate(FrameRateMatching::Off)),
                ],
            ),
            ChoiceKind::Surround => (
                "Surround sound",
                "What this device gets when a video has surround sound. Other devices keep their own setting.",
                [SurroundMode::Auto, SurroundMode::Pcm, SurroundMode::Stereo]
                    .into_iter()
                    .map(|m| opt(m.label(), surround_description(m).into(), None, ChoiceValue::Surround(m)))
                    .collect(),
            ),
            ChoiceKind::AudioDelay => (
                "Audio delay",
                "Moves this device's sound later (+) or earlier (−) than the picture, to fix lip sync. Other devices keep their own delay.",
                (tvos_settings::AUDIO_DELAY_MIN_MS..=tvos_settings::AUDIO_DELAY_MAX_MS)
                    .step_by(tvos_settings::AUDIO_DELAY_STEP_MS as usize)
                    .map(|ms| {
                        let d = match ms {
                            0 => "In step with the picture, as the device reports it.",
                            _ => "",
                        };
                        opt(&delay_label(ms), d.into(), None, ChoiceValue::AudioDelay(ms))
                    })
                    .collect(),
            ),
            ChoiceKind::PcmRate => (
                "Sample rate",
                "The rate this device gets when sound is decoded here. Changes apply within seconds, even while a video plays.",
                std::iter::once(0)
                    .chain(pcm.map(|o| o.pcm_rates.clone()).unwrap_or_default())
                    .map(|r| opt(&pcm_rate_label(r), pcm_rate_description(r), None, ChoiceValue::PcmRate(r)))
                    .collect(),
            ),
            ChoiceKind::PcmBits => (
                "Bit depth",
                "The sample size this device gets when sound is decoded here. Changes apply within seconds, even while a video plays.",
                std::iter::once(0)
                    .chain(pcm.map(|o| o.pcm_bits.clone()).unwrap_or_default())
                    .map(|b| opt(&pcm_bits_label(b), pcm_bits_description(b), None, ChoiceValue::PcmBits(b)))
                    .collect(),
            ),
            ChoiceKind::PcmChannels => {
                let choices = pcm.map(|o| o.pcm_channels.clone()).unwrap_or_default();
                let max = crate::labels::channels(choices.last().copied().unwrap_or(2));
                (
                    "Channels",
                    "The most channels this device gets when sound is decoded here. Changes apply within seconds, even while a video plays.",
                    std::iter::once(0)
                        .chain(choices)
                        .map(|c| {
                            let d = match c {
                                0 => format!("As many as the content has, up to {max}."),
                                2 => "Surround is mixed down to two channels.".into(),
                                c => format!("Up to {}: content with more channels is mixed down.", crate::labels::channels(c)),
                            };
                            opt(&pcm_channels_label(c), d, None, ChoiceValue::PcmChannels(c))
                        })
                        .collect(),
                )
            }
            ChoiceKind::Codec => {
                let codecs = pcm.map(|o| o.codecs.clone()).unwrap_or_default();
                let auto = self.bt_auto_codec(&codecs);
                (
                    "Codec",
                    "How sound is compressed on its way to this device. Every codec here is one both the device and the box take. A change takes a moment: the sound stops, then comes back.",
                    std::iter::once(opt(
                        "Auto",
                        match &auto {
                            Some(c) => format!("The best this device takes: {c} now. Order and codecs: bluetooth.toml."),
                            None => "The best this device takes, in the order bluetooth.toml gives.".into(),
                        },
                        None,
                        ChoiceValue::Codec(None),
                    ))
                    .chain(codecs.iter().enumerate().map(|(i, c)| opt(c, codec_description(c).into(), None, ChoiceValue::Codec(Some(i)))))
                    .collect(),
                )
            }
            ChoiceKind::AudioOutput => {
                let list = &audio_list;
                let latest = self.audio.as_ref().and_then(|a| {
                    // What Auto picks: audiod's choice when no device is preferred.
                    if s.audio_output.is_none() { a.active.clone() } else { None }
                });
                let auto_name = latest.and_then(|id| list.iter().find(|d| d.0 == id).map(|d| d.1.clone()));
                let mut v = vec![opt(
                    &match auto_name {
                        Some(n) => format!("Auto · {n}"),
                        None => "Auto".into(),
                    },
                    "The device plugged in last.".into(),
                    None,
                    ChoiceValue::AudioOutput(None),
                )];
                for (i, (id, name, out)) in list.iter().enumerate() {
                    // A Bluetooth device that isn't connected can still be
                    // chosen: choosing it connects it.
                    let (description, unavailable) = match (out, self.bt_audio_connectable(id)) {
                        (Some(o), _) => (crate::labels::output_kind(o.kind).to_string(), None),
                        (None, Some(Ok(()))) => {
                            let busy = bt_audio_address(id).and_then(|a| self.bt_device(a)).is_some_and(|d| d.busy);
                            (if busy { "Bluetooth · Connecting…" } else { "Bluetooth · Not connected: choosing it connects it" }.to_string(), None)
                        }
                        (None, Some(Err(why))) => (String::new(), Some(why)),
                        (None, None) => (String::new(), Some("Not connected. Plug it in to choose it.".to_string())),
                    };
                    v.push(opt(name, description, unavailable, ChoiceValue::AudioOutput(Some(i))));
                }
                ("Audio output", "Where sound goes. Each device keeps its own settings.", v)
            }
            ChoiceKind::ScreenSaver => (
                "Screen saver",
                "Turns the screen off when nothing happens for a while. Playing video keeps it on.",
                SCREEN_SAVER_STEPS
                    .iter()
                    .map(|&m| match m {
                        0 => opt("Never", "The screen stays on.".into(), None, ChoiceValue::ScreenSaver(0)),
                        m => opt(&format!("After {m} min"), String::new(), None, ChoiceValue::ScreenSaver(m)),
                    })
                    .collect(),
            ),
            ChoiceKind::KeyboardLayout => (
                "Keyboard layout",
                "Layout for physical USB and Bluetooth keyboards.",
                KeyboardLayout::ALL.into_iter()
                    .map(|layout| opt(layout.label(), String::new(), None, ChoiceValue::KeyboardLayout(layout)))
                    .collect(),
            ),
            ChoiceKind::Wifi(_) => unreachable!("handled above"),
            ChoiceKind::Resolution => (
                "Resolution",
                "What the box and its menus run at, from the resolutions your TV offers. The menus are scaled to fit. You'll be asked to confirm a new resolution; if the screen stays black, it comes back by itself.",
                self.resolution_options(),
            ),
            ChoiceKind::RefreshRate => (
                "Refresh rate",
                "What the box and its menus run at, from the rates your TV offers at this resolution. Video may switch to its own rate (Match content frame rate) and comes back to this one. You'll be asked to confirm a new rate; if the screen stays black, it comes back by itself.",
                self.refresh_options(),
            ),
        };
        let current_value = match kind {
            ChoiceKind::Hdr => Some(ChoiceValue::Hdr(self.effective_hdr())),
            ChoiceKind::ToneMapping => Some(ChoiceValue::ToneMapping(s.tone_mapping)),
            ChoiceKind::FrameRate => Some(ChoiceValue::FrameRate(self.effective_frame_rate_matching())),
            ChoiceKind::Surround => self.audio_page.as_ref().map(|id| ChoiceValue::Surround(s.audio_device(id).surround)),
            ChoiceKind::AudioDelay => self.audio_page.as_ref().map(|id| ChoiceValue::AudioDelay(s.audio_device(id).delay_ms)),
            ChoiceKind::PcmRate => self.audio_page.as_ref().zip(pcm).map(|(id, o)| ChoiceValue::PcmRate(pcm_effective(s.audio_device(id).pcm_rate, &o.pcm_rates))),
            ChoiceKind::PcmBits => self.audio_page.as_ref().zip(pcm).map(|(id, o)| ChoiceValue::PcmBits(pcm_effective(s.audio_device(id).pcm_bits, &o.pcm_bits))),
            ChoiceKind::PcmChannels => {
                self.audio_page.as_ref().zip(pcm).map(|(id, o)| ChoiceValue::PcmChannels(pcm_effective(s.audio_device(id).pcm_channels, &o.pcm_channels)))
            }
            ChoiceKind::Codec => self.audio_page.as_ref().zip(pcm).map(|(id, o)| {
                let saved = s.audio_device(id).codec;
                ChoiceValue::Codec(saved.and_then(|c| o.codecs.iter().position(|x| x.eq_ignore_ascii_case(&c))))
            }),
            ChoiceKind::AudioOutput => Some(ChoiceValue::AudioOutput(
                s.audio_output.as_ref().and_then(|p| audio_list.iter().position(|d| &d.0 == p)),
            )),
            ChoiceKind::ScreenSaver => Some(ChoiceValue::ScreenSaver(s.screen_saver_minutes)),
            ChoiceKind::KeyboardLayout => Some(ChoiceValue::KeyboardLayout(s.keyboard_layout)),
            ChoiceKind::Resolution | ChoiceKind::RefreshRate | ChoiceKind::Wifi(_) => None, // below / above
        };
        let current = match kind {
            // Auto (first) unless a setting is saved; then the option giving
            // the mode on screen.
            ChoiceKind::Resolution | ChoiceKind::RefreshRate => {
                let saved = if kind == ChoiceKind::Resolution { s.ui_resolution.is_some() } else { s.ui_refresh_hz.is_some() };
                let ui = self.display().map(|d| d.ui_mode);
                let same = |o: &ChoiceOption| match o.value {
                    ChoiceValue::UiMode { mode, .. } if kind == ChoiceKind::Resolution => Some(mode.size()) == ui.map(|u| u.size()),
                    ChoiceValue::UiMode { mode, .. } => Some(mode) == ui,
                    _ => false,
                };
                if saved { options.iter().skip(1).position(same).map(|i| i + 1).unwrap_or(0) } else { 0 }
            }
            _ => options.iter().position(|o| Some(o.value) == current_value).unwrap_or(0),
        };
        ChoicePage { title: title.into(), intro: intro.into(), options, current }
    }

    pub(super) fn open_choice(&mut self, kind: ChoiceKind) {
        let page = self.choice_page(kind.clone());
        self.choice = Some(kind);
        // Action lists (Wi-Fi) have no current option: focus the first.
        self.nav.open_choice(if page.current == usize::MAX { 0 } else { page.current });
    }

    pub(super) fn choose(&mut self, i: usize) {
        let Some(kind) = self.choice.clone() else { return };
        // The network's SSID.
        let target = match &kind {
            ChoiceKind::Wifi(s) => s.clone(),
            _ => String::new(),
        };
        let page = self.choice_page(kind);
        let Some(o) = page.options.get(i) else { return };
        if o.unavailable.is_some() {
            return;
        }
        let res = match o.value {
            ChoiceValue::Hdr(v) => self.store.update(|s| s.hdr = v),
            ChoiceValue::ToneMapping(v) => self.store.update(|s| s.tone_mapping = v),
            ChoiceValue::FrameRate(v) => self.store.update(|s| s.match_frame_rate = v),
            ChoiceValue::Surround(v) => self.update_audio_device(|d| d.surround = v),
            ChoiceValue::AudioDelay(v) => self.update_audio_device(|d| d.delay_ms = v),
            ChoiceValue::PcmRate(v) => self.update_audio_device(|d| d.pcm_rate = v),
            ChoiceValue::PcmBits(v) => self.update_audio_device(|d| d.pcm_bits = v),
            ChoiceValue::PcmChannels(v) => self.update_audio_device(|d| d.pcm_channels = v),
            ChoiceValue::Codec(i) => {
                let name = i.and_then(|i| {
                    let id = self.audio_page.as_ref()?;
                    self.audio.as_ref()?.outputs.iter().find(|o| &o.id == id)?.codecs.get(i).cloned()
                });
                self.update_audio_device(|d| d.codec = name)
            }
            ChoiceValue::AudioOutput(dev) => self.set_audio_output(dev),
            ChoiceValue::ScreenSaver(v) => self.store.update(|s| s.screen_saver_minutes = v),
            ChoiceValue::KeyboardLayout(v) => self.store.update(|s| s.keyboard_layout = v),
            ChoiceValue::UiMode { size, hz, mode } => {
                if i != page.current {
                    self.pick_mode(size, hz, mode);
                }
                Ok(())
            }
            ChoiceValue::WifiConnect => {
                self.net_request(NetRequest::WifiConnect { ssid: target.clone(), passphrase: None });
                self.flash(format!("Connecting to {target}…"), 1);
                Ok(())
            }
            ChoiceValue::WifiDisconnect => {
                self.net_request(NetRequest::WifiDisconnect);
                Ok(())
            }
            ChoiceValue::WifiForget => {
                self.net_request(NetRequest::WifiForget { ssid: target.clone() });
                self.flash(format!("{target} forgotten"), 1);
                Ok(())
            }
        };
        if let Err(e) = res {
            self.save_failed(e);
        }
    }

    /// Try a resolution or refresh rate (from the Choice screen) and ask to
    /// keep it.
    pub(super) fn pick_mode(&mut self, size: Option<(u32, u32)>, hz: Option<f64>, mode: Mode) {
        let Some(previous) = self.display().map(|d| d.ui_mode) else { return };
        if mode == previous {
            // Same signal (e.g. Auto is 60 Hz and 60 Hz was picked): nothing
            // to confirm, just remember the choice.
            let saved = self.store.update(|s| {
                s.ui_resolution = size;
                s.ui_refresh_hz = hz;
            });
            if let Err(e) = saved {
                self.save_failed(e);
            }
            return;
        }
        // Playback may have left the output at a content rate.
        self.revert_mode_at = None;
        self.mode_switched = false;
        match self.set_ui_mode(mode) {
            Ok(()) => {
                log::info!("display: trying {} (was {})", mode.label(), previous.label());
                self.mode_confirm = Some(ModeConfirm {
                    previous,
                    new_mode: mode,
                    new_size: size,
                    new_hz: hz,
                    deadline: Instant::now() + Duration::from_secs(MODE_CONFIRM_SECS),
                });
                self.nav.dialog = Some(Dialog { kind: DialogKind::ConfirmMode, focus: CONFIRM_REVERT });
            }
            Err(e) => {
                log::warn!("display: can't switch to {}: {e}", mode.label());
                self.toast(format!("The TV couldn't switch to {}", mode_change_label(previous, mode)), 2)
            }
        }
    }

    /// Go back to the refresh rate from before the pending change.
    pub(super) fn mode_revert(&mut self, why: &str) {
        let Some(c) = self.mode_confirm.take() else { return };
        if self.nav.dialog.is_some_and(|d| d.kind == DialogKind::ConfirmMode) {
            self.nav.dialog = None;
        }
        match self.set_ui_mode(c.previous) {
            Ok(()) => {
                log::info!("display: back to {} ({why})", c.previous.label());
                self.toast(format!("Back to {}", mode_change_label(c.new_mode, c.previous)), 1);
            }
            Err(e) => {
                log::warn!("display: can't go back to {} ({why}): {e}", c.previous.label());
                self.toast(format!("Couldn't go back to {}", mode_change_label(c.new_mode, c.previous)), 2)
            }
        }
    }
}
