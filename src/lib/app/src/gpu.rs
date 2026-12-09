//! An app's UI drawn by the GPU (decision 0044): Slint's FemtoVG on OpenGL
//! ES, our own EGL context on a GBM device made on the render node the
//! shell named. Each frame is drawn into a buffer of a GBM surface, which
//! the shell reads as it is: the buffer's DMA-BUFs, exported once, their fd
//! numbers sent with the frame (`AppRequest::GpuFrame`). The shell gives
//! the buffer back (`AppEvent::Release`) once it no longer shows it.

use slint::platform::femtovg_renderer::{FemtoVGRenderer, OpenGLInterface};
use slint::platform::{Renderer, WindowAdapter};
use slint::{PhysicalSize, Window};
use std::cell::{Cell, RefCell};
use std::ffi::CStr;
use std::num::NonZeroU32;
use std::os::fd::{AsRawFd, OwnedFd};
use std::rc::{Rc, Weak};
use matte_gl::Gles;
use matte_ipc::app::AppRequest;

type Error = Box<dyn std::error::Error + Send + Sync>;

struct Context(Rc<RefCell<Gles>>);

unsafe impl OpenGLInterface for Context {
    fn ensure_current(&self) -> Result<(), Error> {
        Ok(self.0.borrow().make_current()?)
    }

    fn swap_buffers(&self) -> Result<(), Error> {
        Ok(self.0.borrow().swap_buffers()?)
    }

    fn resize(&self, _: NonZeroU32, _: NonZeroU32) -> Result<(), Error> {
        Ok(())
    }

    fn get_proc_address(&self, name: &CStr) -> *const std::ffi::c_void {
        self.0.borrow().get_proc_address(name)
    }
}

/// A buffer of the surface the shell has been told about: its key, the
/// index it goes by, its DMA-BUFs (kept open: the shell takes them from
/// this process when it first sees the buffer).
struct Exported {
    key: u64,
    index: u32,
    fds: Vec<OwnedFd>,
}

pub(crate) struct GpuWindow {
    window: Window,
    renderer: FemtoVGRenderer,
    gl: Rc<RefCell<Gles>>,
    size: Cell<PhysicalSize>,
    needs_redraw: Cell<bool>,
    exported: RefCell<Vec<Exported>>,
    next_index: Cell<u32>,
    /// Buffers the shell has (shown, or about to be).
    held: RefCell<Vec<u64>>,
}

impl WindowAdapter for GpuWindow {
    fn window(&self) -> &Window {
        &self.window
    }

    fn renderer(&self) -> &dyn Renderer {
        &self.renderer
    }

    fn size(&self) -> PhysicalSize {
        self.size.get()
    }

    fn set_size(&self, size: slint::WindowSize) {
        let sf = self.window.scale_factor();
        self.size.set(size.to_physical(sf));
        self.window
            .dispatch_event(slint::platform::WindowEvent::Resized {
                size: size.to_logical(sf),
            });
    }

    fn request_redraw(&self) {
        self.needs_redraw.set(true);
    }
}

impl GpuWindow {
    /// The GPU of `node` (a render node), drawing `size` frames. Fails,
    /// saying why, when it can't (then the app draws with the CPU).
    pub(crate) fn new(node: &str, size: (u32, u32)) -> Result<Rc<Self>, String> {
        let f = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(node)
            .map_err(|e| format!("{node}: {e}"))?;
        use std::os::fd::AsFd;
        let mut gl = Gles::new(f.as_fd(), matte_gl::ARGB8888, false)?;
        gl.create_surface(size, &[], false)?;
        let gl = Rc::new(RefCell::new(gl));
        let renderer =
            FemtoVGRenderer::new(Context(gl.clone())).map_err(|e| format!("FemtoVG: {e}"))?;
        log::info!("gpu: drawing with {}", gl.borrow().renderer);
        Ok(Rc::new_cyclic(|w: &Weak<Self>| Self {
            window: Window::new(w.clone() as Weak<dyn WindowAdapter>),
            renderer,
            gl,
            size: Cell::new(PhysicalSize::new(size.0, size.1)),
            needs_redraw: Cell::new(true),
            exported: RefCell::new(Vec::new()),
            next_index: Cell::new(0),
            held: RefCell::new(Vec::new()),
        }))
    }

    /// Frames of a new size from now on: a new surface.
    pub(crate) fn resize(&self, size: (u32, u32)) {
        self.exported.borrow_mut().clear();
        self.held.borrow_mut().clear();
        if let Err(e) = self.gl.borrow_mut().create_surface(size, &[], false) {
            log::error!("gpu: no surface at {}x{}: {e}", size.0, size.1);
        }
        self.needs_redraw.set(true);
    }

    /// Draw a frame if one is due: the request telling the shell about it.
    pub(crate) fn draw_if_needed(&self) -> Option<AppRequest> {
        if !self.needs_redraw.take() {
            return None;
        }
        if let Err(e) = self.renderer.render() {
            log::error!("gpu: drawing failed: {e}");
            return None;
        }
        let gl = self.gl.borrow();
        let b = match gl.lock_front() {
            Ok(b) => b,
            Err(e) => {
                log::error!("gpu: {e}");
                return None;
            }
        };
        let mut exported = self.exported.borrow_mut();
        if !exported.iter().any(|e| e.key == b.key) {
            match gl.export(b.key) {
                Ok(fds) => {
                    let index = self.next_index.get();
                    self.next_index.set(index.wrapping_add(1));
                    exported.push(Exported {
                        key: b.key,
                        index,
                        fds,
                    });
                }
                Err(e) => {
                    log::error!("gpu: {e}");
                    gl.release(b.key);
                    return None;
                }
            }
        }
        let e = exported.iter().find(|e| e.key == b.key).unwrap();
        self.held.borrow_mut().push(b.key);
        let mut fds = [-1; 4];
        for (i, fd) in e.fds.iter().enumerate().take(4) {
            fds[i] = fd.as_raw_fd();
        }
        Some(AppRequest::GpuFrame {
            buffer: e.index,
            fds,
            width: b.width,
            height: b.height,
            fourcc: b.fourcc,
            modifier: b.modifier,
            planes: b.planes,
            offsets: b.offsets,
            pitches: b.pitches,
        })
    }

    /// The shell gave buffer `index` back.
    pub(crate) fn release(&self, index: u32) {
        let Some(key) = self
            .exported
            .borrow()
            .iter()
            .find(|e| e.index == index)
            .map(|e| e.key)
        else {
            return;
        };
        let mut held = self.held.borrow_mut();
        if let Some(i) = held.iter().position(|&k| k == key) {
            held.swap_remove(i);
            self.gl.borrow().release(key);
        }
    }
}
