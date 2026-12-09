//! The sample sandboxed app: an animation drawn in software into the
//! shell's memfd buffers (1280x720, scaled to the screen), and the first
//! entries of the viewer's drives read through the storage API. Back
//! leaves.

use std::time::Instant;
use matte_sdk::{App, Event};

const W: u32 = 1280;
const H: u32 = 720;

/// Moving diagonal bands, and a bar per drive entry found.
fn draw(px: &mut [u8], t: f32, entries: usize) {
    for y in 0..H as usize {
        for x in 0..W as usize {
            let v = ((x as f32 * 0.02 + y as f32 * 0.01 + t * 3.0).sin() * 0.5 + 0.5) * 255.0;
            let i = (y * W as usize + x) * 4;
            px[i] = (v * 0.2) as u8;
            px[i + 1] = (v * 0.6) as u8;
            px[i + 2] = (v * 0.4 + 40.0) as u8;
            px[i + 3] = 255;
        }
    }
    for n in 0..entries.min(20) {
        let y0 = 40 + n * 30;
        for y in y0..y0 + 20 {
            for x in 40..440 {
                let i = (y * W as usize + x) * 4;
                px[i..i + 4].copy_from_slice(&[240, 240, 240, 255]);
            }
        }
    }
}

fn main() {
    let app = match App::connect() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("oci-hello: can't reach the system: {e}");
            std::process::exit(2);
        }
    };
    // The viewer's drives: a bar for each entry at their root.
    let entries = match app.storage().and_then(|mut s| {
        let root = s.locations()?.into_iter().next();
        match root {
            Some(r) => s.list(&r.handle, 0).map(|(e, _)| e),
            None => Ok(Vec::new()),
        }
    }) {
        Ok(e) => {
            for x in &e {
                eprintln!("oci-hello: drive entry {:?} ({:?})", x.name, x.kind);
            }
            e.len()
        }
        Err(e) => {
            eprintln!("oci-hello: no storage: {e}");
            0
        }
    };
    // A toast, through org.matte.notify.v1 (decision 0040).
    match app.notify("OCI Hello is running in its sandbox", matte_sdk::Tone::Info, false) {
        Ok(()) => eprintln!("oci-hello: toast shown"),
        Err(e) => eprintln!("oci-hello: no toast: {e}"),
    }
    let mut surface = app.create_surface(W, H).expect("a surface");
    let start = Instant::now();
    let mut free = vec![true; surface.buffer_count()];
    let mut frames = 0u64;
    let draw_next = |surface: &mut matte_sdk::Surface, free: &mut Vec<bool>| {
        if let Some(i) = free.iter().position(|f| *f) {
            draw(surface.buffer_mut(i), start.elapsed().as_secs_f32(), entries);
            free[i] = false;
            if let Err(e) = surface.commit(i, &[]) {
                eprintln!("oci-hello: commit: {e}");
            }
        }
    };
    draw_next(&mut surface, &mut free);
    app.ready().expect("ready");
    for e in app.events() {
        match e {
            Event::Released(i) if i < free.len() => free[i] = true,
            Event::Frame => {
                frames += 1;
                if frames % 300 == 0 {
                    eprintln!("oci-hello: {frames} frames, {:.1}/s", frames as f32 / start.elapsed().as_secs_f32());
                }
                draw_next(&mut surface, &mut free);
            }
            Event::Action(a) if a == "back" => {
                let _ = app.request_quit();
            }
            Event::Stop | Event::Closed => break,
            _ => {}
        }
    }
}
