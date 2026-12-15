//! Headless backend: render frames to PNG from a scripted key sequence.
//! Time is simulated, so animations settle deterministically.

use crate::platform::Xrgb;
use crate::{app, services, with_shell, AppWindow};
use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{Platform, WindowAdapter};
use slint::{ComponentHandle, PhysicalSize};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;

static NOW_MS: AtomicU64 = AtomicU64::new(0);
type Job = Box<dyn FnOnce() + Send>;
static QUEUE: Mutex<Vec<Job>> = Mutex::new(Vec::new());

struct Proxy;
impl slint::platform::EventLoopProxy for Proxy {
    fn quit_event_loop(&self) -> Result<(), slint::EventLoopError> {
        Ok(())
    }
    fn invoke_from_event_loop(&self, f: Job) -> Result<(), slint::EventLoopError> {
        QUEUE.lock().unwrap().push(f);
        Ok(())
    }
}

/// What draws: Slint's software renderer, or FemtoVG on this machine's
/// GPU (`--renderer gpu`), its frames read back into the screenshots.
#[derive(Clone)]
enum Ui {
    Software(Rc<MinimalSoftwareWindow>),
    Gpu(Rc<crate::platform::gpu::GpuWindow>),
}

impl Ui {
    fn window(&self) -> &slint::Window {
        match self {
            Ui::Software(w) => w,
            Ui::Gpu(g) => g.window(),
        }
    }
}

struct Headless {
    ui: Ui,
}

impl Platform for Headless {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(match &self.ui {
            Ui::Software(w) => w.clone(),
            Ui::Gpu(g) => g.clone(),
        })
    }
    fn duration_since_start(&self) -> Duration {
        Duration::from_millis(NOW_MS.load(Ordering::Relaxed))
    }
    fn new_event_loop_proxy(&self) -> Option<Box<dyn slint::platform::EventLoopProxy>> {
        Some(Box::new(Proxy))
    }
}

/// The screen headless runs draw: 1920x1080 unless `MATTE_HEADLESS_SIZE`
/// says otherwise ("3840x2160": the UI at 2x, as on a 4K TV), scaled to
/// fit as on a real screen (kms.rs).
fn screen() -> (u32, u32) {
    static SIZE: std::sync::OnceLock<(u32, u32)> = std::sync::OnceLock::new();
    *SIZE.get_or_init(|| {
        std::env::var("MATTE_HEADLESS_SIZE")
            .ok()
            .and_then(|v| {
                let (w, h) = v.split_once('x')?;
                Some((w.parse().ok()?, h.parse().ok()?))
            })
            .filter(|&(w, h): &(u32, u32)| w > 0 && h > 0)
            .unwrap_or((1920, 1080))
    })
}

fn advance(ms: u64) {
    // Step in frames so timers and animations see intermediate times.
    let mut left = ms;
    while left > 0 {
        let step = left.min(16);
        NOW_MS.fetch_add(step, Ordering::Relaxed);
        let jobs: Vec<Job> = std::mem::take(&mut *QUEUE.lock().unwrap());
        for job in jobs {
            job();
        }
        slint::platform::update_timers_and_animations();
        // A simulated refresh: sandboxed apps may draw their next frame.
        crate::apps::sandbox::presented();
        left -= step;
        if live() || with_shell(|s| s.apps_running()).unwrap_or(false) {
            // Real services and apps answer in real time.
            std::thread::sleep(Duration::from_millis(step));
        }
    }
}

fn shoot(ui: &Ui, buf: &mut [Xrgb], path: &str) {
    let (sw, sh) = screen();
    match ui {
        Ui::Software(window) => {
            window.request_redraw();
            window.draw_if_needed(|r| {
                r.render(buf, sw as usize);
            });
        }
        Ui::Gpu(g) => {
            let w = sw as usize;
            let r = g.read_back(true, |y, row| {
                for (o, p) in buf[y * w..(y + 1) * w].iter_mut().zip(row) {
                    *o = Xrgb((p[0] as u32) << 16 | (p[1] as u32) << 8 | p[2] as u32);
                }
            });
            if let Err(e) = r {
                panic!("{path}: the GPU didn't draw: {e}");
            }
        }
    }
    let file = std::fs::File::create(path).unwrap_or_else(|e| panic!("{path}: {e}"));
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), sw, sh);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    let mut w = enc.write_header().expect("png header");
    let mut rgb = Vec::with_capacity((sw * sh * 3) as usize);
    for p in buf.iter() {
        rgb.extend_from_slice(&[(p.0 >> 16) as u8, (p.0 >> 8) as u8, p.0 as u8]);
    }
    w.write_image_data(&rgb).expect("png data");
    log::info!("wrote {path}");
}

/// A simulated TV running the UI at 1080p, for rendering display settings
/// without a GPU.
struct FakeTv {
    mode: std::cell::Cell<matte_display::Mode>,
    ui_mode: std::cell::Cell<matte_display::Mode>,
    /// The simulated GPU can drive the TV's VRR range.
    gpu_vrr: bool,
    tv_vrr: Option<(f64, f64)>,
    hdr: bool,
    offered: Vec<matte_display::Mode>,
}

impl FakeTv {
    /// `tv`: 4K HDR TV, VRR 48-120 Hz, every broadcast and film rate up to
    /// 120 Hz at 1080p and 60 at 2160p, a few PC resolutions, GPU with VRR.
    /// `tv-novrr`: the same TV, GPU without VRR.
    /// `tv-basic`: 1080p SDR, 50 and 60 Hz only, no VRR.
    fn new(kind: &str) -> Self {
        use matte_display::Mode;
        let m = Mode::new(1920, 1080, 60.0);
        let film = [23.976, 24.0, 25.0, 29.97, 30.0, 50.0, 59.94, 60.0];
        let mut tv: Vec<Mode> = film.iter().map(|&r| Mode::new(3840, 2160, r)).collect();
        tv.extend(
            film.iter()
                .chain(&[100.0, 119.88, 120.0])
                .map(|&r| Mode::new(1920, 1080, r)),
        );
        tv.extend([
            Mode::new(2560, 1440, 60.0),
            Mode::new(2560, 1440, 120.0),
            Mode::new(1280, 720, 60.0),
        ]);
        tv.extend([
            Mode::new(1280, 720, 50.0),
            Mode::new(1024, 768, 60.0),
            Mode::new(640, 480, 60.0),
        ]);
        let (gpu_vrr, tv_vrr, hdr, offered) = match kind {
            "tv" => (true, Some((48.0, 120.0)), true, tv),
            "tv-novrr" => (false, Some((48.0, 120.0)), true, tv),
            _ => (false, None, false, vec![Mode::new(1920, 1080, 50.0), m]),
        };
        Self {
            mode: m.into(),
            ui_mode: m.into(),
            gpu_vrr,
            tv_vrr,
            hdr,
            offered,
        }
    }
}

impl app::Host for FakeTv {
    fn display(&self) -> Option<app::DisplayState> {
        Some(app::DisplayState {
            connector: "HDMI-A-1".into(),
            tv_name: Some("Simulated TV".into()),
            mode: self.mode.get(),
            ui_mode: self.ui_mode.get(),
            auto_mode: matte_display::Mode::new(1920, 1080, 60.0),
            offered: self.offered.clone(),
            native: Some(self.offered[0].size()),
            hdr_pq: self.hdr,
            hdr_hlg: self.hdr,
            tv_vrr: self.tv_vrr,
            vrr_capable: self.gpu_vrr,
            video_planes: false,
            // The QEMU board's simulated TV, for the full TVs.
            edid: self
                .hdr
                .then(|| {
                    let bin = include_bytes!(
                        "../../../../../external/board/qemu/firmware/edid/matte-tv.bin"
                    );
                    matte_display::edid::parse(bin).ok()
                })
                .flatten(),
            driver: if self.gpu_vrr { "amdgpu" } else { "i915" }.into(),
            render_node: None,
            gpu_compose: false,
            gpu_tone_map: false,
            ui_renderer: "CPU · a headless run".into(),
            max_bpc: Some((8, 12)),
            hdr_metadata: self.hdr,
        })
    }
    fn set_blank(&self, _: bool) {}
    fn switch_mode(&self, mode: Option<matte_display::Mode>) -> Result<(), String> {
        self.mode.set(mode.unwrap_or(self.ui_mode.get()));
        Ok(())
    }
    fn set_vrr(&self, on: bool) -> Result<(), String> {
        log::info!("display: (simulated) VRR {}", if on { "on" } else { "off" });
        Ok(())
    }
    fn set_hdr(
        &self,
        signal: Option<(matte_display::hdr::Eotf, matte_display::hdr::Mastering)>,
    ) -> Result<(), String> {
        match signal {
            Some((eotf, m)) => log::info!(
                "display: (simulated) HDR signal {eotf:?}, mastering peak {} nits",
                m.max_nits
            ),
            None => log::info!("display: (simulated) SDR signal"),
        }
        Ok(())
    }
    fn set_ui_mode(&self, mode: matte_display::Mode) -> Result<(), String> {
        self.mode.set(mode);
        self.ui_mode.set(mode);
        log::info!("display: (simulated) now {}", mode.label());
        Ok(())
    }
}

/// `bench:/dev/dri/cardN`: time full 1080p frames rendered into ordinary
/// memory, straight into a GPU dumb buffer (write-combined on i915/amdgpu),
/// and into memory then copied to the dumb buffer (what the KMS backend
/// does). Creating and mapping a dumb buffer needs no display control.
fn bench(window: &MinimalSoftwareWindow, heap: &mut [Xrgb], card: &str) {
    use drm::control::Device as _;
    struct Card(std::fs::File);
    impl std::os::fd::AsFd for Card {
        fn as_fd(&self) -> std::os::fd::BorrowedFd<'_> {
            self.0.as_fd()
        }
    }
    impl drm::Device for Card {}
    impl drm::control::Device for Card {}
    const N: u32 = 10;
    let (sw, sh) = screen();
    let time = |f: &mut dyn FnMut()| {
        let t = std::time::Instant::now();
        for _ in 0..N {
            window.request_redraw();
            f();
        }
        t.elapsed() / N
    };
    let ram = time(&mut || {
        window.draw_if_needed(|r| {
            r.set_repaint_buffer_type(RepaintBufferType::NewBuffer);
            r.render(heap, sw as usize);
        });
    });
    let card = match std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(card)
    {
        Ok(f) => Card(f),
        Err(e) => return log::error!("bench: {card}: {e}"),
    };
    let mut db = card
        .create_dumb_buffer(screen(), drm::buffer::DrmFourcc::Xrgb8888, 32)
        .expect("dumb buffer");
    let pitch = {
        use drm::buffer::Buffer;
        db.pitch() as usize / 4
    };
    let mut map = card.map_dumb_buffer(&mut db).expect("map");
    let px: &mut [Xrgb] = unsafe {
        std::slice::from_raw_parts_mut(
            map.as_mut().as_mut_ptr() as *mut Xrgb,
            map.as_mut().len() / 4,
        )
    };
    let direct = time(&mut || {
        window.draw_if_needed(|r| {
            r.set_repaint_buffer_type(RepaintBufferType::NewBuffer);
            r.render(px, pitch);
        });
    });
    let copied = time(&mut || {
        window.draw_if_needed(|r| {
            r.set_repaint_buffer_type(RepaintBufferType::NewBuffer);
            r.render(heap, sw as usize);
        });
        for row in 0..sh as usize {
            px[row * pitch..row * pitch + sw as usize]
                .copy_from_slice(&heap[row * sw as usize..(row + 1) * sw as usize]);
        }
    });
    log::info!("bench (full 1080p frame, avg of {N}): RAM {ram:?} | straight into the dumb buffer {direct:?} | RAM + copy {copied:?}");
    window.draw_if_needed(|r| r.set_repaint_buffer_type(RepaintBufferType::ReusedBuffer));
}

/// A GPU window on the first render node that works, at the screen's size.
fn gpu_window() -> Result<Rc<crate::platform::gpu::GpuWindow>, String> {
    let mut nodes: Vec<_> = std::fs::read_dir("/dev/dri")
        .map_err(|e| format!("/dev/dri: {e}"))?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with("renderD"))
        })
        .collect();
    nodes.sort();
    let mut why = String::from("no render node");
    for n in nodes {
        let f = std::fs::OpenOptions::new().read(true).write(true).open(&n);
        match f.map_err(|e| e.to_string()).and_then(|f| {
            use std::os::fd::AsFd;
            crate::platform::gpu::GpuWindow::on(f.as_fd(), screen(), &[], false, true)
        }) {
            Ok(g) => {
                log::info!(
                    "headless: the GPU draws ({}, {})",
                    n.display(),
                    g.describe()
                );
                return Ok(g);
            }
            Err(e) => why = format!("{}: {e}", n.display()),
        }
    }
    Err(why)
}

static LIVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
fn live() -> bool {
    LIVE.load(Ordering::Relaxed)
}

/// `connect`: talk to the real services (integration tests) instead of none.
/// `gpu`: FemtoVG on the GPU of the first render node (an OpenGL on the
/// CPU, llvmpipe, will do), not the software renderer.
pub fn run(script: &str, connect: bool, gpu: bool) {
    LIVE.store(connect, Ordering::Relaxed);
    let drawer = if gpu {
        Ui::Gpu(gpu_window().unwrap_or_else(|e| panic!("--renderer gpu: {e}")))
    } else {
        Ui::Software(MinimalSoftwareWindow::new(RepaintBufferType::ReusedBuffer))
    };
    let window = drawer.window();
    slint::platform::set_platform(Box::new(Headless { ui: drawer.clone() })).expect("platform");
    let (w, h) = screen();
    window.dispatch_event(slint::platform::WindowEvent::ScaleFactorChanged {
        scale_factor: (w as f32 / 1920.0).min(h as f32 / 1080.0),
    });
    window.set_size(PhysicalSize::new(w, h));

    matte_app::fonts::load();
    let ui = AppWindow::new().expect("create window");
    ui.show().expect("show");
    let svc = if connect {
        services::Services::start(crate::service_sink())
    } else {
        services::Services::disconnected()
    };
    crate::start(&ui, svc, Rc::new(app::NoHost), None);
    // Renders start on Home: Settings' own renders show setup.
    with_shell(|s| s.set_setup_gate(false));
    // Home's pictures, before the first frame.
    if let Some(t) = with_shell(|s| s.featured_loading()).flatten() {
        let _ = t.join();
    }
    let mut volumes: Vec<matte_ipc::Volume> = Vec::new();
    let mut buf = vec![Xrgb(0); (w * h) as usize];
    advance(50);

    for step in script.split_whitespace() {
        if let Some(text) = step.strip_prefix("type:") {
            // Underscores stand for spaces (steps are split on whitespace).
            with_shell(|s| s.type_text(&text.replace('_', " ")));
            advance(300);
        } else if matches!(step, "hold" | "tap" | "home-hold" | "home-tap") {
            // OK (or Home) held down for 0.7 s, or tapped (0.1 s), as a
            // remote does: on an app tile, holding OK opens its options,
            // tapping it the app; holding Home opens quick settings,
            // tapping it goes Home.
            let action = if step.starts_with("home") {
                matte_ipc::Action::Home
            } else {
                matte_ipc::Action::Ok
            };
            let key = |release| matte_input::InputEvent {
                action: Some(action),
                release,
                ..Default::default()
            };
            with_shell(|s| s.input(key(false)));
            // The hold is timed on the real clock: let it pass too.
            let held = if step.ends_with("hold") { 700 } else { 100 };
            std::thread::sleep(Duration::from_millis(held));
            advance(held);
            with_shell(|s| s.input(key(true)));
            advance(400);
        } else if step == "featured-next" {
            with_shell(|s| s.featured_next());
            advance(1000);
        } else if step == "player-demo" || step == "info-demo" {
            // A title paused with its controls up; `info-demo` opens its
            // Info panel too.
            demo_player(true);
            if step == "info-demo" {
                with_shell(|s| s.action(matte_ipc::Action::Info));
            }
            // The poster is decoded on a thread, on the real clock.
            let until = std::time::Instant::now() + Duration::from_secs(20);
            while !with_shell(|s| s.poster_ready()).unwrap_or(true)
                && std::time::Instant::now() < until
            {
                std::thread::sleep(Duration::from_millis(20));
                advance(16);
            }
            advance(400);
        } else if step == "music-demo" || step == "music-demo-bare" {
            // An album playing, with its cover or without.
            let cover = (step == "music-demo").then(|| {
                std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../../../assets/demo/poster.jpg")
                    .to_string_lossy()
                    .into_owned()
            });
            let wait = cover.is_some();
            with_shell(|s| s.music_demo(cover));
            // Its pictures are made on a thread, on the real clock.
            let until = std::time::Instant::now() + Duration::from_secs(20);
            while wait
                && !with_shell(|s| s.music_art_ready()).unwrap_or(true)
                && std::time::Instant::now() < until
            {
                std::thread::sleep(Duration::from_millis(20));
                advance(16);
            }
            advance(400);
        } else if let Some(look) = step.strip_prefix("app-music-demo") {
            // Music an app plays itself, with its cover (decision 0062);
            // ":side", as Encore asks for it (decision 0064).
            let look = match look {
                ":side" => matte_ipc::app::MusicLook {
                    layout: matte_ipc::app::MusicLayout::Side,
                    tint: Some([0x1D, 0xB9, 0x54]),
                },
                _ => Default::default(),
            };
            let cover = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../../assets/demo/poster.jpg")
                .to_string_lossy()
                .into_owned();
            with_shell(|s| s.now_playing_demo(Some(cover), look));
            let until = std::time::Instant::now() + Duration::from_secs(20);
            while !with_shell(|s| s.music_art_ready()).unwrap_or(true)
                && std::time::Instant::now() < until
            {
                std::thread::sleep(Duration::from_millis(20));
                advance(16);
            }
            advance(400);
        } else if step == "trick-wait" {
            // The trickplay picture is made on a thread, on the real clock;
            // the seek waits less than a second of the simulated one.
            let until = std::time::Instant::now() + Duration::from_secs(20);
            while !with_shell(|s| s.trick_ready()).unwrap_or(true)
                && std::time::Instant::now() < until
            {
                std::thread::sleep(Duration::from_millis(20));
                advance(4);
            }
            advance(100);
        } else if step == "live-demo" {
            // Live TV: four channels, the second on, its banner up (OK
            // then opens the channel list).
            with_shell(|s| s.live_demo());
            advance(400);
        } else if step == "live-demo-paused" {
            // The same, paused 2:31 behind live, 8 minutes kept.
            with_shell(|s| s.live_demo_paused());
            advance(400);
        } else if step == "player-demo-bare" {
            // The same title from an app that gave no About nor chapters.
            demo_player(false);
            advance(400);
        } else if step == "tracks" {
            // The remote's Subtitle key.
            with_shell(|s| s.action(matte_ipc::Action::Tracks));
            advance(400);
        } else if step == "audio-demo" {
            // An AV receiver on HDMI and a USB headset, the headset in use.
            use matte_ipc::*;
            let fmts = |v: &[&str]| v.iter().map(|f| f.to_string()).collect::<Vec<_>>();
            let out = |id: &str, name: &str, kind, pass: &[&str], ch, pcm: &str| AudioOutput {
                id: id.into(),
                name: name.into(),
                kind,
                connected: true,
                supported_passthrough: fmts(pass),
                passthrough: fmts(pass),
                max_pcm_channels: ch,
                device_max_channels: ch,
                delay_ms: 0,
                pcm: Some(pcm.into()),
                pcm_rates: vec![44100, 48000],
                pcm_bits: vec![16],
                pcm_channels: vec![2],
                pcm_rate: None,
                pcm_sample_bits: None,
                volume_percent: pass.is_empty().then_some(50),
                details: AudioDetails::default(),
                codec: None,
                codecs: vec![],
            };
            let f = |name: &str, channels, rates: &[u32], bits: &[u32], max_kbps| AudioFormatCaps {
                name: name.into(),
                channels,
                rates: rates.to_vec(),
                bits: bits.to_vec(),
                max_kbps,
            };
            let avr = AudioDetails {
                connection: "HDMI".into(),
                card: "HDA Intel PCH".into(),
                chip: Some("Intel Kabylake HDMI".into()),
                formats: vec![
                    f(
                        "LPCM",
                        8,
                        &[32000, 44100, 48000, 88200, 96000, 176400, 192000],
                        &[16, 20, 24],
                        None,
                    ),
                    f("AC-3", 8, &[32000, 44100, 48000], &[], Some(640)),
                    f("E-AC-3", 8, &[44100, 48000], &[], None),
                    f("Dolby TrueHD", 8, &[48000, 96000, 192000], &[], None),
                    f("DTS-HD", 8, &[48000, 96000, 192000], &[], None),
                ],
                speakers: ["FL/FR", "LFE", "FC", "RL/RR", "RLC/RRC"]
                    .map(String::from)
                    .to_vec(),
                latency_ms: Some(20),
                sample_formats: vec![],
            };
            let headset = AudioDetails {
                connection: "USB".into(),
                card: "Logitech USB Headset".into(),
                chip: Some("USB 046d:0a44".into()),
                formats: vec![f("LPCM", 2, &[44100, 48000], &[16], None)],
                speakers: vec![],
                latency_ms: None,
                sample_formats: vec!["S16_LE".into()],
            };
            let status = AudioStatus {
                outputs: vec![
                    AudioOutput {
                        details: avr,
                        pcm_rates: vec![44100, 48000, 88200, 96000],
                        pcm_bits: vec![16, 24],
                        pcm_channels: vec![2, 6, 8],
                        ..out(
                            "hdmi:110c2f00:AVR-X2800H",
                            "AVR-X2800H",
                            OutputKind::Hdmi,
                            &["ac3", "eac3", "truehd", "dtshd-ma"],
                            8,
                            "hw:0,3",
                        )
                    },
                    AudioOutput {
                        details: headset,
                        ..out(
                            "usb:046d:0a44:Logitech USB Headset",
                            "Logitech USB Headset",
                            OutputKind::Usb,
                            &[],
                            2,
                            "hw:1,0",
                        )
                    },
                    AudioOutput {
                        details: AudioDetails {
                            connection: "Bluetooth".into(),
                            card: "bluez-alsa".into(),
                            chip: Some("A2DP · AAC".into()),
                            formats: vec![f("AAC", 2, &[48000], &[16], None)],
                            ..Default::default()
                        },
                        codec: Some("AAC".into()),
                        codecs: vec!["LDAC".into(), "aptX".into(), "AAC".into(), "SBC".into()],
                        ..out(
                            "bt:AC:80:0A:00:00:02:WH-1000XM4",
                            "WH-1000XM4",
                            OutputKind::Bluetooth,
                            &[],
                            2,
                            "bluealsa:DEV=AC:80:0A:00:00:02,PROFILE=a2dp",
                        )
                    },
                ],
                active: Some("usb:046d:0a44:Logitech USB Headset".into()),
                volume_method: Some(VolumeMethod::Software),
            };
            with_shell(|s| s.update(services::Update::Audio(Some(status))));
        } else if let Some(f) = step.strip_prefix("install-demo:") {
            // An app store's install (decision 0060): downloaded that
            // fraction of it, below 0 converting, "done" or "failed".
            let mut job = matte_api::appd::Job {
                job: 1,
                installer: "matte.store".into(),
                reference: "ghcr.io/example/player@sha256:00".into(),
                id: Some("com.example.player".into()),
                name: Some("Player".into()),
                version: Some("1.0.0".into()),
                color: Some("#2060C0".into()),
                mono: Some("Pl".into()),
                banner: None,
                state: matte_api::apps::State::Downloading,
                downloaded: 0,
                total: 1000,
                error: None,
            };
            match f {
                "done" => job.state = matte_api::apps::State::Done,
                "failed" => {
                    job.state = matte_api::apps::State::Failed;
                    job.error = Some("the download stopped".into());
                }
                f => match f.parse::<f32>().unwrap_or(0.0) {
                    x if x < 0.0 => job.state = matte_api::apps::State::Installing,
                    x => job.downloaded = (x * 1000.0) as i64,
                },
            }
            with_shell(|s| {
                s.update(services::Update::Jobs {
                    jobs: vec![job],
                    all: false,
                })
            });
            advance(400);
        } else if let Some(n) = step.strip_prefix("battery-demo:") {
            // The first N of these devices.
            let batteries: Vec<_> = matte_settings::batteries::demo()
                .into_iter()
                .take(n.parse().unwrap_or(0))
                .collect();
            with_shell(|s| {
                s.update(services::Update::Dev(matte_ipc::DevEvent::Batteries {
                    batteries,
                }))
            });
            advance(400);
        } else if step == "bt-demo" {
            // A paired Xbox controller (connected) and headphones (off),
            // and what a scan found, a keyboard waiting for its code.
            use matte_ipc::*;
            let dev = |address: &str, name: &str, kind, paired, connected, rssi, battery, audio| {
                BtDevice {
                    address: address.into(),
                    name: name.into(),
                    kind,
                    paired,
                    connected,
                    busy: false,
                    rssi,
                    battery,
                    audio,
                    profiles: if audio {
                        vec![BtProfile::Audio, BtProfile::Calls, BtProfile::Remote]
                    } else {
                        vec![]
                    },
                }
            };
            let status = BtStatus {
                adapter: Some(BtAdapter {
                    name: "Matte".into(),
                    address: "8C:F8:C5:12:34:56".into(),
                    powered: true,
                    discovering: true,
                }),
                devices: vec![
                    dev(
                        "98:7A:14:00:00:01",
                        "Xbox Wireless Controller",
                        BtDeviceKind::Controller,
                        true,
                        true,
                        None,
                        Some(80),
                        false,
                    ),
                    dev(
                        "AC:80:0A:00:00:02",
                        "WH-1000XM4",
                        BtDeviceKind::Headphones,
                        true,
                        false,
                        None,
                        None,
                        true,
                    ),
                    dev(
                        "A0:5A:5E:00:00:03",
                        "DualSense Wireless Controller",
                        BtDeviceKind::Controller,
                        false,
                        false,
                        Some(-52),
                        None,
                        false,
                    ),
                    dev(
                        "F4:73:35:00:00:04",
                        "Keyboard K380",
                        BtDeviceKind::Keyboard,
                        false,
                        false,
                        Some(-60),
                        None,
                        false,
                    ),
                    dev(
                        "10:94:97:00:00:05",
                        "JBL Flip 6",
                        BtDeviceKind::Speaker,
                        false,
                        false,
                        Some(-78),
                        None,
                        true,
                    ),
                ],
                prompt: Some(BtPrompt {
                    address: "F4:73:35:00:00:04".into(),
                    name: "Keyboard K380".into(),
                    code: "482915".into(),
                }),
                last_error: None,
            };
            with_shell(|s| s.update(services::Update::Bt(Some(status))));
            advance(300);
        } else if matches!(step, "net-demo" | "vpn-demo" | "vpn-blocked") {
            // Ethernet and Wi-Fi both connected; `vpn-demo`: and a VPN;
            // `vpn-blocked`: one whose kill switch blocks the internet.
            use matte_ipc::*;
            let iface = |name: &str, kind, mac: &str, address: &str| Interface {
                name: name.into(),
                kind,
                mac: mac.into(),
                state: LinkState::Connected,
                ipv4: Some(Ipv4Config {
                    address: address.into(),
                    prefix_len: 24,
                    gateway: Some("192.168.1.1".into()),
                    dns: vec!["192.168.1.1".into()],
                    lease_secs: 86_400,
                }),
                ipv6_dns: vec![],
                manual_dns: vec![],
            };
            let status = NetStatus {
                interfaces: vec![
                    iface(
                        "eth0",
                        LinkKind::Ethernet,
                        "52:54:00:12:34:56",
                        "192.168.1.20",
                    ),
                    iface("wlan0", LinkKind::Wifi, "02:00:00:00:00:00", "192.168.1.21"),
                ],
                wifi: Some(WifiStatus {
                    device: "wlan0".into(),
                    enabled: true,
                    state: WifiState::Connected {
                        ssid: "Living Room".into(),
                    },
                    scanning: false,
                    networks: vec![
                        WifiNetwork {
                            ssid: "Living Room".into(),
                            security: WifiSecurity::Psk,
                            signal_dbm: -48,
                            known: true,
                            connected: true,
                        },
                        WifiNetwork {
                            ssid: "Neighbour 5G".into(),
                            security: WifiSecurity::Psk,
                            signal_dbm: -83,
                            known: false,
                            connected: false,
                        },
                    ],
                    last_error: None,
                }),
                vpn: match step {
                    "vpn-demo" => Some(VpnStatus {
                        state: VpnState::Connected,
                        ..Default::default()
                    }),
                    "vpn-blocked" => Some(VpnStatus {
                        state: VpnState::Failed {
                            message: String::new(),
                        },
                        kill_switch: true,
                        blocked: VpnBlocked::Internet,
                        ..Default::default()
                    }),
                    _ => None,
                },
                clock: None,
            };
            with_shell(|s| s.update(services::Update::Net(Some(status))));
            advance(300);
        } else if let Some(card) = step.strip_prefix("bench:") {
            match &drawer {
                Ui::Software(window) => bench(window, &mut buf, card),
                Ui::Gpu(_) => log::warn!("bench: only for the software renderer"),
            }
        } else if matches!(step, "tv" | "tv-novrr" | "tv-basic") {
            with_shell(|s| {
                s.set_host(Rc::new(FakeTv::new(step)));
                s.sync();
            });
        } else if step == "boot" {
            with_shell(|s| s.splash_done());
            advance(600);
        } else if let Some(ms) = step.strip_prefix("wait:") {
            advance(ms.parse().unwrap_or(500));
        } else if let Some(path) = step.strip_prefix("shot:") {
            shoot(&drawer, &mut buf, path);
        } else if let Some(rest) = step.strip_prefix("app-toast:") {
            // "app-toast:matte.store:Hello_there": as if that app sent it.
            let (id, text) = rest.split_once(':').unwrap_or((rest, ""));
            with_shell(|s| {
                s.app_toast(id, text.replace('_', " "), 0, true);
                s.sync();
            });
            advance(400);
        } else if let Some(text) = step.strip_prefix("toast:") {
            with_shell(|s| {
                s.toast(text.replace('_', " "), 1);
                s.sync();
            });
            advance(400);
        } else if let Some(spec) = step.strip_prefix("volume:") {
            // volume:LABEL=/dir (a mounted FAT32 drive) or volume:LABEL=!fstype
            // (an unsupported format). Underscores in LABEL become spaces.
            let (label, src) = spec.split_once('=').unwrap_or((spec, ""));
            let state = match src.strip_prefix('!') {
                Some(_) => matte_ipc::VolumeState::Unsupported,
                None => matte_ipc::VolumeState::Mounted {
                    path: src.into(),
                    read_only: true,
                    free_bytes: 9_300_000_000,
                },
            };
            volumes.push(matte_ipc::Volume {
                id: format!("sd{}1", (b'a' + volumes.len() as u8) as char),
                label: Some(label.replace('_', " ")),
                fstype: src.strip_prefix('!').unwrap_or("vfat").into(),
                format: src.strip_prefix('!').unwrap_or("FAT32").into(),
                size_bytes: 16_000_000_000,
                state,
                optical: false,
            });
            let v = volumes.clone();
            with_shell(|s| {
                s.update(services::Update::Dev(matte_ipc::DevEvent::Volumes {
                    volumes: v,
                }))
            });
            advance(400);
        } else if let Some(action) = crate::keys::script_action(step) {
            with_shell(|s| s.action(action));
            advance(400);
        } else {
            log::error!("unknown script step `{step}`");
            std::process::exit(2);
        }
    }
    with_shell(|s| s.flush_settings());
    drop(ui);
}

/// The player screen with its information panel, as for a 4K HDR10 film
/// with DTS-HD on a receiver, decoded on the GPU.
fn demo_player(app_details: bool) {
    use matte_ipc::*;
    fn track(
        index: usize,
        codec: &str,
        lang: Option<&str>,
        ch: Option<u32>,
        title: &str,
        forced: bool,
        sdh: bool,
    ) -> Track {
        Track {
            index,
            codec: codec.into(),
            language: lang.map(str::to_string),
            channels: ch,
            title: Some(title.into()),
            default: false,
            forced,
            hearing_impaired: sdh,
            bitmap: codec.ends_with("pgs_subtitle"),
        }
    }
    let info = MediaInfo {
        uri: "file:///run/media/sda1/the-odyssey.mkv".into(),
        title: "The Odyssey".into(),
        duration_ms: 10_320_000,
        width: 3840,
        height: 2160,
        frame_rate_num: 24000,
        frame_rate_den: 1001,
        dynamic_range: DynamicRange::Hdr10,
        mastering: None,
        // Two DTS-HD tracks, French forced and full subtitles,
        // and English SDH.
        audio_tracks: vec![
            track(
                1,
                "dts",
                Some("fre"),
                Some(6),
                "DTS-HDMA / 2262 Kbps / 5.1 / Français",
                false,
                false,
            ),
            track(
                2,
                "dts",
                Some("eng"),
                Some(6),
                "DTS-HDMA / 3814 Kbps / 5.1 / English",
                false,
                false,
            ),
        ],
        subtitle_tracks: vec![
            track(
                3,
                "hdmv_pgs_subtitle",
                Some("fre"),
                None,
                "Sous-titres Français forcés PGS",
                true,
                false,
            ),
            track(
                4,
                "hdmv_pgs_subtitle",
                Some("fre"),
                None,
                "Sous-titres Français complets PGS",
                false,
                false,
            ),
            track(
                5,
                "hdmv_pgs_subtitle",
                Some("eng"),
                None,
                "English Subtitles SDH PGS",
                false,
                true,
            ),
        ],
        decoder: "hevc (GPU)".into(),
        tags: Default::default(),
        cover: None,
        sample_rate: 0,
        sample_bits: 0,
    };
    let stats = PlaybackStats {
        container: "Matroska / WebM".into(),
        bitrate_kbps: Some(58_200),
        video: Some(VideoStats {
            codec: "hevc".into(),
            profile: "Main 10".into(),
            width: 3840,
            height: 2160,
            frame_rate: 23.976,
            pixel_format: "yuv420p10le".into(),
            bit_depth: 10,
            primaries: "bt2020".into(),
            transfer: "smpte2084".into(),
            range: "limited".into(),
            bitrate_kbps: None,
            gpu: true,
            gpu_driver: "Intel iHD driver for Intel(R) Gen Graphics - 26.3.5 ()".into(),
            kernel_driver: "i915".into(),
            threads: 15,
            frame_format: "p010le".into(),
            output_width: 1920,
            output_height: 1080,
            frames_decoded: 18_080,
            frames_queued: 9,
            frames_skipped: 0,
            tone_mapping: "Natural · PQ peak 1000 nits".into(),
            plane: false,
            plane_note: String::new(),
        }),
        audio: Some(AudioStats {
            codec: "dts".into(),
            profile: "DTS-HD MA".into(),
            channels: 6,
            layout: "5.1(side)".into(),
            sample_rate: 48000,
            bitrate_kbps: Some(3_018),
            output_channels: 6,
            output_rate: 48000,
            output_format: "S16".into(),
            device: Some("hw:0,3".into()),
            device_delay_ms: 182,
            lipsync_ms: 40,
            queued_ms: 1_960,
        }),
        audio_tracks: 2,
        subtitle_tracks: 3,
        clock: "sound".into(),
        position_ms: 754_000,
    };
    // The demo poster, from the source tree (headless renders run there).
    let poster = std::fs::canonicalize(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../assets/demo/poster.jpg"
    ))
    .ok()
    .map(|p| p.to_string_lossy().into_owned());
    // Trickplay: a 16:9 picture every 10 s, cut out of the poster (416 x
    // 624), sliding down it as the title goes on.
    let trickplay = match (&poster, app_details) {
        (Some(path), true) => {
            let n = info.duration_ms / 10_000;
            (0..n)
                .map(|i| matte_ipc::app::TrickplayImage {
                    start_ms: i * 10_000,
                    path: path.clone(),
                    crop: Some([0, (i * (624 - 234) / n) as u32, 416, 234]),
                })
                .collect()
        }
        _ => vec![],
    };
    let about = app_details.then(|| matte_ipc::app::PlayAbout {
        year: Some(2026),
        runtime_min: Some(172),
        rating: Some("12".into()),
        genres: vec!["Adventure".into(), "Action".into(), "Fantasy".into()],
        overview: "After the Trojan War, Odysseus, king of Ithaca, begins the long voyage home. Crossing the Mediterranean \
                   with his men, he faces the elements, deadly trials and mythical creatures."
            .into(),
        credits: vec![("Director".into(), "Christopher Nolan".into())],
        poster,
        ..Default::default()
    });
    let ch = |title: &str, min: u64| matte_ipc::app::Chapter {
        title: title.into(),
        start_ms: min * 60_000,
    };
    let chapters = if app_details {
        vec![
            ch("Opening", 0),
            ch("Troy", 9),
            ch("The Cyclops", 48),
            ch("Circe", 101),
            ch("Ithaca", 148),
            ch("Credits", 164),
        ]
    } else {
        vec![]
    };
    with_shell(|s| {
        s.show_player_demo(
            "The Odyssey",
            "",
            about,
            chapters,
            trickplay,
            info,
            stats,
            "Switched to 23.976 Hz",
        );
        // English sound, French forced subtitles.
        s.update(services::Update::Player(Box::new(PlayerEvent::Tracks {
            audio: Some(2),
            subtitle: Some(3),
        })));
    });
}
