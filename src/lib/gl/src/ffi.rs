//! libEGL and libgbm, opened with `dlopen`: a box (or a build host)
//! without Mesa still runs, and draws with the CPU.

use std::ffi::{c_char, c_int, c_void, CStr, CString};

pub type EGLDisplay = *mut c_void;
pub type EGLConfig = *mut c_void;
pub type EGLContext = *mut c_void;
pub type EGLSurface = *mut c_void;
pub type EGLImage = *mut c_void;
pub type EGLSync = *mut c_void;
pub type EGLint = i32;
pub type EGLBoolean = u32;
pub type EGLenum = u32;

pub const EGL_NONE: EGLint = 0x3038;
pub const EGL_TRUE: EGLBoolean = 1;
pub const EGL_VENDOR: EGLint = 0x3053;
pub const EGL_EXTENSIONS: EGLint = 0x3055;
pub const EGL_PLATFORM_GBM_KHR: EGLenum = 0x31D7;
pub const EGL_OPENGL_ES_API: EGLenum = 0x30A0;
pub const EGL_SURFACE_TYPE: EGLint = 0x3033;
pub const EGL_WINDOW_BIT: EGLint = 0x0004;
pub const EGL_RENDERABLE_TYPE: EGLint = 0x3040;
pub const EGL_OPENGL_ES2_BIT: EGLint = 0x0004;
pub const EGL_RED_SIZE: EGLint = 0x3024;
pub const EGL_GREEN_SIZE: EGLint = 0x3023;
pub const EGL_BLUE_SIZE: EGLint = 0x3022;
pub const EGL_ALPHA_SIZE: EGLint = 0x3021;
pub const EGL_STENCIL_SIZE: EGLint = 0x3026;
pub const EGL_NATIVE_VISUAL_ID: EGLint = 0x302E;
pub const EGL_CONTEXT_MAJOR_VERSION: EGLint = 0x3098;

// EGL_EXT_image_dma_buf_import(_modifiers).
pub const EGL_LINUX_DMA_BUF_EXT: EGLenum = 0x3270;
pub const EGL_WIDTH: EGLint = 0x3057;
pub const EGL_HEIGHT: EGLint = 0x3056;
pub const EGL_LINUX_DRM_FOURCC_EXT: EGLint = 0x3271;
/// FD, OFFSET, PITCH, MODIFIER_LO, MODIFIER_HI of planes 0 to 3.
pub const EGL_DMA_BUF_PLANES: [[EGLint; 5]; 4] = [
    [0x3272, 0x3273, 0x3274, 0x3443, 0x3444],
    [0x3275, 0x3276, 0x3277, 0x3445, 0x3446],
    [0x3278, 0x3279, 0x327A, 0x3447, 0x3448],
    [0x3440, 0x3441, 0x3442, 0x3449, 0x344A],
];

// EGL_ANDROID_native_fence_sync: a sync object as a sync_file fd.
pub const EGL_SYNC_NATIVE_FENCE_ANDROID: EGLenum = 0x3144;
pub const EGL_SYNC_NATIVE_FENCE_FD_ANDROID: EGLint = 0x3145;
pub const EGL_NO_NATIVE_FENCE_FD_ANDROID: EGLint = -1;

pub const GL_RENDERER: u32 = 0x1F01;
pub const GL_VERSION: u32 = 0x1F02;
pub const GL_RGBA: u32 = 0x1908;
pub const GL_UNSIGNED_BYTE: u32 = 0x1401;
pub const GL_PACK_ALIGNMENT: u32 = 0x0D05;

pub const GBM_BO_USE_SCANOUT: u32 = 1;
pub const GBM_BO_USE_RENDERING: u32 = 4;

/// A shared library opened for good: its functions stay valid while it
/// lives, and it is never closed (Mesa doesn't like being unloaded).
pub struct Lib(*mut c_void, &'static str);

impl Lib {
    /// The first of `names` that opens.
    pub fn open(names: &[&'static str]) -> Result<Self, String> {
        let mut last = String::new();
        for n in names {
            let c = CString::new(*n).unwrap();
            let h = unsafe { libc::dlopen(c.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
            if !h.is_null() {
                return Ok(Self(h, n));
            }
            last = dlerror();
        }
        Err(last)
    }

    /// The function `name`, as `T` (an `extern "C" fn` type).
    ///
    /// # Safety
    /// `T` must be the function's real signature.
    pub unsafe fn sym<T: Copy>(&self, name: &str) -> Result<T, String> {
        assert_eq!(std::mem::size_of::<T>(), std::mem::size_of::<*mut c_void>());
        let c = CString::new(name).unwrap();
        let p = libc::dlsym(self.0, c.as_ptr());
        if p.is_null() {
            return Err(format!("{} has no {name}", self.1));
        }
        Ok(std::mem::transmute_copy(&p))
    }
}

/// A function pointer from an address.
///
/// # Safety
/// `T` must be the function's real `extern "C" fn` type.
pub unsafe fn fn_ptr<T: Copy>(p: *const c_void) -> T {
    assert_eq!(
        std::mem::size_of::<T>(),
        std::mem::size_of::<*const c_void>()
    );
    std::mem::transmute_copy(&p)
}

fn dlerror() -> String {
    let e = unsafe { libc::dlerror() };
    if e.is_null() {
        "unknown dlopen error".into()
    } else {
        unsafe { CStr::from_ptr(e) }.to_string_lossy().into_owned()
    }
}

macro_rules! functions {
    ($name:ident { $( $f:ident : fn($($a:ty),*) $(-> $r:ty)? ; )* }) => {
        #[allow(non_snake_case)]
        pub struct $name {
            $( pub $f: unsafe extern "C" fn($($a),*) $(-> $r)?, )*
        }
        impl $name {
            #[allow(dead_code)]
            pub fn load(lib: &Lib) -> Result<Self, String> {
                unsafe {
                    Ok(Self { $( $f: lib.sym(stringify!($f))?, )* })
                }
            }
        }
    };
}

functions!(Egl {
    eglGetProcAddress: fn(*const c_char) -> *const c_void;
    eglGetError: fn() -> EGLint;
    eglInitialize: fn(EGLDisplay, *mut EGLint, *mut EGLint) -> EGLBoolean;
    eglTerminate: fn(EGLDisplay) -> EGLBoolean;
    eglQueryString: fn(EGLDisplay, EGLint) -> *const c_char;
    eglBindAPI: fn(EGLenum) -> EGLBoolean;
    eglChooseConfig: fn(EGLDisplay, *const EGLint, *mut EGLConfig, EGLint, *mut EGLint) -> EGLBoolean;
    eglGetConfigAttrib: fn(EGLDisplay, EGLConfig, EGLint, *mut EGLint) -> EGLBoolean;
    eglCreateContext: fn(EGLDisplay, EGLConfig, EGLContext, *const EGLint) -> EGLContext;
    eglDestroyContext: fn(EGLDisplay, EGLContext) -> EGLBoolean;
    eglCreateWindowSurface: fn(EGLDisplay, EGLConfig, *mut c_void, *const EGLint) -> EGLSurface;
    eglDestroySurface: fn(EGLDisplay, EGLSurface) -> EGLBoolean;
    eglMakeCurrent: fn(EGLDisplay, EGLSurface, EGLSurface, EGLContext) -> EGLBoolean;
    eglSwapBuffers: fn(EGLDisplay, EGLSurface) -> EGLBoolean;
});

/// EGL functions that come as extensions (through eglGetProcAddress).
pub struct EglExt {
    pub get_platform_display:
        unsafe extern "C" fn(EGLenum, *mut c_void, *const EGLint) -> EGLDisplay,
    /// EGL_KHR_image_base and GL_OES_EGL_image (None without them).
    pub create_image: Option<
        unsafe extern "C" fn(
            EGLDisplay,
            EGLContext,
            EGLenum,
            *mut c_void,
            *const EGLint,
        ) -> EGLImage,
    >,
    pub destroy_image: Option<unsafe extern "C" fn(EGLDisplay, EGLImage) -> EGLBoolean>,
    pub image_target_texture_2d: Option<unsafe extern "C" fn(u32, EGLImage)>,
    /// EGL_KHR_fence_sync with EGL_ANDROID_native_fence_sync (None
    /// without them).
    pub create_sync: Option<unsafe extern "C" fn(EGLDisplay, EGLenum, *const EGLint) -> EGLSync>,
    pub destroy_sync: Option<unsafe extern "C" fn(EGLDisplay, EGLSync) -> EGLBoolean>,
    pub dup_native_fence_fd: Option<unsafe extern "C" fn(EGLDisplay, EGLSync) -> EGLint>,
}

functions!(Gbm {
    gbm_create_device: fn(c_int) -> *mut c_void;
    gbm_device_destroy: fn(*mut c_void);
    gbm_surface_create: fn(*mut c_void, u32, u32, u32, u32) -> *mut c_void;
    gbm_surface_create_with_modifiers: fn(*mut c_void, u32, u32, u32, *const u64, u32) -> *mut c_void;
    gbm_surface_destroy: fn(*mut c_void);
    gbm_surface_lock_front_buffer: fn(*mut c_void) -> *mut c_void;
    gbm_surface_release_buffer: fn(*mut c_void, *mut c_void);
    gbm_bo_get_width: fn(*mut c_void) -> u32;
    gbm_bo_get_height: fn(*mut c_void) -> u32;
    gbm_bo_get_format: fn(*mut c_void) -> u32;
    gbm_bo_get_modifier: fn(*mut c_void) -> u64;
    gbm_bo_get_plane_count: fn(*mut c_void) -> c_int;
    gbm_bo_get_handle_for_plane: fn(*mut c_void, c_int) -> u64;
    gbm_bo_get_stride_for_plane: fn(*mut c_void, c_int) -> u32;
    gbm_bo_get_offset: fn(*mut c_void, c_int) -> u32;
    gbm_bo_get_fd_for_plane: fn(*mut c_void, c_int) -> c_int;
    gbm_bo_create: fn(*mut c_void, u32, u32, u32, u32) -> *mut c_void;
    gbm_bo_create_with_modifiers: fn(*mut c_void, u32, u32, u32, *const u64, u32) -> *mut c_void;
    gbm_bo_destroy: fn(*mut c_void);
});

functions!(Gl {
    glGetString: fn(u32) -> *const u8;
    glGetError: fn() -> u32;
    glPixelStorei: fn(u32, i32);
    glReadPixels: fn(i32, i32, i32, i32, u32, u32, *mut c_void);
    glFinish: fn();
    glFlush: fn();
});

impl Gl {
    /// GL functions through `eglGetProcAddress` (which may give core ones
    /// too, Mesa does).
    pub fn load_with(get: impl Fn(&str) -> *const c_void) -> Result<Self, String> {
        macro_rules! f {
            ($n:ident) => {{
                let p = get(stringify!($n));
                if p.is_null() {
                    return Err(format!("no {}", stringify!($n)));
                }
                unsafe { fn_ptr(p) }
            }};
        }
        Ok(Self {
            glGetString: f!(glGetString),
            glGetError: f!(glGetError),
            glPixelStorei: f!(glPixelStorei),
            glReadPixels: f!(glReadPixels),
            glFinish: f!(glFinish),
            glFlush: f!(glFlush),
        })
    }
}
