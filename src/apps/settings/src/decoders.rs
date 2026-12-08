//! The hardware video decoders the system recognizes, for Settings >
//! Diagnostics: VA-API on each GPU render node (libva, loaded at run time
//! so boxes without it still run), and the kernel's V4L2 memory-to-memory
//! decoders (the Raspberry Pi's, decision 0042).

use std::ffi::{c_char, c_int, c_void, CStr};
use std::fs::File;
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Api {
    Va,
    /// The driver parses the bitstream itself (V4L2 M2M).
    V4l2Stateful,
    /// The application parses it and hands over each frame's parameters
    /// (V4L2 request API).
    V4l2Stateless,
}

impl Api {
    pub fn label(self) -> &'static str {
        match self {
            Api::Va => "VA-API",
            Api::V4l2Stateful => "V4L2 stateful",
            Api::V4l2Stateless => "V4L2 stateless",
        }
    }
}

/// One decoding device and what it decodes.
#[derive(Debug, Clone, PartialEq)]
pub struct Device {
    pub api: Api,
    /// "/dev/dri/renderD128".
    pub node: String,
    /// What the driver calls itself: libva's vendor string, or the V4L2
    /// driver and card names.
    pub driver: String,
    pub codecs: Vec<Codec>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Codec {
    pub name: String,
    /// VA-API: the profiles ("Main · Main 10"); V4L2: the largest size.
    pub detail: String,
}

/// Every decoder found, VA-API first. Slow (loads drivers): call it off
/// the UI thread.
pub fn probe() -> Vec<Device> {
    let mut out = Vec::new();
    match Libva::load() {
        Some(va) => {
            for node in nodes("/dev/dri", "renderD") {
                if let Some(d) = va.probe(&node) {
                    out.push(d);
                }
            }
        }
        None => log::info!("decoders: no libva"),
    }
    for node in nodes("/dev", "video") {
        if let Some(d) = v4l2_probe(&node) {
            out.push(d);
        }
    }
    out
}

/// `dir/prefixN`, in N's order.
fn nodes(dir: &str, prefix: &str) -> Vec<String> {
    let mut found: Vec<(u32, String)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let n = name.strip_prefix(prefix)?.parse().ok()?;
            Some((n, format!("{dir}/{name}")))
        })
        .collect();
    found.sort();
    found.into_iter().map(|(_, p)| p).collect()
}

fn open(node: &str) -> Option<File> {
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(node)
        .ok()
}

// --------------------------------------------------------------- VA-API ----

/// Codec and profile of a `VAProfile` (va.h), in the order the page lists
/// them.
const VA_PROFILES: &[(i32, &str, &str)] = &[
    (13, "H.264", "Constrained Baseline"),
    (5, "H.264", "Baseline"),
    (6, "H.264", "Main"),
    (7, "H.264", "High"),
    (36, "H.264", "High 10"),
    (15, "H.264", "Multiview High"),
    (16, "H.264", "Stereo High"),
    (17, "HEVC", "Main"),
    (18, "HEVC", "Main 10"),
    (23, "HEVC", "Main 12"),
    (24, "HEVC", "Main 4:2:2 10"),
    (25, "HEVC", "Main 4:2:2 12"),
    (26, "HEVC", "Main 4:4:4"),
    (27, "HEVC", "Main 4:4:4 10"),
    (28, "HEVC", "Main 4:4:4 12"),
    (29, "HEVC", "SCC Main"),
    (30, "HEVC", "SCC Main 10"),
    (31, "HEVC", "SCC Main 4:4:4"),
    (34, "HEVC", "SCC Main 4:4:4 10"),
    (37, "VVC", "Main 10"),
    (38, "VVC", "Multilayer Main 10"),
    (32, "AV1", "Main"),
    (33, "AV1", "High"),
    (39, "AV1", "Professional"),
    (19, "VP9", "Profile 0"),
    (20, "VP9", "Profile 1"),
    (21, "VP9", "Profile 2"),
    (22, "VP9", "Profile 3"),
    (14, "VP8", "Version 0–3"),
    (0, "MPEG-2", "Simple"),
    (1, "MPEG-2", "Main"),
    (2, "MPEG-4 Part 2", "Simple"),
    (3, "MPEG-4 Part 2", "Advanced Simple"),
    (4, "MPEG-4 Part 2", "Main"),
    (8, "VC-1", "Simple"),
    (9, "VC-1", "Main"),
    (10, "VC-1", "Advanced"),
    (11, "H.263", "Baseline"),
    (12, "JPEG", "Baseline"),
];

const VA_ENTRYPOINT_VLD: c_int = 1;

/// The profiles that decode (have the VLD entry point), grouped by codec.
pub fn va_codecs(decodable: &[i32]) -> Vec<Codec> {
    let mut out: Vec<Codec> = Vec::new();
    for &(id, codec, profile) in VA_PROFILES {
        if !decodable.contains(&id) {
            continue;
        }
        match out.iter_mut().find(|c| c.name == codec) {
            Some(c) => {
                c.detail.push_str(" · ");
                c.detail.push_str(profile);
            }
            None => out.push(Codec {
                name: codec.into(),
                detail: profile.into(),
            }),
        }
    }
    out
}

type VaDisplay = *mut c_void;
type VaCallback = Option<unsafe extern "C" fn(*mut c_void, *const c_char)>;

/// libva's few functions the probe needs.
struct Libva {
    get_display_drm: unsafe extern "C" fn(c_int) -> VaDisplay,
    initialize: unsafe extern "C" fn(VaDisplay, *mut c_int, *mut c_int) -> c_int,
    terminate: unsafe extern "C" fn(VaDisplay) -> c_int,
    vendor: unsafe extern "C" fn(VaDisplay) -> *const c_char,
    max_profiles: unsafe extern "C" fn(VaDisplay) -> c_int,
    profiles: unsafe extern "C" fn(VaDisplay, *mut c_int, *mut c_int) -> c_int,
    max_entrypoints: unsafe extern "C" fn(VaDisplay) -> c_int,
    entrypoints: unsafe extern "C" fn(VaDisplay, c_int, *mut c_int, *mut c_int) -> c_int,
    /// vaSetErrorCallback and vaSetInfoCallback: libva writes to stderr
    /// otherwise (a node without a driver is no error here).
    quiet: [Option<unsafe extern "C" fn(VaDisplay, VaCallback, *mut c_void) -> VaCallback>; 2],
}

/// A symbol as the function pointer type `F` it is declared as.
///
/// # Safety
/// `F` must be a function pointer type matching the symbol's signature.
unsafe fn fn_ptr<F: Copy>(p: *mut c_void) -> F {
    debug_assert_eq!(std::mem::size_of::<F>(), std::mem::size_of::<*mut c_void>());
    std::mem::transmute_copy(&p)
}

impl Libva {
    fn load() -> Option<Self> {
        // SAFETY: dlopen/dlsym with NUL-terminated names; each symbol is
        // cast to its signature in va.h and va_drm.h.
        unsafe {
            let flags = libc::RTLD_NOW | libc::RTLD_LOCAL;
            let va = libc::dlopen(c"libva.so.2".as_ptr(), flags);
            let drm = libc::dlopen(c"libva-drm.so.2".as_ptr(), flags);
            if va.is_null() || drm.is_null() {
                return None;
            }
            let sym = |lib: *mut c_void, name: &CStr| {
                let p = libc::dlsym(lib, name.as_ptr());
                (!p.is_null()).then_some(p)
            };
            macro_rules! f {
                ($lib:expr, $name:expr) => {
                    fn_ptr(sym($lib, $name)?)
                };
            }
            macro_rules! opt {
                ($lib:expr, $name:expr) => {
                    sym($lib, $name).map(|p| fn_ptr(p))
                };
            }
            Some(Libva {
                get_display_drm: f!(drm, c"vaGetDisplayDRM"),
                initialize: f!(va, c"vaInitialize"),
                terminate: f!(va, c"vaTerminate"),
                vendor: f!(va, c"vaQueryVendorString"),
                max_profiles: f!(va, c"vaMaxNumProfiles"),
                profiles: f!(va, c"vaQueryConfigProfiles"),
                max_entrypoints: f!(va, c"vaMaxNumEntrypoints"),
                entrypoints: f!(va, c"vaQueryConfigEntrypoints"),
                quiet: [
                    opt!(va, c"vaSetErrorCallback"),
                    opt!(va, c"vaSetInfoCallback"),
                ],
            })
        }
    }

    fn probe(&self, node: &str) -> Option<Device> {
        let file = open(node)?;
        // SAFETY: the display lives while `file` does and is terminated
        // before it closes; buffers are sized as libva says.
        unsafe {
            let dpy = (self.get_display_drm)(file.as_raw_fd());
            if dpy.is_null() {
                return None;
            }
            for set in self.quiet.iter().flatten() {
                set(dpy, None, std::ptr::null_mut());
            }
            let (mut major, mut minor) = (0, 0);
            if (self.initialize)(dpy, &mut major, &mut minor) != 0 {
                (self.terminate)(dpy);
                return None;
            }
            let vendor = (self.vendor)(dpy);
            let driver = if vendor.is_null() {
                String::new()
            } else {
                CStr::from_ptr(vendor).to_string_lossy().into_owned()
            };
            let mut profiles = vec![0; (self.max_profiles)(dpy).max(0) as usize];
            let mut n = 0;
            let mut decodable = Vec::new();
            if (self.profiles)(dpy, profiles.as_mut_ptr(), &mut n) == 0 {
                let mut eps = vec![0; (self.max_entrypoints)(dpy).max(0) as usize];
                for &p in &profiles[..(n.max(0) as usize).min(profiles.len())] {
                    let mut m = 0;
                    if (self.entrypoints)(dpy, p, eps.as_mut_ptr(), &mut m) == 0
                        && eps[..(m.max(0) as usize).min(eps.len())].contains(&VA_ENTRYPOINT_VLD)
                    {
                        decodable.push(p);
                    }
                }
            }
            (self.terminate)(dpy);
            Some(Device {
                api: Api::Va,
                node: node.into(),
                driver,
                codecs: va_codecs(&decodable),
            })
        }
    }
}

// ----------------------------------------------------------------- V4L2 ----

#[repr(C)]
struct Capability {
    driver: [u8; 16],
    card: [u8; 32],
    bus_info: [u8; 32],
    version: u32,
    capabilities: u32,
    device_caps: u32,
    reserved: [u32; 3],
}

#[repr(C)]
struct FmtDesc {
    index: u32,
    kind: u32,
    flags: u32,
    description: [u8; 32],
    pixelformat: u32,
    mbus_code: u32,
    reserved: [u32; 3],
}

#[repr(C)]
struct FrameSizeEnum {
    index: u32,
    pixel_format: u32,
    kind: u32,
    /// discrete: width, height; stepwise and continuous: min width, max
    /// width, step, min height, max height, step.
    size: [u32; 6],
    reserved: [u32; 2],
}

const fn ioc(dir: u32, nr: u32, size: usize) -> u32 {
    (dir << 30) | ((size as u32) << 16) | ((b'V' as u32) << 8) | nr
}
const VIDIOC_QUERYCAP: u32 = ioc(2, 0, std::mem::size_of::<Capability>());
const VIDIOC_ENUM_FMT: u32 = ioc(3, 2, std::mem::size_of::<FmtDesc>());
const VIDIOC_ENUM_FRAMESIZES: u32 = ioc(3, 74, std::mem::size_of::<FrameSizeEnum>());

const CAP_VIDEO_M2M_MPLANE: u32 = 0x0000_4000;
const CAP_VIDEO_M2M: u32 = 0x0000_8000;
const CAP_DEVICE_CAPS: u32 = 0x8000_0000;
const BUF_TYPE_VIDEO_OUTPUT: u32 = 2;
const BUF_TYPE_VIDEO_OUTPUT_MPLANE: u32 = 10;
const FMT_FLAG_COMPRESSED: u32 = 1;
const FRMSIZE_TYPE_DISCRETE: u32 = 1;

fn fourcc(s: &[u8; 4]) -> u32 {
    u32::from_le_bytes(*s)
}

/// The codec of a V4L2 compressed format, and whether it is a stateless
/// one (videodev2.h).
pub fn v4l2_codec(format: u32) -> Option<(&'static str, bool)> {
    const FORMATS: &[(&[u8; 4], &str, bool)] = &[
        (b"H264", "H.264", false),
        (b"AVC1", "H.264", false),
        (b"M264", "H.264 MVC", false),
        (b"S264", "H.264", true),
        (b"HEVC", "HEVC", false),
        (b"S265", "HEVC", true),
        (b"AV1F", "AV1", true),
        (b"VP90", "VP9", false),
        (b"VP9F", "VP9", true),
        (b"VP80", "VP8", false),
        (b"VP8F", "VP8", true),
        (b"MPG2", "MPEG-2", false),
        (b"MG2S", "MPEG-2", true),
        (b"MPG1", "MPEG-1", false),
        (b"MPG4", "MPEG-4 Part 2", false),
        (b"XVID", "MPEG-4 Part 2", false),
        (b"VC1G", "VC-1", false),
        (b"VC1L", "VC-1", false),
        (b"H263", "H.263", false),
        (b"MJPG", "Motion JPEG", false),
        (b"JPEG", "JPEG", false),
        (b"FWHT", "FWHT", false),
        (b"SFWH", "FWHT", true),
    ];
    FORMATS
        .iter()
        .find(|(f, _, _)| fourcc(f) == format)
        .map(|&(_, name, stateless)| (name, stateless))
}

fn c_str(b: &[u8]) -> String {
    let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    String::from_utf8_lossy(&b[..end]).trim().to_string()
}

fn ioctl<T>(file: &File, req: u32, arg: &mut T) -> bool {
    // SAFETY: `arg` is the struct `req` encodes the size of.
    unsafe { libc::ioctl(file.as_raw_fd(), req as _, arg as *mut T) == 0 }
}

/// The largest frame the device takes in `format`.
fn max_size(file: &File, format: u32) -> Option<(u32, u32)> {
    let mut best: Option<(u32, u32)> = None;
    for index in 0..64 {
        // SAFETY: plain integers; zero is a valid value.
        let mut f: FrameSizeEnum = unsafe { std::mem::zeroed() };
        f.index = index;
        f.pixel_format = format;
        if !ioctl(file, VIDIOC_ENUM_FRAMESIZES, &mut f) {
            break;
        }
        let (w, h) = if f.kind == FRMSIZE_TYPE_DISCRETE {
            (f.size[0], f.size[1])
        } else {
            (f.size[1], f.size[4])
        };
        if best.is_none_or(|(bw, bh)| w * h > bw * bh) {
            best = Some((w, h));
        }
        if f.kind != FRMSIZE_TYPE_DISCRETE {
            break;
        }
    }
    best
}

/// A memory-to-memory device that takes compressed video in: a decoder.
/// (An encoder takes raw frames in and gives compressed ones out.)
fn v4l2_probe(node: &str) -> Option<Device> {
    let file = open(node)?;
    // SAFETY: plain integers and bytes; zero is a valid value.
    let mut cap: Capability = unsafe { std::mem::zeroed() };
    if !ioctl(&file, VIDIOC_QUERYCAP, &mut cap) {
        return None;
    }
    let caps = if cap.capabilities & CAP_DEVICE_CAPS != 0 {
        cap.device_caps
    } else {
        cap.capabilities
    };
    let kind = if caps & CAP_VIDEO_M2M_MPLANE != 0 {
        BUF_TYPE_VIDEO_OUTPUT_MPLANE
    } else if caps & CAP_VIDEO_M2M != 0 {
        BUF_TYPE_VIDEO_OUTPUT
    } else {
        return None;
    };
    let mut codecs: Vec<(Codec, Option<(u32, u32)>)> = Vec::new();
    let mut stateless = false;
    for index in 0..64 {
        // SAFETY: as above.
        let mut f: FmtDesc = unsafe { std::mem::zeroed() };
        f.index = index;
        f.kind = kind;
        if !ioctl(&file, VIDIOC_ENUM_FMT, &mut f) {
            break;
        }
        if f.flags & FMT_FLAG_COMPRESSED == 0 {
            continue;
        }
        let name = match v4l2_codec(f.pixelformat) {
            Some((name, s)) => {
                stateless |= s;
                name.to_string()
            }
            None => c_str(&f.description),
        };
        let size = max_size(&file, f.pixelformat);
        match codecs.iter_mut().find(|(c, _)| c.name == name) {
            Some((_, s)) => {
                if let Some((w, h)) = size {
                    if s.is_none_or(|(sw, sh)| w * h > sw * sh) {
                        *s = size;
                    }
                }
            }
            None => codecs.push((
                Codec {
                    name,
                    detail: String::new(),
                },
                size,
            )),
        }
    }
    if codecs.is_empty() {
        return None;
    }
    let driver = c_str(&cap.driver);
    let card = c_str(&cap.card);
    Some(Device {
        api: if stateless {
            Api::V4l2Stateless
        } else {
            Api::V4l2Stateful
        },
        node: node.into(),
        driver: if card.is_empty() || card == driver {
            driver
        } else {
            format!("{driver} · {card}")
        },
        codecs: codecs
            .into_iter()
            .map(|(mut c, size)| {
                c.detail = match size {
                    Some((w, h)) => format!("Up to {w} × {h}"),
                    None => "Yes".into(),
                };
                c
            })
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn va_profiles_grouped_by_codec() {
        // An Intel GPU: H.264, HEVC and VP9, plus a profile it can only
        // encode (not in the decodable list).
        let c = va_codecs(&[7, 6, 13, 17, 18, 19, 21]);
        let got: Vec<(&str, &str)> = c
            .iter()
            .map(|c| (c.name.as_str(), c.detail.as_str()))
            .collect();
        assert_eq!(
            got,
            vec![
                ("H.264", "Constrained Baseline · Main · High"),
                ("HEVC", "Main · Main 10"),
                ("VP9", "Profile 0 · Profile 2"),
            ]
        );
    }

    #[test]
    fn v4l2_formats() {
        assert_eq!(v4l2_codec(fourcc(b"S265")), Some(("HEVC", true)));
        assert_eq!(v4l2_codec(fourcc(b"H264")), Some(("H.264", false)));
        assert_eq!(v4l2_codec(fourcc(b"NV12")), None);
    }

    #[test]
    fn ioctl_numbers() {
        assert_eq!(VIDIOC_QUERYCAP, 0x8068_5600);
        assert_eq!(VIDIOC_ENUM_FMT, 0xC040_5602);
        assert_eq!(VIDIOC_ENUM_FRAMESIZES, 0xC02C_564A);
    }
}
