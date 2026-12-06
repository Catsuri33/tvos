//! Catalogue, run headless (no shell): the repository's catalog.toml, and
//! what it does on OK. Headless, it says what it would do and never
//! downloads.

use std::path::{Path, PathBuf};
use std::process::Command;

/// Run `script` and shoot the screen: the picture and what the app logged.
fn render(name: &str, script: &str) -> (PathBuf, String) {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("catalog-render");
    std::fs::create_dir_all(&dir).unwrap();
    let out = dir.join(format!("{name}.png"));
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let run = Command::new(env!("CARGO_BIN_EXE_tvos-catalog"))
        .args(["--headless", "--data", &dir.join("data").to_string_lossy()])
        .args(["--script", &format!("{script} shot:{}", out.display())])
        .env("TVOS_POLICY_DIR", repo.join("policy"))
        .env(
            "TVOS_APPS_DIRS",
            format!(
                "{}:{}",
                repo.join("src/apps").display(),
                dir.join("apps").display()
            ),
        )
        .output()
        .expect("run tvos-catalog");
    assert!(run.status.success());
    (out, String::from_utf8_lossy(&run.stderr).into_owned())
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

/// The first action row of the page, and the second.
const ROW_1: (u32, u32) = (1200, 54 + 34 + 500 + 44);
const ROW_2: (u32, u32) = (1200, 54 + 34 + 500 + 96 + 44);
const WHITE: [u8; 3] = [0xFF, 0xFF, 0xFF];

#[test]
fn installs_an_app_that_isnt() {
    let (p, log) = render("install", "right");
    assert_eq!(pixel(&p, 10, 10), [0x0B, 0x0D, 0x10], "ground");
    assert_eq!(pixel(&p, ROW_1.0, ROW_1.1), WHITE, "Install focused");
    assert!(!log.contains("catalog: Install"), "{log}");
    let (_, log) = render("installing", "right ok");
    assert!(log.contains("catalog: Install tvos.jellyfin"), "{log}");
}

#[test]
fn updates_or_removes_an_app_that_is() {
    let (p, _) = render("update", "installed:tvos.jellyfin@0.0.1 right");
    assert_eq!(pixel(&p, ROW_1.0, ROW_1.1), WHITE, "Update first");
    assert_ne!(
        pixel(&p, ROW_2.0, ROW_2.1),
        [0x0B, 0x0D, 0x10],
        "then Remove"
    );

    // Removing asks for OK twice.
    let current = format!("installed:tvos.jellyfin@{}", jellyfin_version());
    let (_, log) = render("remove-asked", &format!("{current} right ok"));
    assert!(!log.contains("catalog: Remove"), "{log}");
    let (_, log) = render("remove", &format!("{current} right ok ok"));
    assert!(log.contains("catalog: Remove tvos.jellyfin"), "{log}");
}

/// The version catalog.toml offers.
fn jellyfin_version() -> String {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let p =
        tvos_policy_version(&std::fs::read_to_string(repo.join("policy/catalog.toml")).unwrap());
    p.expect("a version for tvos.jellyfin")
}

fn tvos_policy_version(text: &str) -> Option<String> {
    let start = text.find("id = \"tvos.jellyfin\"")?;
    let line = text[start..]
        .lines()
        .find(|l| l.starts_with("version = "))?;
    Some(
        line.trim_start_matches("version = ")
            .trim_matches('"')
            .to_string(),
    )
}
