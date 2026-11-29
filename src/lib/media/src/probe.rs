//! Media probing.
//!
//! Desktop builds probe with `ffprobe` when it is installed. The device image
//! does not ship ffprobe: there, probing moves in-process to libavformat when
//! the FFmpeg-based decoder lands (see docs/decisions/0003-player.md).

use std::process::Command;
use tvos_ipc::{DynamicRange, MediaInfo, Track};

pub fn probe(path: &str) -> Result<MediaInfo, String> {
    let out = Command::new("ffprobe")
        .args(["-v", "error", "-show_streams", "-show_format", "-of", "json", path])
        .output()
        .map_err(|e| format!("ffprobe unavailable: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    parse_ffprobe(path, &String::from_utf8_lossy(&out.stdout))
}

fn rational(s: &str) -> Option<(u32, u32)> {
    let (n, d) = s.split_once('/')?;
    let (n, d) = (n.parse().ok()?, d.parse().ok()?);
    (d != 0 && n != 0).then_some((n, d))
}

pub fn parse_ffprobe(uri: &str, json: &str) -> Result<MediaInfo, String> {
    let v: serde_json::Value = serde_json::from_str(json).map_err(|e| e.to_string())?;
    let streams = v["streams"].as_array().ok_or("no streams")?;
    let video = streams.iter().find(|s| s["codec_type"] == "video").ok_or("no video stream")?;
    let (num, den) = video["avg_frame_rate"]
        .as_str()
        .and_then(rational)
        .or_else(|| video["r_frame_rate"].as_str().and_then(rational))
        .ok_or("unknown frame rate")?;
    let dynamic_range = match video["color_transfer"].as_str() {
        Some("smpte2084") => DynamicRange::Hdr10,
        Some("arib-std-b67") => DynamicRange::Hlg,
        _ => DynamicRange::Sdr,
    };
    let tracks = |kind: &str| -> Vec<Track> {
        streams
            .iter()
            .filter(|s| s["codec_type"] == kind)
            .enumerate()
            .map(|(index, s)| Track {
                index,
                codec: s["codec_name"].as_str().unwrap_or("unknown").to_string(),
                language: s["tags"]["language"].as_str().map(str::to_string),
                channels: s["channels"].as_u64().map(|c| c as u32),
            })
            .collect()
    };
    let duration_ms = v["format"]["duration"]
        .as_str()
        .and_then(|d| d.parse::<f64>().ok())
        .map(|d| (d * 1000.0) as u64)
        .unwrap_or(0);
    let title = v["format"]["tags"]["title"].as_str().map(str::to_string).unwrap_or_else(|| {
        std::path::Path::new(uri).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
    });
    Ok(MediaInfo {
        uri: uri.to_string(),
        title,
        duration_ms,
        width: video["width"].as_u64().unwrap_or(0) as u32,
        height: video["height"].as_u64().unwrap_or(0) as u32,
        frame_rate_num: num,
        frame_rate_den: den,
        dynamic_range,
        audio_tracks: tracks("audio"),
        subtitle_tracks: tracks("subtitle"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ffprobe_json() {
        let json = r#"{
          "streams": [
            {"codec_type":"video","codec_name":"hevc","width":3840,"height":2160,
             "avg_frame_rate":"24000/1001","color_transfer":"smpte2084"},
            {"codec_type":"audio","codec_name":"truehd","channels":8,"tags":{"language":"eng"}},
            {"codec_type":"subtitle","codec_name":"hdmv_pgs_subtitle"}
          ],
          "format": {"duration":"5400.5","tags":{"title":"The Long Field"}}
        }"#;
        let m = parse_ffprobe("/media/x.mkv", json).unwrap();
        assert_eq!((m.frame_rate_num, m.frame_rate_den), (24000, 1001));
        assert_eq!(m.dynamic_range, DynamicRange::Hdr10);
        assert_eq!(m.audio_tracks[0].codec, "truehd");
        assert_eq!(m.duration_ms, 5_400_500);
        assert_eq!(m.title, "The Long Field");
    }
}
