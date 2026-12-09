//! The UI drawn by the GPU (decision 0044): Slint's FemtoVG renderer on
//! OpenGL ES, with our own EGL context on a GBM device made on the
//! display's card (`tvos_gl`). Each frame is drawn into a buffer of a GBM
//! surface, which the display flips to as it is
//! (`KmsDisplay::present_gpu`): no copy.
//!
//! Video under the UI is drawn into the same frame by the GPU when no
//! display plane takes it (`tvos_gl::compose`): Slint calls us back once
//! the frame is cleared, before it draws the UI ([`GpuWindow::set_underlay`]).
//!
//! Where the CPU still needs the UI's pixels (the UI on a plane above
//! video, decision 0017; the TV in HDR, where the UI is converted into the
//! signal), the frame is drawn, then read back ([`GpuWindow::read_back`])
//! instead of shown, and only the rows that changed are handed on, so that
//! work still only touches what changed.

use slint::platform::femtovg_renderer::{FemtoVGRenderer, OpenGLInterface};
use slint::platform::{Renderer, WindowAdapter};
use slint::{PhysicalSize, Window};
use std::cell::{Cell, RefCell};
use std::ffi::CStr;
use std::num::NonZeroU32;
use std::rc::{Rc, Weak};
use tvos_display::kms::{GpuBuffer, KmsDisplay};
use tvos_gl::compose::Compositor;
use tvos_gl::Gles;

/// Draws the video under the UI: the compositor, the screen's size.
type Underlay = Box<dyn Fn(&mut Compositor, (u32, u32))>;

type Error = Box<dyn std::error::Error + Send + Sync>;

/// The context as FemtoVG sees it. While `readback` is set, a finished
/// frame isn't swapped: it is read into `pixels` (the surface's back
/// buffer is drawn again next time).
struct Context {
    gl: Rc<RefCell<Gles>>,
    readback: Rc<Cell<bool>>,
    pixels: Rc<RefCell<Vec<u8>>>,
}

unsafe impl OpenGLInterface for Context {
    fn ensure_current(&self) -> Result<(), Error> {
        Ok(self.gl.borrow().make_current()?)
    }

    fn swap_buffers(&self) -> Result<(), Error> {
        let gl = self.gl.borrow();
        if self.readback.get() {
            let size = gl.surface_size().ok_or("no surface")?;
            let mut px = self.pixels.borrow_mut();
            px.resize(size.0 as usize * size.1 as usize * 4, 0);
            return Ok(gl.read_pixels(size, &mut px)?);
        }
        Ok(gl.swap_buffers()?)
    }

    fn resize(&self, _: NonZeroU32, _: NonZeroU32) -> Result<(), Error> {
        // The surface is made again at the new size by the window.
        Ok(())
    }

    fn get_proc_address(&self, name: &CStr) -> *const std::ffi::c_void {
        self.gl.borrow().get_proc_address(name)
    }
}

pub struct GpuWindow {
    window: Window,
    renderer: FemtoVGRenderer,
    /// Video composition, if this GPU can (OpenGL ES 3, DMA-BUF import).
    /// Before `gl`: dropped while the context still exists.
    compositor: RefCell<Option<Compositor>>,
    underlay: RefCell<Option<Underlay>>,
    /// The frame being drawn has video under it.
    compose_now: Cell<bool>,
    gl: Rc<RefCell<Gles>>,
    size: Cell<PhysicalSize>,
    needs_redraw: Cell<bool>,
    readback: Rc<Cell<bool>>,
    pixels: Rc<RefCell<Vec<u8>>>,
    /// The last frame read back (top-down rows, RGBA): rows equal to it
    /// didn't change.
    previous: RefCell<Vec<u8>>,
    /// Buffers of the surface the display has, by key (to give back).
    held: RefCell<Vec<u64>>,
    /// The display refused the GPU's buffers (`why`): every frame is read
    /// back and shown through the display's own buffers.
    no_scanout: RefCell<Option<String>>,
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

/// The surface's format: ARGB, so that a frame read back over video keeps
/// its transparency; shown as XRGB (the display drops the alpha).
const FORMAT: u32 = tvos_gl::ARGB8888;

impl GpuWindow {
    /// The GPU's context on `display`'s card, and a surface of its size.
    /// Fails, saying why, when the GPU can't draw: no Mesa, no driver for
    /// it, EGL failing, or only an OpenGL on the CPU.
    pub fn new(display: &KmsDisplay) -> Result<Rc<Self>, String> {
        let modifiers = display.primary_modifiers(tvos_gl::XRGB8888);
        Self::on(display.card_fd(), display.size(), &modifiers, true, false)
    }

    /// The same on any DRM fd (a render node: headless runs, where frames
    /// are only read back), `cpu_ok`: accept an OpenGL on the CPU.
    pub fn on(
        fd: std::os::fd::BorrowedFd<'_>,
        size: (u32, u32),
        modifiers: &[u64],
        scanout: bool,
        cpu_ok: bool,
    ) -> Result<Rc<Self>, String> {
        let mut gl = Gles::new(fd, FORMAT, cpu_ok)?;
        gl.create_surface(size, modifiers, scanout)?;
        let compositor = match Compositor::new(&gl) {
            Ok(c) => Some(c),
            Err(e) => {
                log::warn!("gpu: video can't be composed by the GPU ({e}): the CPU does");
                None
            }
        };
        let gl = Rc::new(RefCell::new(gl));
        let readback = Rc::new(Cell::new(false));
        let pixels = Rc::new(RefCell::new(Vec::new()));
        let renderer = FemtoVGRenderer::new(Context {
            gl: gl.clone(),
            readback: readback.clone(),
            pixels: pixels.clone(),
        })
        .map_err(|e| format!("FemtoVG: {e}"))?;
        let g = Rc::new_cyclic(|w: &Weak<Self>| Self {
            window: Window::new(w.clone() as Weak<dyn WindowAdapter>),
            renderer,
            compositor: RefCell::new(compositor),
            underlay: RefCell::new(None),
            compose_now: Cell::new(false),
            gl,
            size: Cell::new(PhysicalSize::new(size.0, size.1)),
            needs_redraw: Cell::new(true),
            readback,
            pixels,
            previous: RefCell::new(Vec::new()),
            held: RefCell::new(Vec::new()),
            no_scanout: RefCell::new(None),
        });
        // Video goes in once the frame is cleared, before the UI.
        let weak = Rc::downgrade(&g);
        let r = g.window.set_rendering_notifier(move |state, _| {
            if let slint::RenderingState::BeforeRendering = state {
                if let Some(g) = weak.upgrade() {
                    g.draw_underlay();
                }
            }
        });
        if let Err(e) = r {
            log::warn!("gpu: no rendering notifier ({e:?}): video composed by the CPU");
            g.compositor.borrow_mut().take();
        }
        Ok(g)
    }

    /// The GPU can draw video under the UI.
    pub fn can_compose(&self) -> bool {
        self.compositor.borrow().is_some()
    }

    /// What draws the video under the UI, in frames drawn with
    /// [`Self::render_composed_and_present`].
    pub fn set_underlay(&self, f: impl Fn(&mut Compositor, (u32, u32)) + 'static) {
        *self.underlay.borrow_mut() = Some(Box::new(f));
    }

    fn draw_underlay(&self) {
        if !self.compose_now.get() {
            return;
        }
        let Some(size) = self.gl.borrow().surface_size() else {
            return;
        };
        if let (Some(c), Some(f)) = (
            self.compositor.borrow_mut().as_mut(),
            self.underlay.borrow().as_ref(),
        ) {
            f(c, size);
        }
    }

    /// `f` with the compositor, its context current (to let go of what
    /// it holds).
    pub fn with_compositor<R>(&self, f: impl FnOnce(&mut Compositor) -> R) -> Option<R> {
        self.gl.borrow().make_current().ok()?;
        self.compositor.borrow_mut().as_mut().map(f)
    }

    /// Draw the video (the underlay) and the UI over it, and show them.
    pub fn render_composed_and_present(&self, display: &mut KmsDisplay) -> Result<(), String> {
        self.compose_now.set(true);
        let r = self.render_and_present(display);
        self.compose_now.set(false);
        r
    }

    /// "Mesa Intel(R) Graphics (MTL), OpenGL ES 3.2 Mesa 26.2.8".
    pub fn describe(&self) -> String {
        let gl = self.gl.borrow();
        format!("{}, {}", gl.renderer, gl.version)
    }

    pub fn has_active_animations(&self) -> bool {
        self.window.has_active_animations()
    }

    /// A redraw was asked for since the last frame (and is now taken).
    pub fn take_redraw(&self) -> bool {
        self.needs_redraw.take()
    }

    /// A new screen size: a new surface (the display's framebuffers of the
    /// old one go).
    pub fn resize(&self, display: &mut KmsDisplay, size: (u32, u32)) -> Result<(), String> {
        display.take_released();
        display.forget_gpu_buffers();
        self.held.borrow_mut().clear();
        self.previous.borrow_mut().clear();
        let modifiers = display.primary_modifiers(tvos_gl::XRGB8888);
        self.gl
            .borrow_mut()
            .create_surface(size, &modifiers, true)?;
        self.needs_redraw.set(true);
        Ok(())
    }

    /// Draw the UI and show it as it is.
    pub fn render_and_present(&self, display: &mut KmsDisplay) -> Result<(), String> {
        self.readback.set(false);
        self.renderer.render().map_err(|e| e.to_string())?;
        let b = self.gl.borrow().lock_front()?;
        let buffer = GpuBuffer {
            key: b.key,
            width: b.width,
            height: b.height,
            fourcc: b.fourcc,
            modifier: b.modifier,
            planes: b.planes,
            handles: b.handles,
            pitches: b.pitches,
            offsets: b.offsets,
        };
        self.held.borrow_mut().push(b.key);
        let r = display.present_gpu(&buffer);
        self.give_back(display);
        r.map_err(|e| e.to_string())
    }

    /// Buffers the display no longer shows go back to the surface.
    pub fn give_back(&self, display: &mut KmsDisplay) {
        let gl = self.gl.borrow();
        let mut held = self.held.borrow_mut();
        for k in display.take_released() {
            if let Some(i) = held.iter().position(|&h| h == k) {
                held.swap_remove(i);
                gl.release(k);
            }
        }
    }

    pub fn no_scanout(&self) -> Option<String> {
        self.no_scanout.borrow().clone()
    }

    /// From now on every frame is read back: the display can't show the
    /// GPU's buffers.
    pub fn refuse_scanout(&self, why: String) {
        *self.no_scanout.borrow_mut() = Some(why);
    }

    /// Draw the UI and read it back: `row` is called with each row that
    /// changed since the last read (`all`: every row), top-down, as
    /// premultiplied RGBA. Returns the rows that changed, (start, end).
    pub fn read_back(
        &self,
        all: bool,
        mut row: impl FnMut(usize, &[[u8; 4]]),
    ) -> Result<Vec<(usize, usize)>, String> {
        self.readback.set(true);
        let r = self.renderer.render().map_err(|e| e.to_string());
        self.readback.set(false);
        r?;
        let (w, h) = self.gl.borrow().surface_size().ok_or("no surface")?;
        let (w, h) = (w as usize, h as usize);
        let px = self.pixels.borrow();
        let mut prev = self.previous.borrow_mut();
        let all = all || prev.len() != px.len();
        if prev.len() != px.len() {
            prev.resize(px.len(), 0);
        }
        let stride = w * 4;
        let mut changed: Vec<(usize, usize)> = Vec::new();
        for y in 0..h {
            // OpenGL's rows go from the bottom up.
            let src = &px[(h - 1 - y) * stride..(h - y) * stride];
            let old = &mut prev[y * stride..(y + 1) * stride];
            if !all && src == old {
                continue;
            }
            old.copy_from_slice(src);
            let rgba: &[[u8; 4]] =
                unsafe { std::slice::from_raw_parts(src.as_ptr() as *const [u8; 4], w) };
            row(y, rgba);
            match changed.last_mut() {
                Some(last) if last.1 == y => last.1 = y + 1,
                _ => changed.push((y, y + 1)),
            }
        }
        Ok(changed)
    }
}

/// Rows (start, end) as damage rectangles of a `width` wide screen.
pub fn row_rects(rows: &[(usize, usize)], width: u32) -> Vec<(i32, i32, u32, u32)> {
    rows.iter()
        .map(|&(a, b)| (0, a as i32, width, (b - a) as u32))
        .collect()
}
