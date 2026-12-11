//! Settings, run headless (no shell), with a simulated TV.

use std::path::{Path, PathBuf};
use std::process::Command;

fn render(name: &str, script: &str) -> PathBuf {
    render_with(name, script, &[])
}

fn render_with(name: &str, script: &str, env: &[(&str, &Path)]) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("settings-render");
    std::fs::create_dir_all(&dir).unwrap();
    let out = dir.join(format!("{name}.png"));
    // Factory settings every run.
    let _ = std::fs::remove_dir_all(dir.join(format!("data-{name}")));
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let status = Command::new(env!("CARGO_BIN_EXE_matte-settings"))
        .args([
            "--headless",
            "--data",
            &dir.join("app-data").to_string_lossy(),
        ])
        .args(["--script", &format!("{script} shot:{}", out.display())])
        .env("MATTE_POLICY_DIR", repo.join("policy"))
        .env("MATTE_DATA_DIR", dir.join(format!("data-{name}")))
        .env("MATTE_ZONEINFO", dir.join("zoneinfo"))
        .envs(env.iter().copied())
        .status()
        .expect("run matte-settings");
    assert!(status.success());
    out
}

fn pixel(png_path: &Path, x: u32, y: u32) -> [u8; 3] {
    let decoder = png::Decoder::new(std::fs::File::open(png_path).unwrap());
    let mut reader = decoder.read_info().unwrap();
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).unwrap();
    assert_eq!((info.width, info.height), (1920, 1080));
    let i = ((y * info.width + x) * 3) as usize;
    [buf[i], buf[i + 1], buf[i + 2]]
}

#[test]
fn settings_focused_row_is_white() {
    let p = render("display", "down down");
    // Third row (HDR, under the VIDEO header), focused: white fill. Rows
    // show their descriptions whether focused or not, so the rows above it
    // are taller.
    assert_eq!(pixel(&p, 1200, 580), [0xFF, 0xFF, 0xFF]);
    // Idle rows keep surface-2.
    assert_eq!(pixel(&p, 1200, 288), [0x21, 0x1F, 0x1D]);
}

#[test]
fn focus_stays_on_its_row_when_devices_appear() {
    // On Keyboard layout (the last row of Remotes & devices), a remote
    // shows up in the list above it: OK still opens the layouts.
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("settings-render");
    std::fs::create_dir_all(&dir).unwrap();
    let event = dir.join("devices.json");
    std::fs::write(
        &event,
        r#"{"type":"system","news":"input-devices","devices":[{"name":"Remote","kind":"remote","bus":"bluetooth"},{"name":"Keyboard","kind":"keyboard","bus":"usb"}]}"#,
    )
    .unwrap();
    let downs = vec!["down"; 30].join(" ");
    render(
        "devices",
        &format!(
            "tv left down down right {downs} event:{} ok down ok",
            event.display()
        ),
    );
    let saved = std::fs::read_to_string(dir.join("data-devices/settings.toml")).unwrap();
    assert!(saved.contains("keyboard_layout = \"french\""), "{saved}");
}

#[test]
fn the_time_server_is_in_systems_advanced_page() {
    // System's Advanced, before Backup and Reset, the last two, opens a
    // page with one row: focused, white.
    let keys = format!(
        "net-demo left down down down down down right{} up up",
        " down".repeat(20)
    );
    let p = render("advanced", &format!("{keys} ok"));
    assert_eq!(pixel(&p, 1200, 250), [0xFF, 0xFF, 0xFF], "Time server");
    let closed = render("advanced-closed", &format!("{keys} ok back"));
    let before = render("advanced-before", &keys);
    assert_eq!(
        std::fs::read(closed).unwrap(),
        std::fs::read(before).unwrap(),
        "Back: its row again"
    );
}

#[test]
fn backup_warns_when_secrets_go_unencrypted() {
    // System's Backup, before Reset: Settings, Wi-Fi networks, VPNs, then
    // Encrypt, on.
    let keys = format!(
        "net-demo left down down down down down right{} up ok",
        " down".repeat(20)
    );
    let page = render("backup", &keys);
    let plain = render("backup-plain", &format!("{keys} down down down ok"));
    // Wi-Fi networks and VPNs off too: nothing secret goes in it.
    let harmless = format!("{keys} down ok down ok down ok");
    let harmless = render("backup-harmless", &harmless);
    let shot = |p: &PathBuf| std::fs::read(p).unwrap();
    assert_ne!(shot(&page), shot(&plain), "Encrypt off says what it means");
    assert_ne!(shot(&plain), shot(&harmless), "and warns only for secrets");
}

#[test]
fn a_reset_takes_a_second_ok() {
    // System's last row opens Reset; its first row is Reset settings.
    let keys = format!(
        "net-demo left down down down down down right{} ok",
        " down".repeat(20)
    );
    let page = render("reset", &keys);
    let armed = render("reset-armed", &format!("{keys} ok"));
    let disarmed = render("reset-disarmed", &format!("{keys} ok down up"));
    let shot = |p: &PathBuf| std::fs::read(p).unwrap();
    assert_ne!(shot(&page), shot(&armed), "the first OK asks for another");
    assert_eq!(shot(&page), shot(&disarmed), "any other key disarms it");
}

#[test]
fn safe_mode_never_writes_the_real_settings() {
    // Accessibility > Reduce motion (after the three subtitle rows): on.
    let keys = "net-demo left down down down right down down down ok";
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("settings-render");
    render("motion", keys);
    let normal = std::fs::read_to_string(dir.join("data-motion/settings.toml")).unwrap();
    assert!(normal.contains("reduce_motion = true"), "{normal}");

    let run = dir.join("run-safe");
    let _ = std::fs::remove_dir_all(&run);
    std::fs::create_dir_all(&run).unwrap();
    let env = [
        ("MATTE_SAFE_MODE", Path::new("crashes")),
        ("MATTE_RUN_DIR", run.as_path()),
    ];
    render_with("motion-safe", keys, &env);
    assert!(
        !dir.join("data-motion-safe/settings.toml").exists(),
        "the data partition's settings are left alone"
    );
    let safe = std::fs::read_to_string(run.join("safe-settings.toml")).unwrap();
    assert!(safe.contains("reduce_motion = true"), "{safe}");

    // System shows why, and the way out, first.
    let system = "net-demo left down down down down down right";
    let page = render_with("system-safe", system, &env);
    let plain = render("system-plain", system);
    assert_ne!(std::fs::read(page).unwrap(), std::fs::read(plain).unwrap());
}

#[test]
fn a_time_zone_is_chosen_by_region_and_city() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("settings-render");
    std::fs::create_dir_all(dir.join("zoneinfo")).unwrap();
    std::fs::write(
        dir.join("zoneinfo/zone.tab"),
        "JP\t+0\tAsia/Tokyo\nDE\t+0\tEurope/Berlin\nFR\t+0\tEurope/Paris\nGB\t+0\tEurope/London\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("zoneinfo/iso3166.tab"),
        "JP\tJapan\nDE\tGermany\nFR\tFrance\nGB\tBritain (UK)\n",
    )
    .unwrap();
    // System > Time zone (after Version, Kernel, Uptime) > Europe (after
    // UTC, Asia) > Paris (after Berlin, London): System again.
    let system = "net-demo left down down down down down right down down down";
    render("zone", &format!("{system} ok down down ok down down ok"));
    let saved = std::fs::read_to_string(dir.join("data-zone/settings.toml")).unwrap();
    assert!(saved.contains("time_zone = \"Europe/Paris\""), "{saved}");
    // Opened again, the pages start on it; UTC is the first of them.
    render(
        "zone-utc",
        &format!("{system} ok down down ok down down ok ok ok ok ok up up ok"),
    );
    let saved = std::fs::read_to_string(dir.join("data-zone-utc/settings.toml")).unwrap();
    assert!(!saved.contains("time_zone"), "{saved}");
}

#[test]
fn batteries_are_listed_without_bluetooth() {
    // Remotes & devices without btd: the batteries still show.
    let with = render("batteries", "battery-demo left down down right");
    let without = render("no-batteries", "left down down right");
    assert_ne!(
        std::fs::read(with).unwrap(),
        std::fs::read(without).unwrap()
    );
}

/// The Accessibility page's subtitle sample takes what is chosen (decision
/// 0050): Extra large, Yellow, Black box.
#[test]
fn the_subtitle_sample_shows_the_chosen_style() {
    let p = render(
        "subtitles",
        "open:settings:accessibility ok down down ok down ok down ok down ok down down down ok wait:300",
    );
    let decoder = png::Decoder::new(std::fs::File::open(&p).unwrap());
    let mut reader = decoder.read_info().unwrap();
    let mut buf = vec![0; reader.output_buffer_size()];
    reader.next_frame(&mut buf).unwrap();
    // The sample's band, under the SUBTITLES header.
    let (mut yellow, mut black) = (0, 0);
    for y in 250..480u32 {
        for x in 720..1800u32 {
            let i = ((y * 1920 + x) * 3) as usize;
            let (r, g, b) = (buf[i], buf[i + 1], buf[i + 2]);
            yellow += (r > 220 && g > 190 && b < 100) as u32;
            black += (r < 10 && g < 10 && b < 10) as u32;
        }
    }
    assert!(yellow > 2000, "yellow text: {yellow} px");
    assert!(black > 20000, "a black box: {black} px");
}
