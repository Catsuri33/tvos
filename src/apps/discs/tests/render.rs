//! DVD/Blu-ray, run headless (no shell): no disc, then a Blu-ray (the
//! demo: nothing read) with Play focused.

use std::path::{Path, PathBuf};
use std::process::Command;

fn render(name: &str, script: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("discs-render");
    std::fs::create_dir_all(&dir).unwrap();
    let out = dir.join(format!("{name}.png"));
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let status = Command::new(env!("CARGO_BIN_EXE_matte-discs"))
        .args(["--headless", "--data", &dir.join("data").to_string_lossy()])
        .args(["--script", &format!("{script} shot:{}", out.display())])
        .env("MATTE_POLICY_DIR", repo.join("policy"))
        .status()
        .expect("run matte-discs");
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

/// Inside the first row of the disc's list (white when focused).
const PLAY_ROW: (u32, u32) = (1200, 54 + 34 + 110 + 16 + 44);

#[test]
fn no_disc() {
    let p = render("empty", "wait:10");
    assert_eq!(pixel(&p, 10, 10), [0x0E, 0x0D, 0x0C], "ground");
    assert_ne!(pixel(&p, PLAY_ROW.0, PLAY_ROW.1), [0xFF, 0xFF, 0xFF]);
}

#[test]
fn a_blu_ray_with_play_focused() {
    let p = render("bluray", "disc-demo right");
    assert_eq!(pixel(&p, PLAY_ROW.0, PLAY_ROW.1), [0xFF, 0xFF, 0xFF]);
}

#[test]
fn an_audio_cd_plays_from_the_track_chosen() {
    let p = render("cd", "cd-demo right");
    assert_eq!(pixel(&p, PLAY_ROW.0, PLAY_ROW.1), [0xFF, 0xFF, 0xFF]);
}
