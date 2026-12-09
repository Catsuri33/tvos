//! A frame one process's GPU drew, read by another (an app's frame in the
//! shell, decision 0044): the drawing context's buffer exported as
//! DMA-BUFs, imported by a second context as a texture, its pixels as
//! drawn. Skipped without a render node with OpenGL ES 3.

use glow::HasContext;
use std::os::fd::AsFd;
use matte_gl::compose::{Compositor, DmabufPlane};
use matte_gl::Gles;

fn node() -> Option<std::fs::File> {
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/dri/renderD128")
        .ok()
}

#[test]
fn a_buffer_drawn_by_one_context_is_read_by_another() {
    let (Some(a), Some(b)) = (node(), node()) else {
        eprintln!("skipped: no render node");
        return;
    };
    let (w, h) = (96u32, 54u32);
    // The app: a frame cleared to a colour, swapped, its buffer exported.
    let mut app = match Gles::new(a.as_fd(), matte_gl::ARGB8888, true) {
        Ok(g) => g,
        Err(e) => return eprintln!("skipped: {e}"),
    };
    app.create_surface((w, h), &[], false).unwrap();
    let gl = unsafe { glow::Context::from_loader_function_cstr(|n| app.get_proc_address(n)) };
    unsafe {
        gl.clear_color(0.2, 0.4, 0.8, 1.0);
        gl.clear(glow::COLOR_BUFFER_BIT);
    }
    app.swap_buffers().unwrap();
    let buf = app.lock_front().unwrap();
    let fds = app.export(buf.key).unwrap();
    assert_eq!(fds.len(), buf.planes as usize);

    // The shell: the buffer imported as a texture, read through a
    // framebuffer.
    let mut shell = Gles::new(b.as_fd(), matte_gl::ARGB8888, true).unwrap();
    shell.create_surface((16, 16), &[], false).unwrap();
    let mut c = match Compositor::new(&shell) {
        Ok(c) => c,
        Err(e) => return eprintln!("skipped: {e}"),
    };
    let planes: Vec<DmabufPlane> = fds
        .iter()
        .enumerate()
        .map(|(i, fd)| DmabufPlane {
            fd: fd.as_fd(),
            offset: buf.offsets[i],
            pitch: buf.pitches[i],
        })
        .collect();
    let image = c
        .import_rgba((w, h), buf.fourcc, buf.modifier, &planes)
        .unwrap();
    let sgl = unsafe { glow::Context::from_loader_function_cstr(|n| shell.get_proc_address(n)) };
    let mut px = vec![0u8; (w * h * 4) as usize];
    unsafe {
        let fb = sgl.create_framebuffer().unwrap();
        sgl.bind_framebuffer(glow::FRAMEBUFFER, Some(fb));
        sgl.framebuffer_texture_2d(
            glow::FRAMEBUFFER,
            glow::COLOR_ATTACHMENT0,
            glow::TEXTURE_2D,
            Some(glow::NativeTexture(image.texture())),
            0,
        );
        assert_eq!(
            sgl.check_framebuffer_status(glow::FRAMEBUFFER),
            glow::FRAMEBUFFER_COMPLETE
        );
        sgl.read_pixels(
            0,
            0,
            w as i32,
            h as i32,
            glow::RGBA,
            glow::UNSIGNED_BYTE,
            glow::PixelPackData::Slice(Some(&mut px)),
        );
        sgl.bind_framebuffer(glow::FRAMEBUFFER, None);
        sgl.delete_framebuffer(fb);
    }
    let got = &px[..4];
    let want = [51u8, 102, 204, 255];
    assert!(
        got.iter().zip(want).all(|(g, w)| g.abs_diff(w) <= 1),
        "{got:?} vs {want:?}"
    );
    c.release_rgba(image);
    app.release(buf.key);
}
