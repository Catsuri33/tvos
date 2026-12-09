//! Live TV, run headless (no shell), on its demo guide at a fixed time:
//! the filters focused first, then the guide.

use std::path::{Path, PathBuf};
use std::process::Command;

/// 2025-12-07 19:30 UTC.
const NOW: &str = "now:1765135800";

fn render(name: &str, script: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("tv-render");
    std::fs::create_dir_all(&dir).unwrap();
    let out = dir.join(format!("{name}.png"));
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let status = Command::new(env!("CARGO_BIN_EXE_matte-tv"))
        .args([
            "--headless",
            "--data",
            &dir.join(format!("data-{name}")).to_string_lossy(),
        ])
        .args([
            "--script",
            &format!("{NOW} live-demo {script} shot:{}", out.display()),
        ])
        .env("MATTE_POLICY_DIR", repo.join("policy"))
        .env("TZ", "UTC")
        .status()
        .expect("run matte-tv");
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

const FOCUS: [u8; 3] = [0xFF, 0xFF, 0xFF];

#[test]
fn the_filters_then_on_now_then_the_guide() {
    let p = render("filters", "wait:10");
    assert_eq!(pixel(&p, 0, 0), [0x0E, 0x0D, 0x0C], "ground");
    assert_eq!(pixel(&p, 110, 400), FOCUS, "All channels focused");
    let p = render("on-now", "down");
    assert_ne!(
        pixel(&p, 110, 400),
        FOCUS,
        "the filter, chosen but not focused"
    );
    assert_eq!(pixel(&p, 80, 600), FOCUS, "the first card's focus ring");
    // In the guide: the first programme of the first channel (it began
    // before the window: its block starts at the time line's start).
    let p = render("guide", "down down");
    assert_eq!(pixel(&p, 430, 440), FOCUS, "what is on now, focused");
    // Left from what is on now: the channel.
    let p = render("channel", "down down left");
    assert_eq!(pixel(&p, 110, 440), FOCUS, "the channel, focused");
    assert_ne!(pixel(&p, 430, 440), FOCUS);
}

#[test]
fn the_preview_is_asked_for_where_focus_rests_not_on_the_way() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("tv-render");
    std::fs::create_dir_all(&dir).unwrap();
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let out = Command::new(env!("CARGO_BIN_EXE_matte-tv"))
        .args([
            "--headless",
            "--data",
            &dir.join("data-preview").to_string_lossy(),
        ])
        // On now's card, then three channels down the guide, a key every
        // 200 ms, then a rest.
        .args([
            "--script",
            &format!("{NOW} live-demo down down down down wait:1500"),
        ])
        .env("MATTE_POLICY_DIR", repo.join("policy"))
        .env("TZ", "UTC")
        .output()
        .expect("run matte-tv");
    assert!(out.status.success());
    let log =
        String::from_utf8_lossy(&out.stderr).into_owned() + &String::from_utf8_lossy(&out.stdout);
    let asked: Vec<&str> = log
        .lines()
        .filter(|l| l.contains(r#""call":"preview""#))
        .collect();
    assert_eq!(asked.len(), 1, "once, where focus rested: {asked:?}");
    assert!(
        asked[0].contains(r#""channel":"copper-sport""#),
        "{}",
        asked[0]
    );
    assert!(
        asked[0].contains(r#""rect":{"x":1344,"y":96,"w":480,"h":270}"#),
        "{}",
        asked[0]
    );
}
