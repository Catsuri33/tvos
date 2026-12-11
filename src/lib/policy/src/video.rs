//! video-decoders.toml: the decoders the player uses beside the GPU's.

use super::*;

/// FFmpeg's names of the codecs it has a stateful V4L2 M2M decoder for
/// (`<name>_v4l2m2m`, by codec).
pub const M2M_CODECS: [&str; 9] = [
    "h264",
    "hevc",
    "mpeg1video",
    "mpeg2video",
    "mpeg4",
    "h263",
    "vc1",
    "vp8",
    "vp9",
];

/// A codec decoded by a stateful V4L2 memory-to-memory decoder (decision
/// 0053), up to this coded size.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct M2mDecoder {
    pub codec: String,
    pub max_width: u32,
    pub max_height: u32,
}

/// video-decoders.toml.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VideoDecoderPolicy {
    /// Codecs a V4L2 M2M decoder decodes first (the Raspberry Pi 3's
    /// firmware decoder); none on most boards.
    pub v4l2_m2m: Vec<M2mDecoder>,
}

impl VideoDecoderPolicy {
    pub fn load() -> Result<Self> {
        Self::load_from(&policy_dir().join("video-decoders.toml"))
    }

    pub fn load_from(path: &Path) -> Result<Self> {
        let p: Self = load(path)?;
        p.validate(path)?;
        Ok(p)
    }

    pub fn parse(path: &Path, text: &str) -> Result<Self> {
        let p: Self = parse(path, text)?;
        p.validate(path)?;
        Ok(p)
    }

    fn validate(&self, path: &Path) -> Result<()> {
        for (i, d) in self.v4l2_m2m.iter().enumerate() {
            if !M2M_CODECS.contains(&d.codec.as_str()) {
                return Err(invalid(
                    path,
                    format!(
                        "v4l2_m2m: unknown codec `{}` (known: {})",
                        d.codec,
                        M2M_CODECS.join(", ")
                    ),
                ));
            }
            if d.max_width == 0 || d.max_height == 0 {
                return Err(invalid(
                    path,
                    format!("v4l2_m2m: `{}` with no room for a picture", d.codec),
                ));
            }
            if self.v4l2_m2m[..i].iter().any(|o| o.codec == d.codec) {
                return Err(invalid(
                    path,
                    format!("v4l2_m2m: `{}` listed twice", d.codec),
                ));
            }
        }
        Ok(())
    }
}
