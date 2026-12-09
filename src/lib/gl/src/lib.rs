//! OpenGL ES through EGL on GBM (decision 0044): the context the shell's
//! and the apps' Slint UI is drawn with by FemtoVG, and the buffers it is
//! drawn into.
//!
//! libEGL and libgbm are opened at run time (`dlopen`), so a box without
//! Mesa, or with a driver that doesn't work, still starts: the caller
//! falls back to Slint's software renderer, and says why ([`Gles::new`]'s
//! error).
//!
//! The device is made on a DRM fd: the card the display drives (its
//! buffers can then be scanned out as they are, their handles are the
//! display's), or a render node (apps, which only share their buffers).

pub mod compose;
mod ffi;

use ffi::*;
use std::ffi::{c_void, CStr, CString};
use std::os::fd::{AsRawFd, BorrowedFd, OwnedFd};
use std::rc::Rc;

/// DRM formats (fourcc) a surface can be in.
pub const ARGB8888: u32 = u32::from_le_bytes(*b"AR24");
pub const XRGB8888: u32 = u32::from_le_bytes(*b"XR24");
/// 10 bits a colour: the screen in the TV's HDR signal, as the display
/// takes it (XRGB2101010), and as the GPU draws it (ARGB2101010: GL can
/// draw into RGB10_A2, not into RGB10; the display shows it as XRGB).
pub const XRGB2101010: u32 = u32::from_le_bytes(*b"XR30");
pub const ARGB2101010: u32 = u32::from_le_bytes(*b"AR30");
/// DRM_FORMAT_MOD_INVALID: no explicit modifier, the layout is implicit.
pub const MOD_INVALID: u64 = 0x00ff_ffff_ffff_ffff;

struct Libs {
    egl: Egl,
    ext: EglExt,
    gbm: Gbm,
    gl: Gl,
    _libs: [Lib; 2],
}

/// A buffer of the surface, as the display needs it to show it: one per
/// plane (handles on the device's fd, pitches, offsets), format and
/// modifier. `key` names it among the surface's buffers (they are reused).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Buffer {
    pub key: u64,
    pub width: u32,
    pub height: u32,
    pub fourcc: u32,
    pub modifier: u64,
    pub planes: u32,
    pub handles: [u32; 4],
    pub pitches: [u32; 4],
    pub offsets: [u32; 4],
}

/// An EGL display and OpenGL ES context on a GBM device, drawing into a
/// GBM surface (a few buffers, swapped).
pub struct Gles {
    l: Rc<Libs>,
    _fd: OwnedFd,
    device: *mut c_void,
    display: EGLDisplay,
    config: EGLConfig,
    context: EGLContext,
    format: u32,
    surface: Option<(*mut c_void, EGLSurface, (u32, u32))>,
    /// "Mesa Intel(R) Graphics (MTL)", "virgl (...)": GL_RENDERER.
    pub renderer: String,
    /// "OpenGL ES 3.2 Mesa 26.2.8": GL_VERSION.
    pub version: String,
    /// EGL's extensions on this display.
    pub egl_extensions: String,
}

fn cstr(p: *const std::ffi::c_char) -> String {
    if p.is_null() {
        String::new()
    } else {
        unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
    }
}

impl Libs {
    fn load() -> Result<Self, String> {
        let egl_lib = Lib::open(&["libEGL.so.1", "libEGL.so"])?;
        let gbm_lib = Lib::open(&["libgbm.so.1", "libgbm.so"])?;
        let egl = Egl::load(&egl_lib)?;
        let gbm = Gbm::load(&gbm_lib)?;
        let proc = |n: &str| {
            let c = CString::new(n).unwrap();
            unsafe { (egl.eglGetProcAddress)(c.as_ptr()) }
        };
        let gpd = proc("eglGetPlatformDisplayEXT");
        let gpd = if gpd.is_null() {
            proc("eglGetPlatformDisplay")
        } else {
            gpd
        };
        if gpd.is_null() {
            return Err("EGL has no eglGetPlatformDisplay".into());
        }
        let opt = |n: &str| {
            let p = proc(n);
            (!p.is_null()).then_some(p)
        };
        let ext = EglExt {
            get_platform_display: unsafe { fn_ptr(gpd) },
            create_image: opt("eglCreateImageKHR").map(|p| unsafe { fn_ptr(p) }),
            destroy_image: opt("eglDestroyImageKHR").map(|p| unsafe { fn_ptr(p) }),
            image_target_texture_2d: opt("glEGLImageTargetTexture2DOES")
                .map(|p| unsafe { fn_ptr(p) }),
            create_sync: opt("eglCreateSyncKHR").map(|p| unsafe { fn_ptr(p) }),
            destroy_sync: opt("eglDestroySyncKHR").map(|p| unsafe { fn_ptr(p) }),
            dup_native_fence_fd: opt("eglDupNativeFenceFDANDROID").map(|p| unsafe { fn_ptr(p) }),
        };
        let gl = Gl::load_with(proc)?;
        Ok(Self {
            egl,
            ext,
            gbm,
            gl,
            _libs: [egl_lib, gbm_lib],
        })
    }

    fn error(&self, what: &str) -> String {
        let e = unsafe { (self.egl.eglGetError)() };
        format!("{what} failed (EGL error {e:#x})")
    }
}

/// A GBM buffer object as the display takes it, named `key`.
///
/// # Safety
/// `bo` is a live buffer object of `g`'s device.
unsafe fn describe_bo(g: &Gbm, bo: *mut c_void, key: u64) -> Buffer {
    let planes = (g.gbm_bo_get_plane_count)(bo).clamp(1, 4) as u32;
    let mut b = Buffer {
        key,
        width: (g.gbm_bo_get_width)(bo),
        height: (g.gbm_bo_get_height)(bo),
        fourcc: (g.gbm_bo_get_format)(bo),
        modifier: (g.gbm_bo_get_modifier)(bo),
        planes,
        handles: [0; 4],
        pitches: [0; 4],
        offsets: [0; 4],
    };
    for p in 0..planes as usize {
        // The union's u32 member: the low half on little endian.
        b.handles[p] = (g.gbm_bo_get_handle_for_plane)(bo, p as i32) as u32;
        b.pitches[p] = (g.gbm_bo_get_stride_for_plane)(bo, p as i32);
        b.offsets[p] = (g.gbm_bo_get_offset)(bo, p as i32);
    }
    b
}

/// An OpenGL that runs on the CPU (Mesa's llvmpipe, softpipe): worse than
/// Slint's software renderer, which redraws only what changed.
pub fn is_cpu_renderer(renderer: &str) -> bool {
    let r = renderer.to_ascii_lowercase();
    ["llvmpipe", "softpipe", "swrast", "software rasterizer"]
        .iter()
        .any(|s| r.contains(s))
}

impl Gles {
    /// EGL with an OpenGL ES 3 context (2 if there is no 3) on the GBM
    /// device of `fd` (dup'ed: the caller keeps its own), for surfaces in
    /// `format` (ARGB8888 or XRGB8888), with a stencil buffer (FemtoVG
    /// fills paths with it). Fails when the GL found runs on the CPU and
    /// `cpu_ok` is false.
    pub fn new(fd: BorrowedFd<'_>, format: u32, cpu_ok: bool) -> Result<Self, String> {
        let l = Rc::new(Libs::load()?);
        let fd = fd
            .try_clone_to_owned()
            .map_err(|e| format!("dup of the DRM fd: {e}"))?;
        let device = unsafe { (l.gbm.gbm_create_device)(fd.as_raw_fd()) };
        if device.is_null() {
            return Err("gbm_create_device failed: no GBM backend for this GPU".into());
        }
        // From here on, `Drop` cleans up what was made.
        let mut g = Self {
            l: l.clone(),
            _fd: fd,
            device,
            display: std::ptr::null_mut(),
            config: std::ptr::null_mut(),
            context: std::ptr::null_mut(),
            format,
            surface: None,
            renderer: String::new(),
            version: String::new(),
            egl_extensions: String::new(),
        };
        let none = [EGL_NONE];
        g.display =
            unsafe { (l.ext.get_platform_display)(EGL_PLATFORM_GBM_KHR, device, none.as_ptr()) };
        if g.display.is_null() {
            return Err(l.error("eglGetPlatformDisplay(GBM)"));
        }
        let (mut major, mut minor) = (0, 0);
        if unsafe { (l.egl.eglInitialize)(g.display, &mut major, &mut minor) } != EGL_TRUE {
            g.display = std::ptr::null_mut();
            return Err(l.error("eglInitialize"));
        }
        g.egl_extensions = cstr(unsafe { (l.egl.eglQueryString)(g.display, EGL_EXTENSIONS) });
        if unsafe { (l.egl.eglBindAPI)(EGL_OPENGL_ES_API) } != EGL_TRUE {
            return Err(l.error("eglBindAPI(OpenGL ES)"));
        }
        g.config = g.choose_config()?;
        for version in [3, 2] {
            let attribs = [EGL_CONTEXT_MAJOR_VERSION, version, EGL_NONE];
            let c = unsafe {
                (l.egl.eglCreateContext)(
                    g.display,
                    g.config,
                    std::ptr::null_mut(),
                    attribs.as_ptr(),
                )
            };
            if !c.is_null() {
                g.context = c;
                break;
            }
        }
        if g.context.is_null() {
            return Err(l.error("eglCreateContext(OpenGL ES 3 or 2)"));
        }
        // Current without a surface (EGL_KHR_surfaceless_context, which
        // Mesa has) to ask what the GL is.
        if unsafe {
            (l.egl.eglMakeCurrent)(
                g.display,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                g.context,
            )
        } != EGL_TRUE
        {
            return Err(l.error("eglMakeCurrent without a surface"));
        }
        g.renderer = cstr(unsafe { (l.gl.glGetString)(GL_RENDERER) } as *const _);
        g.version = cstr(unsafe { (l.gl.glGetString)(GL_VERSION) } as *const _);
        let vendor = cstr(unsafe { (l.egl.eglQueryString)(g.display, EGL_VENDOR) });
        log::info!(
            "gl: EGL {major}.{minor} ({vendor}), {}, {}",
            g.renderer,
            g.version
        );
        if !cpu_ok && is_cpu_renderer(&g.renderer) {
            return Err(format!("the only OpenGL is {} (on the CPU)", g.renderer));
        }
        Ok(g)
    }

    fn choose_config(&self) -> Result<EGLConfig, String> {
        let l = &self.l;
        let alpha = if self.format == ARGB8888 { 8 } else { 0 };
        let attribs = [
            EGL_SURFACE_TYPE,
            EGL_WINDOW_BIT,
            EGL_RENDERABLE_TYPE,
            EGL_OPENGL_ES2_BIT,
            EGL_RED_SIZE,
            8,
            EGL_GREEN_SIZE,
            8,
            EGL_BLUE_SIZE,
            8,
            EGL_ALPHA_SIZE,
            alpha,
            EGL_STENCIL_SIZE,
            8,
            EGL_NONE,
        ];
        let mut configs = [std::ptr::null_mut(); 64];
        let mut n = 0;
        if unsafe {
            (l.egl.eglChooseConfig)(
                self.display,
                attribs.as_ptr(),
                configs.as_mut_ptr(),
                64,
                &mut n,
            )
        } != EGL_TRUE
            || n <= 0
        {
            return Err(l.error("eglChooseConfig(8-bit RGB, stencil)"));
        }
        // The one whose GBM format is ours: EGL may offer others first.
        configs[..n as usize]
            .iter()
            .copied()
            .find(|&c| {
                let mut id = 0;
                unsafe {
                    (l.egl.eglGetConfigAttrib)(self.display, c, EGL_NATIVE_VISUAL_ID, &mut id)
                };
                id as u32 == self.format
            })
            .ok_or_else(|| {
                format!(
                    "no EGL config for {} among {n}",
                    String::from_utf8_lossy(&self.format.to_le_bytes())
                )
            })
    }

    /// A surface of `size` to draw into, its buffers made for scanout with
    /// one of `modifiers` (those the display's plane takes; none: the
    /// driver's own layout). Replaces the one there was.
    pub fn create_surface(
        &mut self,
        (w, h): (u32, u32),
        modifiers: &[u64],
        scanout: bool,
    ) -> Result<(), String> {
        self.destroy_surface();
        let l = &self.l;
        let mut gs = std::ptr::null_mut();
        let mods: Vec<u64> = modifiers
            .iter()
            .copied()
            .filter(|&m| m != MOD_INVALID)
            .collect();
        if !mods.is_empty() {
            gs = unsafe {
                (l.gbm.gbm_surface_create_with_modifiers)(
                    self.device,
                    w,
                    h,
                    self.format,
                    mods.as_ptr(),
                    mods.len() as u32,
                )
            };
            if gs.is_null() {
                log::info!(
                    "gl: no GBM surface with the plane's {} modifiers: the driver's own layout",
                    mods.len()
                );
            }
        }
        if gs.is_null() {
            let flags = GBM_BO_USE_RENDERING | if scanout { GBM_BO_USE_SCANOUT } else { 0 };
            gs = unsafe { (l.gbm.gbm_surface_create)(self.device, w, h, self.format, flags) };
        }
        if gs.is_null() {
            return Err(format!("gbm_surface_create {w}x{h} failed"));
        }
        let es = unsafe {
            (l.egl.eglCreateWindowSurface)(self.display, self.config, gs, std::ptr::null())
        };
        if es.is_null() {
            unsafe { (l.gbm.gbm_surface_destroy)(gs) };
            return Err(l.error("eglCreateWindowSurface"));
        }
        self.surface = Some((gs, es, (w, h)));
        self.make_current()
    }

    fn destroy_surface(&mut self) {
        if let Some((gs, es, _)) = self.surface.take() {
            let l = &self.l;
            unsafe {
                (l.egl.eglMakeCurrent)(
                    self.display,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    self.context,
                );
                (l.egl.eglDestroySurface)(self.display, es);
                (l.gbm.gbm_surface_destroy)(gs);
            }
        }
    }

    pub fn surface_size(&self) -> Option<(u32, u32)> {
        self.surface.map(|s| s.2)
    }

    pub fn make_current(&self) -> Result<(), String> {
        let es = self.surface.map_or(std::ptr::null_mut(), |s| s.1);
        if unsafe { (self.l.egl.eglMakeCurrent)(self.display, es, es, self.context) } != EGL_TRUE {
            return Err(self.l.error("eglMakeCurrent"));
        }
        Ok(())
    }

    /// The frame drawn is done: it becomes the surface's front buffer
    /// ([`Self::lock_front`]).
    pub fn swap_buffers(&self) -> Result<(), String> {
        let (_, es, _) = self.surface.ok_or("no surface")?;
        if unsafe { (self.l.egl.eglSwapBuffers)(self.display, es) } != EGL_TRUE {
            return Err(self.l.error("eglSwapBuffers"));
        }
        Ok(())
    }

    pub fn get_proc_address(&self, name: &CStr) -> *const c_void {
        unsafe { (self.l.egl.eglGetProcAddress)(name.as_ptr()) }
    }

    /// The buffer just swapped, the surface's until [`Self::release`]d
    /// (when the display no longer shows it). The surface has only a few:
    /// release each once it's off screen.
    pub fn lock_front(&self) -> Result<Buffer, String> {
        let (gs, _, _) = self.surface.ok_or("no surface")?;
        let g = &self.l.gbm;
        let bo = unsafe { (g.gbm_surface_lock_front_buffer)(gs) };
        if bo.is_null() {
            return Err("gbm_surface_lock_front_buffer failed".into());
        }
        Ok(unsafe { describe_bo(g, bo, bo as u64) })
    }

    /// A buffer from [`Self::lock_front`] as DMA-BUFs, one fd per plane
    /// (for another process to read it).
    pub fn export(&self, key: u64) -> Result<Vec<OwnedFd>, String> {
        use std::os::fd::FromRawFd;
        let g = &self.l.gbm;
        let bo = key as *mut c_void;
        let planes = unsafe { (g.gbm_bo_get_plane_count)(bo) }.clamp(1, 4);
        (0..planes)
            .map(|p| {
                let fd = unsafe { (g.gbm_bo_get_fd_for_plane)(bo, p) };
                if fd < 0 {
                    Err(format!("gbm_bo_get_fd_for_plane({p}) failed"))
                } else {
                    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
                }
            })
            .collect()
    }

    /// Give a buffer from [`Self::lock_front`] back to the surface.
    pub fn release(&self, key: u64) {
        if let Some((gs, _, _)) = self.surface {
            unsafe { (self.l.gbm.gbm_surface_release_buffer)(gs, key as *mut c_void) };
        }
    }

    /// The frame drawn (before it is swapped), into `out` as RGBA, rows
    /// from the bottom up (OpenGL's order), `w` x `h`.
    pub fn read_pixels(&self, (w, h): (u32, u32), out: &mut [u8]) -> Result<(), String> {
        if out.len() < w as usize * h as usize * 4 {
            return Err("read_pixels: buffer too small".into());
        }
        let gl = &self.l.gl;
        unsafe {
            (gl.glPixelStorei)(GL_PACK_ALIGNMENT, 4);
            (gl.glReadPixels)(
                0,
                0,
                w as i32,
                h as i32,
                GL_RGBA,
                GL_UNSIGNED_BYTE,
                out.as_mut_ptr() as *mut c_void,
            );
            match (gl.glGetError)() {
                0 => Ok(()),
                e => Err(format!("glReadPixels failed (GL error {e:#x})")),
            }
        }
    }

    /// A fence that signals once the GPU has done everything asked of this
    /// context so far (what was just drawn), as a sync_file fd: for the
    /// display to wait on before it shows the buffer (KMS `IN_FENCE_FD`).
    /// None without EGL_ANDROID_native_fence_sync: the kernel's implicit
    /// fences on the buffer do it then.
    pub fn fence(&self) -> Option<OwnedFd> {
        use std::os::fd::FromRawFd;
        if !self
            .egl_extensions
            .contains("EGL_ANDROID_native_fence_sync")
        {
            return None;
        }
        let e = &self.l.ext;
        let (create, destroy, dup) = (e.create_sync?, e.destroy_sync?, e.dup_native_fence_fd?);
        let attribs = [
            EGL_SYNC_NATIVE_FENCE_FD_ANDROID,
            EGL_NO_NATIVE_FENCE_FD_ANDROID,
            EGL_NONE,
        ];
        unsafe {
            let sync = create(
                self.display,
                EGL_SYNC_NATIVE_FENCE_ANDROID,
                attribs.as_ptr(),
            );
            if sync.is_null() {
                return None;
            }
            // The fence exists once the commands before it are submitted.
            (self.l.gl.glFlush)();
            let fd = dup(self.display, sync);
            destroy(self.display, sync);
            (fd >= 0).then(|| OwnedFd::from_raw_fd(fd))
        }
    }

    /// Wait until the GPU has done everything asked so far.
    pub fn finish(&self) {
        unsafe { (self.l.gl.glFinish)() }
    }
}

impl Drop for Gles {
    fn drop(&mut self) {
        self.destroy_surface();
        let l = &self.l;
        unsafe {
            if !self.display.is_null() {
                (l.egl.eglMakeCurrent)(
                    self.display,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                );
                if !self.context.is_null() {
                    (l.egl.eglDestroyContext)(self.display, self.context);
                }
                (l.egl.eglTerminate)(self.display);
            }
            (l.gbm.gbm_device_destroy)(self.device);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opengl_on_the_cpu_is_recognised() {
        assert!(is_cpu_renderer("llvmpipe (LLVM 19.1.7, 256 bits)"));
        assert!(is_cpu_renderer("softpipe"));
        assert!(!is_cpu_renderer("Mesa Intel(R) Graphics (MTL)"));
        assert!(!is_cpu_renderer("virgl (Mesa Intel(R) Graphics (MTL))"));
    }

    /// On a machine with a GPU and Mesa: a context on its render node, a
    /// surface, a frame cleared and read back.
    /// `cargo test -p matte-gl -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn draws_on_this_machines_gpu() {
        let f = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open("/dev/dri/renderD128")
            .unwrap();
        use std::os::fd::AsFd;
        let mut g = Gles::new(f.as_fd(), ARGB8888, true).unwrap();
        println!("{} / {}", g.renderer, g.version);
        g.create_surface((64, 32), &[], false).unwrap();
        type ClearColor = unsafe extern "C" fn(f32, f32, f32, f32);
        type Clear = unsafe extern "C" fn(u32);
        let cc: ClearColor = unsafe { std::mem::transmute(g.get_proc_address(c"glClearColor")) };
        let cl: Clear = unsafe { std::mem::transmute(g.get_proc_address(c"glClear")) };
        unsafe {
            cc(1.0, 0.5, 0.0, 1.0);
            cl(0x4000);
        }
        let mut px = vec![0u8; 64 * 32 * 4];
        g.read_pixels((64, 32), &mut px).unwrap();
        assert_eq!(&px[..4], &[255, 128, 0, 255]);
        g.swap_buffers().unwrap();
        let b = g.lock_front().unwrap();
        println!("{b:?}");
        assert_eq!((b.width, b.height, b.fourcc), (64, 32, ARGB8888));
        g.release(b.key);
    }
}
