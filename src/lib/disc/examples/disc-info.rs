//! What a disc holds, as the DVD/Blu-ray app sees it, and whether its main
//! title reads to the end:
//!
//!     cargo run -p matte-disc --example disc-info -- /run/media/sr0

use std::path::Path;

fn main() {
    let Some(root) = std::env::args().nth(1) else {
        eprintln!("usage: disc-info <mount point or disc folder>");
        std::process::exit(2);
    };
    let root = Path::new(&root);
    let Some(kind) = matte_disc::detect(root) else {
        eprintln!("{}: not a DVD-Video or Blu-ray", root.display());
        std::process::exit(1);
    };
    let disc = match matte_disc::Disc::open(root, kind) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    };
    println!(
        "{} {:?}, encrypted: {}, main: {:?}",
        kind.name(),
        disc.name,
        disc.encrypted,
        disc.main
    );
    for t in &disc.titles {
        println!(
            "  title {}: {} ms, {} angles, chapters {:?}",
            t.id, t.duration_ms, t.angles, t.chapters_ms
        );
        for s in &t.streams {
            println!(
                "    {} {:#x} {} {:?} {} ch",
                if s.audio { "audio" } else { "subtitle" },
                s.id,
                s.codec,
                s.language,
                s.channels
            );
        }
    }
    let Some(main) = disc.main_title() else {
        return;
    };
    let at = matte_disc::Location {
        kind,
        root: root.into(),
        title: main.id,
    };
    let mut r = match matte_disc::Reader::open(&at) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("{}: {e}", at.uri());
            std::process::exit(1);
        }
    };
    let mut buf = vec![0u8; 1 << 16];
    let mut total = 0u64;
    loop {
        match r.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => total += n as u64,
            Err(e) => {
                eprintln!("read at {total}: {e}");
                std::process::exit(1);
            }
        }
    }
    println!("{}: read {total} of {} bytes", at.uri(), r.size());
}
