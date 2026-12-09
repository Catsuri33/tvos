//! IPTV, run headless (no shell): no playlist yet, then one found on a
//! USB drive, added and read.

use std::path::{Path, PathBuf};
use std::process::Command;

fn render(name: &str, script: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("iptv-render");
    let data = dir.join(format!("data-{name}"));
    let _ = std::fs::remove_dir_all(&data);
    std::fs::create_dir_all(&dir).unwrap();
    let out = dir.join(format!("{name}.png"));
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let status = Command::new(env!("CARGO_BIN_EXE_matte-iptv"))
        .args(["--headless", "--data", &data.to_string_lossy()])
        .args(["--script", &format!("{script} shot:{}", out.display())])
        .env("MATTE_POLICY_DIR", repo.join("policy"))
        .status()
        .expect("run matte-iptv");
    assert!(status.success());
    out
}

fn pixel(png_path: &Path, x: u32, y: u32) -> [u8; 3] {
    let decoder = png::Decoder::new(std::fs::File::open(png_path).unwrap());
    let mut reader = decoder.read_info().unwrap();
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).unwrap();
    let i = ((y * info.width + x) * 3) as usize;
    [buf[i], buf[i + 1], buf[i + 2]]
}

const FOCUS: [u8; 3] = [0xFF, 0xFF, 0xFF];

#[test]
fn a_playlist_from_a_usb_drive() {
    let drive = Path::new(env!("CARGO_TARGET_TMPDIR")).join("iptv-drive");
    std::fs::create_dir_all(&drive).unwrap();
    std::fs::write(
        drive.join("Channels.m3u"),
        "#EXTM3U\n#EXTINF:-1,One\nhttp://127.0.0.1:9/one.ts\n#EXTINF:-1,Two\nhttp://127.0.0.1:9/two.ts\n",
    )
    .unwrap();
    // Add a playlist: its address first, the drive's file under it.
    let volume = format!("volume:STICK={}", drive.display());
    let p = render("add", &format!("{volume} right"));
    assert_eq!(pixel(&p, 1200, 242), FOCUS, "Playlist address focused");
    // The file, added: the playlist is on the left, focused, read.
    let p = render("added", &format!("{volume} right down ok"));
    assert_eq!(pixel(&p, 200, 233), FOCUS, "the new playlist, focused");
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("iptv-render/data-added");
    let kept = std::fs::read_to_string(dir.join("local-storage/playlists")).unwrap();
    assert!(kept.contains("\"channels\":2"), "{kept}");
    // Copied into the app's own folder: the stick can go.
    let copy = dir.join("playlists/1.m3u");
    assert_eq!(
        std::fs::read(&copy).unwrap(),
        std::fs::read(drive.join("Channels.m3u")).unwrap(),
        "the playlist, copied whole"
    );
}

#[test]
fn an_imported_playlist_is_read_from_its_copy_once_the_stick_is_gone() {
    let drive = Path::new(env!("CARGO_TARGET_TMPDIR")).join("iptv-drive-gone");
    std::fs::create_dir_all(&drive).unwrap();
    std::fs::write(
        drive.join("Mine.m3u8"),
        "#EXTM3U\n#EXTINF:-1,One\nhttp://127.0.0.1:9/one.ts\n#EXTINF:-1,Two\nhttp://127.0.0.1:9/two.ts\n#EXTINF:-1,Three\nhttp://127.0.0.1:9/three.ts\n",
    )
    .unwrap();
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("iptv-render/data-gone");
    let _ = std::fs::remove_dir_all(&dir);
    let run = |script: &str| {
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let status = Command::new(env!("CARGO_BIN_EXE_matte-iptv"))
            .args(["--headless", "--data", &dir.to_string_lossy()])
            .args(["--script", script])
            .env("MATTE_POLICY_DIR", repo.join("policy"))
            .status()
            .expect("run matte-iptv");
        assert!(status.success());
    };
    // Imported from the stick (Add a playlist, its file)…
    run(&format!("volume:STICK={} right down ok", drive.display()));
    // …then the stick is gone, and the playlist updated (Update now).
    std::fs::remove_dir_all(&drive).unwrap();
    std::fs::write(dir.join("local-storage/playlists"), {
        let k = std::fs::read_to_string(dir.join("local-storage/playlists")).unwrap();
        k.replace("\"channels\":3", "\"channels\":0")
    })
    .unwrap();
    run("right ok");
    let kept = std::fs::read_to_string(dir.join("local-storage/playlists")).unwrap();
    assert!(
        kept.contains("\"channels\":3"),
        "read from its copy: {kept}"
    );
    assert!(!kept.contains("\"error\""), "{kept}");
}
