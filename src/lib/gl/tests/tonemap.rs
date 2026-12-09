//! The compositor's tone mapping against the CPU's (decision 0044): the
//! same HDR10 frame, decoded by this machine's GPU (VA-API), tone-mapped
//! for an SDR screen by `tonemap.c` on the CPU and by the shader on the
//! decoder's own surface. They must agree within a few shades.
//!
//! Skipped without the ffmpeg CLI (to make the clip), a VA-API driver, or
//! a render node with OpenGL ES 3 and DMA-BUF import.

use std::os::fd::{AsFd, BorrowedFd};
use tvos_av::{Frame, Media, ToneMapping, Transfer, YcbcrEncoding};
use tvos_gl::compose::{Compositor, DmabufPlane, Frame as Picture, YuvDraw};
use tvos_gl::Gles;

const W: u32 = 1920;
const H: u32 = 1080;

fn clip() -> Option<std::path::PathBuf> {
    let path = std::env::temp_dir().join(format!("tvos-gl-hdr10-{}.mkv", std::process::id()));
    // Bright, saturated bars and gradients, coded as PQ BT.2020 10-bit
    // (as a UHD disc), 2.39:1 inside 16:9.
    let ok = std::process::Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=1920x804:rate=24:duration=1",
        ])
        .args([
            "-pix_fmt",
            "yuv420p10le",
            "-c:v",
            "libx265",
            "-preset",
            "ultrafast",
        ])
        .args([
            "-x265-params",
            "log-level=error:colorprim=bt2020:transfer=smpte2084:colormatrix=bt2020nc",
        ])
        .arg(&path)
        .status()
        .is_ok_and(|s| s.success());
    ok.then_some(path)
}

fn render_node() -> Option<std::fs::File> {
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/dri/renderD128")
        .ok()
}

#[test]
fn the_shader_tone_maps_as_the_cpu_does() {
    let Some(path) = clip() else {
        eprintln!("skipped: no ffmpeg CLI");
        return;
    };
    let Some(node) = render_node() else {
        eprintln!("skipped: no render node");
        return;
    };
    for profile in [
        ToneMapping::Natural,
        ToneMapping::Filmic,
        ToneMapping::Reference,
    ] {
        compare(&path, &node, profile);
    }
    let _ = std::fs::remove_file(path);
}

fn compare(path: &std::path::Path, node: &std::fs::File, profile: ToneMapping) {
    let mut m = Media::open(path.to_str().unwrap(), true).unwrap();
    m.set_video_output(W, H);
    m.set_tone_mapping(profile);
    // A few frames in: the CPU's tone mapping of the frame, then the
    // same frame as the decoder's surface (the TV "in HDR": not
    // tone-mapped by anyone but us).
    let mut cpu = vec![0u8; (W * H * 4) as usize];
    let mut seen = 0;
    while seen < 5 {
        if let Frame::Video(_) = m.next_frame().unwrap() {
            seen += 1;
        }
    }
    m.set_hdr_output(Transfer::Sdr);
    m.video(&mut cpu, W as usize * 4).unwrap();
    let tone = m.info().details.tone_map;
    m.set_hdr_output(Transfer::Pq);
    let pf = match m.video_plane(0).unwrap() {
        Ok(pf) => pf,
        Err(why) => {
            eprintln!("skipped: the frame isn't a GPU surface ({why})");
            return;
        }
    };
    let (surfaces, _) = m.plane_surfaces();
    let s = surfaces[pf.surface];
    // "Natural · PQ peak 1000 nits": the peak the CPU used.
    let peak: f32 = tone
        .split("peak ")
        .nth(1)
        .and_then(|p| p.split(' ').next())
        .and_then(|p| p.parse().ok())
        .unwrap_or(1000.0);

    let mut g = match Gles::new(node.as_fd(), tvos_gl::ARGB8888, true) {
        Ok(g) => g,
        Err(e) => return eprintln!("skipped: {e}"),
    };
    g.create_surface((W, H), &[], false).unwrap();
    let mut c = match Compositor::new(&g) {
        Ok(c) => c,
        Err(e) => return eprintln!("skipped: {e}"),
    };
    let fd = |i: usize| unsafe { BorrowedFd::borrow_raw(s.fds[i]) };
    let surface = c
        .import(
            s.size,
            s.fourcc,
            s.modifier,
            [
                DmabufPlane {
                    fd: fd(0),
                    offset: s.offsets[0],
                    pitch: s.pitches[0],
                },
                DmabufPlane {
                    fd: fd(1),
                    offset: s.offsets[1],
                    pitch: s.pitches[1],
                },
            ],
        )
        .unwrap();
    let draw = YuvDraw {
        src: pf.src,
        dst: pf.dst,
        encoding: match pf.encoding {
            YcbcrEncoding::Bt601 => 0,
            YcbcrEncoding::Bt709 => 1,
            YcbcrEncoding::Bt2020 => 2,
        },
        full_range: pf.full_range,
        transfer: 1,
        tone: profile as u8,
        peak_nits: peak,
    };
    // Black bars where the picture isn't, as the CPU's frame has.
    type Clear = unsafe extern "C" fn(u32);
    type ClearColor = unsafe extern "C" fn(f32, f32, f32, f32);
    unsafe {
        let cc: ClearColor = std::mem::transmute::<*const std::ffi::c_void, ClearColor>(
            g.get_proc_address(c"glClearColor"),
        );
        let cl: Clear =
            std::mem::transmute::<*const std::ffi::c_void, Clear>(g.get_proc_address(c"glClear"));
        cc(0.0, 0.0, 0.0, 1.0);
        cl(0x4000);
    }
    c.draw((W, H), Some(&Picture::Yuv(&surface, draw)), None)
        .unwrap();
    let mut gpu = vec![0u8; (W * H * 4) as usize];
    g.read_pixels((W, H), &mut gpu).unwrap();

    // Inside the picture, compared in 16x16 blocks: their average colour
    // (how each side rebuilds 4:2:0 chroma on a sharp edge differs by a
    // pixel; a wrong curve, matrix or range shows in whole blocks).
    let (x0, y0, w, h) = (pf.dst.0 as u32, pf.dst.1 as u32, pf.dst.2, pf.dst.3);
    let at_gpu = |x: u32, y: u32, c: usize| gpu[((H - 1 - y) * W * 4 + x * 4) as usize + c] as u32;
    let at_cpu = |x: u32, y: u32, c: usize| cpu[(y * W * 4 + x * 4) as usize + (2 - c)] as u32;
    let (mut sum, mut n, mut worst, mut far) = (0u64, 0u64, 0u32, 0u64);
    for by in (y0..y0 + h - 15).step_by(16) {
        for bx in (x0..x0 + w - 15).step_by(16) {
            let mut d = 0;
            for c in 0..3 {
                let (mut a, mut b) = (0, 0);
                for y in by..by + 16 {
                    for x in bx..bx + 16 {
                        a += at_gpu(x, y, c);
                        b += at_cpu(x, y, c);
                    }
                }
                d = d.max((a / 256).abs_diff(b / 256));
            }
            sum += d as u64;
            n += 1;
            worst = worst.max(d);
            far += (d > 6) as u64;
        }
    }
    if let Ok(dir) = std::env::var("TVOS_GL_DUMP") {
        // Both pictures, top-down RGB, for a look: ffmpeg -f rawvideo
        // -pix_fmt rgb24 -s 1920x1080 -i <file> out.png
        let mut a = Vec::new();
        let mut b = Vec::new();
        for y in 0..H {
            let gr = &gpu[((H - 1 - y) * W * 4) as usize..((H - y) * W * 4) as usize];
            let cr = &cpu[(y * W * 4) as usize..((y + 1) * W * 4) as usize];
            for x in 0..W as usize {
                a.extend_from_slice(&gr[x * 4..x * 4 + 3]);
                b.extend_from_slice(&[cr[x * 4 + 2], cr[x * 4 + 1], cr[x * 4]]);
            }
        }
        std::fs::write(format!("{dir}/gpu-{profile:?}.rgb"), a).unwrap();
        std::fs::write(format!("{dir}/cpu-{profile:?}.rgb"), b).unwrap();
    }
    let mean = sum as f64 / n as f64;
    eprintln!(
        "{profile:?} (peak {peak}): blocks differ by {mean:.2} on average, worst {worst}, {far} of {n} by more than 6"
    );
    c.release(surface);
    // Measured on Meteor Lake: 1.7 on average, 16 at worst (blocks across
    // a sharp edge). Flat colours agree within 3 levels (the CPU converts
    // to RGB with swscale's fixed point, the shader in floating point).
    // A wrong curve, matrix, range or transfer is tens of levels off.
    assert!(
        mean < 3.0,
        "{profile:?}: blocks differ by {mean} on average"
    );
    assert!(worst <= 24, "{profile:?}: a block differs by {worst}");
}
