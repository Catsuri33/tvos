//! Video on a display plane (decision 0017).
//!
//! The player's frames, decoded on the GPU, are shown as they are: each
//! decoder surface, a DMA-BUF, becomes a framebuffer once, and goes on the
//! video plane (the primary plane, the bottom one), which scales it and
//! converts it from YCbCr. The UI goes on an overlay plane above it, with
//! its own alpha. One atomic commit per refresh changes both together.
//! Nothing of the picture passes through the CPU.

use super::{enum_value, find_prop, prop_value, Card};
use drm::buffer::{DrmFourcc, DrmModifier, Handle as BufferHandle, PlanarBuffer};
use drm::control::{
    atomic::AtomicModeReq, crtc, framebuffer, plane, property, Device as ControlDevice, FbCmd2Flags,
};
use std::io;
use std::os::fd::BorrowedFd;

const NV12: u32 = u32::from_le_bytes(*b"NV12");
const ARGB8888: u32 = u32::from_le_bytes(*b"AR24");
/// DRM_FORMAT_MOD_INVALID: the buffer's layout is implicit.
const MOD_INVALID: u64 = 0x00ff_ffff_ffff_ffff;

/// The properties a plane is driven with.
struct PlaneProps {
    fb_id: property::Handle,
    crtc_id: property::Handle,
    src: [property::Handle; 4],
    crtc_rect: [property::Handle; 4],
    /// COLOR_ENCODING and its values for BT.601, BT.709, BT.2020.
    encoding: Option<(property::Handle, [Option<u64>; 3])>,
    /// COLOR_RANGE and its values for limited, full.
    range: Option<(property::Handle, [Option<u64>; 2])>,
}

impl PlaneProps {
    fn read(card: &Card, p: plane::Handle) -> Option<Self> {
        let get = |n: &str| find_prop(card, p, n);
        let encoding = get("COLOR_ENCODING").map(|h| {
            (
                h,
                [
                    "ITU-R BT.601 YCbCr",
                    "ITU-R BT.709 YCbCr",
                    "ITU-R BT.2020 YCbCr",
                ]
                .map(|v| enum_value(card, p, "COLOR_ENCODING", v)),
            )
        });
        let range = get("COLOR_RANGE").map(|h| {
            (
                h,
                ["YCbCr limited range", "YCbCr full range"]
                    .map(|v| enum_value(card, p, "COLOR_RANGE", v)),
            )
        });
        Some(Self {
            fb_id: get("FB_ID")?,
            crtc_id: get("CRTC_ID")?,
            src: [get("SRC_X")?, get("SRC_Y")?, get("SRC_W")?, get("SRC_H")?],
            crtc_rect: [
                get("CRTC_X")?,
                get("CRTC_Y")?,
                get("CRTC_W")?,
                get("CRTC_H")?,
            ],
            encoding,
            range,
        })
    }
}

/// The two planes video playback uses on our CRTC.
pub(super) struct Planes {
    pub(super) video: plane::Handle,
    vp: PlaneProps,
    pub(super) ui: plane::Handle,
    up: PlaneProps,
    /// Formats the video plane takes.
    pub(super) formats: Vec<u32>,
}

/// The planes for video and UI on `crtc`: the primary plane if it takes
/// YCbCr (NV12), and an overlay plane above it that takes ARGB8888. Needs
/// the atomic API (asked for here). None if the driver has no such pair.
pub(super) fn find(card: &Card, crtc: crtc::Handle) -> Option<Planes> {
    use drm::ClientCapability;
    use drm::Device;
    if let Err(e) = card.set_client_capability(ClientCapability::Atomic, true) {
        log::info!("display: no atomic modesetting ({e}): video is composed by the CPU");
        return None;
    }
    let res = card.resource_handles().ok()?;
    let ours: Vec<(plane::Handle, plane::Info)> = card
        .plane_handles()
        .ok()?
        .into_iter()
        .filter_map(|h| card.get_plane(h).ok().map(|i| (h, i)))
        .filter(|(_, i)| res.filter_crtcs(i.possible_crtcs()).contains(&crtc))
        .collect();
    let kind = |h: plane::Handle, name: &str| {
        let v = prop_value(card, h, "type");
        v.is_some() && v == enum_value(card, h, "type", name)
    };
    let zpos = |h: plane::Handle| prop_value(card, h, "zpos");
    let (video, vinfo) = ours
        .iter()
        .find(|(h, i)| kind(*h, "Primary") && i.formats().contains(&NV12))?;
    let vz = zpos(*video);
    let (ui, _) = ours
        .iter()
        .filter(|(h, i)| kind(*h, "Overlay") && i.formats().contains(&ARGB8888))
        .filter(|(h, _)| match (vz, zpos(*h)) {
            (Some(v), Some(u)) => u > v,
            _ => true,
        })
        .min_by_key(|(h, _)| zpos(*h).unwrap_or(0))?;
    let planes = Planes {
        video: *video,
        vp: PlaneProps::read(card, *video)?,
        ui: *ui,
        up: PlaneProps::read(card, *ui)?,
        formats: vinfo.formats().to_vec(),
    };
    log::info!(
        "display: video plane {} ({} formats), UI plane {} above it",
        u32::from(planes.video),
        planes.formats.len(),
        u32::from(planes.ui)
    );
    Some(planes)
}

/// A DMA-BUF's layout, as the player's decoder made it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Dmabuf {
    pub width: u32,
    pub height: u32,
    pub fourcc: u32,
    pub modifier: u64,
    pub planes: u32,
    pub offsets: [u32; 4],
    pub pitches: [u32; 4],
}

/// A decoder surface as a framebuffer. The framebuffer keeps the memory
/// alive for the display even after the player let go.
#[derive(Debug)]
pub struct VideoFb {
    pub(super) fb: framebuffer::Handle,
}

impl VideoFb {
    pub fn handle(&self) -> framebuffer::Handle {
        self.fb
    }
}

struct Planar<'a> {
    d: &'a Dmabuf,
    /// Each plane's buffer handle.
    gem: [Option<BufferHandle>; 4],
    format: DrmFourcc,
}

impl PlanarBuffer for Planar<'_> {
    fn size(&self) -> (u32, u32) {
        (self.d.width, self.d.height)
    }
    fn format(&self) -> DrmFourcc {
        self.format
    }
    fn modifier(&self) -> Option<DrmModifier> {
        (self.d.modifier != MOD_INVALID).then(|| DrmModifier::from(self.d.modifier))
    }
    fn pitches(&self) -> [u32; 4] {
        self.d.pitches
    }
    fn handles(&self) -> [Option<BufferHandle>; 4] {
        self.gem
    }
    fn offsets(&self) -> [u32; 4] {
        self.d.offsets
    }
}

/// A framebuffer of the DMA-BUFs `fds` (one per plane of `d`, planes of
/// one buffer giving the same buffer).
pub(super) fn import(card: &Card, fds: &[BorrowedFd<'_>], d: &Dmabuf) -> io::Result<VideoFb> {
    let format = DrmFourcc::try_from(d.fourcc)
        .map_err(|_| io::Error::other(format!("unknown DRM format {:#x}", d.fourcc)))?;
    let n = d.planes as usize;
    if n == 0 || n > 4 || fds.len() < n {
        return Err(io::Error::other("bad plane count"));
    }
    let mut gem = [None; 4];
    let mut result = Ok(());
    for (g, fd) in gem.iter_mut().zip(fds).take(n) {
        // The same buffer twice gives the same handle.
        match card.prime_fd_to_buffer(*fd) {
            Ok(h) => *g = Some(h),
            Err(e) => {
                result = Err(e);
                break;
            }
        }
    }
    let fb = result.and_then(|()| {
        let p = Planar { d, gem, format };
        let flags = if d.modifier != MOD_INVALID {
            FbCmd2Flags::MODIFIERS
        } else {
            FbCmd2Flags::empty()
        };
        card.add_planar_framebuffer(&p, flags)
    });
    // The framebuffer holds the memory now. The handles go at once (each
    // once): a buffer imported twice gets the same handle, which closing
    // later for one framebuffer would take from the other.
    let mut closed: Vec<BufferHandle> = Vec::new();
    for h in gem.into_iter().flatten() {
        if !closed.contains(&h) {
            let _ = card.close_buffer(h);
            closed.push(h);
        }
    }
    Ok(VideoFb { fb: fb? })
}

pub(super) fn release(card: &Card, f: VideoFb) {
    let _ = card.destroy_framebuffer(f.fb);
}

/// Where a frame goes: the picture (x, y, w, h) of `fb`, onto (x, y, w, h)
/// of the screen; its YCbCr matrix (0 BT.601, 1 BT.709, 2 BT.2020) and range.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Placement {
    pub fb: framebuffer::Handle,
    pub src: [u32; 4],
    pub dst: (i32, i32, u32, u32),
    pub encoding: u8,
    pub full_range: bool,
}

/// A plane's content: framebuffer, CRTC, source and screen rectangles.
type PlaneSetup = (
    framebuffer::Handle,
    crtc::Handle,
    [u32; 4],
    (i32, i32, u32, u32),
);

fn set_plane(req: &mut AtomicModeReq, p: plane::Handle, pp: &PlaneProps, on: Option<PlaneSetup>) {
    use property::Value;
    match on {
        Some((fb, crtc, src, dst)) => {
            req.add_property(p, pp.fb_id, Value::Framebuffer(Some(fb)));
            req.add_property(p, pp.crtc_id, Value::CRTC(Some(crtc)));
            for (h, v) in pp.src.iter().zip(src) {
                // 16.16 fixed point.
                req.add_property(p, *h, Value::UnsignedRange((v as u64) << 16));
            }
            let rect = [dst.0 as i64, dst.1 as i64, dst.2 as i64, dst.3 as i64];
            for (i, (h, v)) in pp.crtc_rect.iter().zip(rect).enumerate() {
                req.add_property(
                    p,
                    *h,
                    if i < 2 {
                        Value::SignedRange(v)
                    } else {
                        Value::UnsignedRange(v as u64)
                    },
                );
            }
        }
        None => {
            req.add_property(p, pp.fb_id, Value::Framebuffer(None));
            req.add_property(p, pp.crtc_id, Value::CRTC(None));
        }
    }
}

impl Planes {
    /// A commit showing `video` with the UI framebuffer `ui` (full screen,
    /// `size`) over it, or no UI.
    pub(super) fn request(
        &self,
        crtc: crtc::Handle,
        size: (u32, u32),
        video: &Placement,
        ui: Option<framebuffer::Handle>,
    ) -> AtomicModeReq {
        let mut req = AtomicModeReq::new();
        set_plane(
            &mut req,
            self.video,
            &self.vp,
            Some((video.fb, crtc, video.src, video.dst)),
        );
        if let Some((h, values)) = &self.vp.encoding {
            if let Some(v) = values[video.encoding.min(2) as usize] {
                req.add_raw_property(self.video.into(), *h, v);
            }
        }
        if let Some((h, values)) = &self.vp.range {
            if let Some(v) = values[video.full_range as usize] {
                req.add_raw_property(self.video.into(), *h, v);
            }
        }
        let full = [0, 0, size.0, size.1];
        set_plane(
            &mut req,
            self.ui,
            &self.up,
            ui.map(|fb| (fb, crtc, full, (0, 0, size.0, size.1))),
        );
        req
    }

    /// A commit putting the UI back on the video plane alone (`fb`, full
    /// screen), the UI plane off: how the screen is outside playback.
    pub(super) fn request_ui_only(
        &self,
        crtc: crtc::Handle,
        size: (u32, u32),
        fb: framebuffer::Handle,
    ) -> AtomicModeReq {
        let mut req = AtomicModeReq::new();
        let full = [0, 0, size.0, size.1];
        set_plane(
            &mut req,
            self.video,
            &self.vp,
            Some((fb, crtc, full, (0, 0, size.0, size.1))),
        );
        set_plane(&mut req, self.ui, &self.up, None);
        req
    }
}
