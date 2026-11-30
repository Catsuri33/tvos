//! What the player plays: a file, or a demo title.
//!
//! Demo titles (`demo://name?fps=24000/1001&duration_ms=5040000`, the Home
//! screen's catalogue) have no media behind them: they play as a generated
//! stream (FFmpeg test pattern and tone) at their own frame rate and
//! length, through the same decoder, clock and screen as everything else.
//! A generated stream can't seek, so a seek starts it again at the new
//! offset.

use tvos_av::Media;

#[derive(Debug, Clone, PartialEq)]
pub enum Source {
    File(String),
    Demo { name: String, fps: (u32, u32), duration_us: i64, offset_us: i64 },
}

impl Source {
    pub fn parse(uri: &str) -> Result<Self, String> {
        if let Some(rest) = uri.strip_prefix("demo://") {
            let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
            let mut fps = (24000, 1001);
            let mut duration_us = 30 * 60 * 1_000_000;
            for kv in query.split('&').filter(|s| !s.is_empty()) {
                match kv.split_once('=') {
                    Some(("fps", v)) => {
                        let (n, d) = v.split_once('/').unwrap_or((v, "1"));
                        fps = (n.parse().map_err(|_| "bad fps")?, d.parse().map_err(|_| "bad fps")?);
                    }
                    Some(("duration_ms", v)) => duration_us = v.parse::<i64>().map_err(|_| "bad duration")? * 1000,
                    _ => return Err(format!("unknown parameter `{kv}`")),
                }
            }
            let name = path.split('/').next().unwrap_or(path).replace('-', " ");
            return Ok(Self::Demo { name, fps, duration_us, offset_us: 0 });
        }
        Ok(Self::File(uri.strip_prefix("file://").unwrap_or(uri).into()))
    }

    /// The FFmpeg filter graph of a demo title from `offset_us` on.
    fn graph(fps: (u32, u32), secs: f64) -> String {
        format!(
            "testsrc2=size=1280x720:rate={}/{}:duration={secs:.3}[out0];\
             sine=frequency=440:beep_factor=4:sample_rate=48000:duration={secs:.3},aformat=channel_layouts=stereo[out1]",
            fps.0, fps.1
        )
    }

    pub fn open_at(&self, offset_us: i64) -> Result<Media, String> {
        match self {
            Self::File(path) => {
                let mut m = Media::open(path, false, true)?;
                if offset_us > 0 {
                    m.seek(offset_us)?;
                }
                Ok(m)
            }
            Self::Demo { fps, duration_us, .. } => {
                let secs = (duration_us - offset_us).max(1_000_000) as f64 / 1e6;
                Media::open(&Self::graph(*fps, secs), true, false)
            }
        }
    }

    /// Seek `media` to `to_us`.
    pub fn seek(&mut self, media: &mut Media, to_us: i64) -> Result<(), String> {
        match self {
            Self::File(_) => media.seek(to_us),
            Self::Demo { .. } => {
                *media = self.open_at(to_us)?;
                if let Self::Demo { offset_us, .. } = self {
                    *offset_us = to_us;
                }
                Ok(())
            }
        }
    }

    /// A decoded timestamp as a position in the title.
    pub fn media_us(&self, pts_us: i64) -> i64 {
        match self {
            Self::File(_) => pts_us,
            Self::Demo { offset_us, .. } => pts_us + offset_us,
        }
    }

    pub fn duration_us(&self) -> Option<i64> {
        match self {
            Self::File(_) => None,
            Self::Demo { duration_us, .. } => Some(*duration_us),
        }
    }

    pub fn fps(&self) -> Option<(u32, u32)> {
        match self {
            Self::File(_) => None,
            Self::Demo { fps, .. } => Some(*fps),
        }
    }

    /// The demo's name, or the file's name without its extension.
    pub fn title(&self) -> Option<String> {
        match self {
            Self::File(_) => None,
            Self::Demo { name, .. } => Some(name.clone()),
        }
    }

    pub fn file_stem(&self) -> Option<String> {
        match self {
            Self::File(p) => std::path::Path::new(p).file_stem().map(|s| s.to_string_lossy().into_owned()),
            Self::Demo { .. } => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tvos_av::Frame;

    #[test]
    fn demo_uri() {
        let s = Source::parse("demo://the-long-field/s01e05?fps=24000/1001&duration_ms=5040000").unwrap();
        assert_eq!(
            s,
            Source::Demo { name: "the long field".into(), fps: (24000, 1001), duration_us: 5_040_000_000, offset_us: 0 }
        );
        assert!(Source::parse("demo://x?bogus=1").is_err());
        assert_eq!(Source::parse("file:///run/media/a/b.mkv").unwrap(), Source::File("/run/media/a/b.mkv".into()));
    }

    #[test]
    fn a_demo_seek_restarts_the_stream_at_the_offset() {
        let mut s = Source::parse("demo://x?fps=25/1&duration_ms=10000").unwrap();
        let mut m = s.open_at(0).unwrap();
        s.seek(&mut m, 8_000_000).unwrap();
        let pts = loop {
            if let Frame::Video(p) = m.next().unwrap() {
                break s.media_us(p.unwrap());
            }
        };
        assert_eq!(pts, 8_000_000);
        let mut frames = 1;
        while m.next().unwrap() != Frame::End {
            frames += 1;
        }
        assert!(frames > 50, "2 s of video and audio remain");
    }
}
