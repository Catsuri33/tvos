//! Jellyfin, run headless (no shell), with a made-up server (`demo` steps):
//! never a real one.

use std::path::{Path, PathBuf};
use std::process::Command;

const FOCUS: [u8; 3] = [0xFF, 0xFF, 0xFF];
const GROUND: [u8; 3] = [0x0B, 0x0D, 0x10];

/// Run `script` and shoot the screen: the picture and what the app logged
/// (what it asked the shell for).
fn render(name: &str, script: &str) -> (PathBuf, String) {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("jellyfin-render");
    std::fs::create_dir_all(&dir).unwrap();
    let out = dir.join(format!("{name}.png"));
    // Never signed in before.
    let data = dir.join(format!("data-{name}"));
    let _ = std::fs::remove_dir_all(&data);
    let run = Command::new(env!("CARGO_BIN_EXE_tvos-jellyfin"))
        .args(["--headless", "--data", &data.to_string_lossy()])
        .args(["--script", &format!("{script} shot:{}", out.display())])
        .output()
        .expect("run tvos-jellyfin");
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

#[test]
fn jellyfin_asks_for_a_server_then_the_address() {
    let (p, _) = render("setup", "");
    assert_eq!(
        pixel(&p, 1500, 440),
        FOCUS,
        "the server address row has the focus"
    );
    let (_, log) = render("address", "ok");
    assert!(
        log.contains(r#""title":"Server address""#) && log.contains(r#""layout":"address""#),
        "{log}"
    );
}

#[test]
fn the_library_is_a_grid_of_posters() {
    let (p, _) = render("library", "library-demo right");
    // The first poster has the focus ring; the sections' pane is ground.
    assert_eq!(pixel(&p, 468, 400), FOCUS, "the focused poster's ring");
    assert_eq!(pixel(&p, 440, 900), GROUND);
}

#[test]
fn signing_out_is_asked_first_and_answered_no_unless_yes_is_chosen() {
    // Account > Sign out: Cancel is focused.
    for no in ["ok", "back"] {
        let (_, log) = render(
            "sign-out-no",
            &format!("library-demo down down right down ok {no}"),
        );
        assert!(!log.contains("Signed out"), "{no}: {log}");
    }
    let (_, log) = render(
        "sign-out-yes",
        "library-demo down down right down ok down ok",
    );
    assert!(log.contains("Signed out of Jellyfin"), "{log}");
}

#[test]
fn search_is_above_the_films_and_finds_films_and_shows() {
    // Up from Films: Search; OK types what to look for.
    let (_, log) = render("search", "library-demo up ok");
    assert!(
        log.contains(r#""title":"Search""#) && log.contains(r#""done_label":"Search""#),
        "{log}"
    );
    // What was found: the first result has the focus, under the bar.
    let (p, _) = render("found", "library-demo up right search-demo down");
    assert_eq!(pixel(&p, 468, 400), FOCUS, "the first result's ring");
}

#[test]
fn a_film_plays_with_the_token_in_the_headers_only() {
    let (_, log) = render("play", "library-demo right ok ok");
    let play = log
        .lines()
        .find(|l| l.contains(r#""type":"play""#))
        .expect(&log);
    assert!(play.contains("/Videos/f000/stream?static=true"), "{play}");
    assert!(
        play.contains(r#""headers":[["Authorization","…"]]"#),
        "{play}"
    );
    assert!(!log.contains("Token="), "the token is never logged");
}
