//! The fence a frame's drawing ends with (explicit sync, decision 0044):
//! a sync_file the display waits on (KMS IN_FENCE_FD). On a GPU whose EGL
//! has EGL_ANDROID_native_fence_sync (every Mesa driver), drawing gives
//! one, and it signals. Skipped without a render node.

use glow::HasContext;
use std::os::fd::{AsFd, AsRawFd};
use matte_gl::Gles;

#[test]
fn a_frame_ends_with_a_fence_that_signals() {
    let Ok(node) = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/dri/renderD128")
    else {
        return eprintln!("skipped: no render node");
    };
    let mut g = match Gles::new(node.as_fd(), matte_gl::ARGB8888, true) {
        Ok(g) => g,
        Err(e) => return eprintln!("skipped: {e}"),
    };
    if !g.egl_extensions.contains("EGL_ANDROID_native_fence_sync") {
        assert!(g.fence().is_none(), "no fence without the extension");
        return eprintln!("skipped: {} has no native fences", g.renderer);
    }
    g.create_surface((256, 256), &[], false).unwrap();
    let gl = unsafe { glow::Context::from_loader_function_cstr(|n| g.get_proc_address(n)) };
    unsafe {
        gl.clear_color(0.1, 0.2, 0.3, 1.0);
        gl.clear(glow::COLOR_BUFFER_BIT);
    }
    g.swap_buffers().unwrap();
    let fence = g.fence().expect("a fence after drawing");
    // A sync_file is readable once it signals.
    let mut pfd = libc::pollfd {
        fd: fence.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    let r = unsafe { libc::poll(&mut pfd, 1, 2000) };
    assert_eq!(r, 1, "the fence didn't signal in 2 s");
    let b = g.lock_front().unwrap();
    g.release(b.key);
}
