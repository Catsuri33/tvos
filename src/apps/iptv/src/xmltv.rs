//! XMLTV guides (<https://github.com/XMLTV/xmltv/blob/master/xmltv.dtd>),
//! read as they stream in (they can be hundreds of megabytes): channels,
//! and the programmes of a time window.

use quick_xml::events::{BytesStart, Event};
use quick_xml::reader::Reader;
use std::collections::HashMap;
use std::io::BufRead;
use matte_live::Programme;

#[derive(Debug, Default)]
pub struct Guide {
    /// Channels by id: their names (the first is the main one) and icon.
    pub channels: HashMap<String, (Vec<String>, Option<String>)>,
    /// Programmes by channel id, in the order they came.
    pub programmes: HashMap<String, Vec<Programme>>,
}

impl Guide {
    /// The channel id of a playlist's channel: its `tvg-id`, else the
    /// guide's channel with its name.
    pub fn find(&self, tvg_id: &str, names: &[&str]) -> Option<&str> {
        if !tvg_id.is_empty() {
            if let Some((id, _)) = self.channels.get_key_value(tvg_id) {
                return Some(id);
            }
            if self.programmes.contains_key(tvg_id) {
                return self
                    .programmes
                    .get_key_value(tvg_id)
                    .map(|(k, _)| k.as_str());
            }
            // Ids differ in case only, now and then.
            if let Some(id) = self
                .channels
                .keys()
                .find(|k| k.eq_ignore_ascii_case(tvg_id))
            {
                return Some(id);
            }
        }
        let names: Vec<String> = names
            .iter()
            .filter(|n| !n.is_empty())
            .map(|n| n.to_lowercase())
            .collect();
        self.channels
            .iter()
            .find(|(_, (ns, _))| ns.iter().any(|n| names.contains(&n.to_lowercase())))
            .map(|(id, _)| id.as_str())
    }
}

/// "20251207193000 +0100" (seconds, offset optional: UTC) as seconds
/// since 1970.
pub fn parse_time(s: &str) -> Option<i64> {
    let s = s.trim();
    let (digits, offset) = match s.split_once(' ') {
        Some((d, o)) => (d, o.trim()),
        None => (s, ""),
    };
    let n = |a: usize, b: usize| digits.get(a..b)?.parse::<i64>().ok();
    let (y, mo, d) = (n(0, 4)?, n(4, 6)?, n(6, 8)?);
    let (h, mi) = (n(8, 10).unwrap_or(0), n(10, 12).unwrap_or(0));
    let sec = n(12, 14).unwrap_or(0);
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || sec > 60 {
        return None;
    }
    // Days since 1970 (civil to days, Howard Hinnant's).
    let y2 = if mo <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let doy = (153 * (if mo > 2 { mo - 3 } else { mo + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    let mut t = days * 86400 + h * 3600 + mi * 60 + sec;
    if let Some(sign) = offset.chars().next().filter(|c| *c == '+' || *c == '-') {
        let o = offset.get(1..5)?;
        let secs =
            o.get(0..2)?.parse::<i64>().ok()? * 3600 + o.get(2..4)?.parse::<i64>().ok()? * 60;
        t -= if sign == '+' { secs } else { -secs };
    }
    Some(t)
}

fn attr(e: &BytesStart, name: &str) -> Option<String> {
    e.try_get_attribute(name).ok().flatten().and_then(|a| {
        a.normalized_value(quick_xml::XmlVersion::Implicit1_0)
            .ok()
            .map(|v| v.trim().to_string())
    })
}

/// What is being read inside a `<programme>` or `<channel>`.
#[derive(Clone, Copy, PartialEq)]
enum Field {
    None,
    Title,
    SubTitle,
    Desc,
    Category,
    Episode { onscreen: bool },
    Rating,
    DisplayName,
}

/// "S2 E4" from xmltv_ns ("1.3.0/1": zero-based season, episode, part).
fn xmltv_ns(s: &str) -> String {
    let mut parts = s.split('.');
    let num = |p: Option<&str>| {
        p.and_then(|p| p.split('/').next())
            .and_then(|n| n.trim().parse::<u32>().ok())
            .map(|n| n + 1)
    };
    match (num(parts.next()), num(parts.next())) {
        (Some(s), Some(e)) => format!("S{s} E{e}"),
        (None, Some(e)) => format!("E{e}"),
        (Some(s), None) => format!("S{s}"),
        _ => String::new(),
    }
}

/// Read a guide, keeping the programmes that end after `from` and start
/// before `to`, for channels `wanted` keeps.
pub fn read<R: BufRead>(
    input: R,
    from: i64,
    to: i64,
    wanted: impl Fn(&str) -> bool,
) -> Result<Guide, String> {
    let mut reader = Reader::from_reader(input);
    reader.config_mut().trim_text(false);
    let mut buf = Vec::new();
    let mut guide = Guide::default();
    // The element being read: a programme (its channel), or a channel.
    let mut prog: Option<(String, Programme)> = None;
    let mut chan: Option<(String, Vec<String>, Option<String>)> = None;
    let mut field = Field::None;
    let mut text = String::new();
    let mut episode_onscreen = String::new();
    let mut episode_ns = String::new();
    loop {
        let ev = reader.read_event_into(&mut buf).map_err(|e| {
            format!(
                "the guide isn't valid XML (at byte {}): {e}",
                reader.error_position()
            )
        })?;
        match ev {
            Event::Eof => break,
            Event::Start(ref e) | Event::Empty(ref e) => {
                let empty = matches!(ev, Event::Empty(_));
                match e.name().as_ref() {
                    b"programme" => {
                        let channel = attr(e, "channel").unwrap_or_default();
                        let start = attr(e, "start").and_then(|s| parse_time(&s));
                        let stop = attr(e, "stop").and_then(|s| parse_time(&s));
                        prog = match (start, stop) {
                            (Some(start), Some(end))
                                if end > from && start < to && end > start && wanted(&channel) =>
                            {
                                Some((
                                    channel,
                                    Programme {
                                        start,
                                        end,
                                        ..Default::default()
                                    },
                                ))
                            }
                            // No stop: the next programme's start, later.
                            (Some(start), None) if start < to && wanted(&channel) => Some((
                                channel,
                                Programme {
                                    start,
                                    end: 0,
                                    ..Default::default()
                                },
                            )),
                            _ => None,
                        };
                        episode_onscreen.clear();
                        episode_ns.clear();
                        if empty {
                            prog = None;
                        }
                    }
                    b"channel" if !empty => {
                        chan = attr(e, "id").map(|id| (id, Vec::new(), None));
                    }
                    b"icon" => {
                        let src = attr(e, "src").filter(|s| !s.is_empty());
                        if let Some(c) = chan.as_mut() {
                            c.2 = c.2.take().or(src);
                        }
                    }
                    b"title" if prog.is_some() => field = Field::Title,
                    b"sub-title" if prog.is_some() => field = Field::SubTitle,
                    b"desc" if prog.is_some() => field = Field::Desc,
                    b"category" if prog.is_some() => field = Field::Category,
                    b"episode-num" if prog.is_some() => {
                        let onscreen = attr(e, "system").as_deref() == Some("onscreen");
                        field = Field::Episode { onscreen };
                    }
                    b"value" if prog.is_some() => field = Field::Rating,
                    b"display-name" if chan.is_some() => field = Field::DisplayName,
                    _ => {}
                }
                if empty {
                    field = Field::None;
                }
                text.clear();
            }
            Event::Text(e) if field != Field::None => {
                text.push_str(&e.xml10_content().map_err(|e| e.to_string())?);
            }
            Event::CData(e) if field != Field::None => {
                text.push_str(&e.decode().map_err(|e| e.to_string())?);
            }
            Event::GeneralRef(e) if field != Field::None => {
                if let Ok(Some(c)) = e.resolve_char_ref() {
                    text.push(c);
                } else {
                    match e.decode().map_err(|e| e.to_string())?.as_ref() {
                        "amp" => text.push('&'),
                        "lt" => text.push('<'),
                        "gt" => text.push('>'),
                        "quot" => text.push('"'),
                        "apos" => text.push('\''),
                        _ => {}
                    }
                }
            }
            Event::End(ref e) => {
                let t = text.trim();
                if let Some((_, p)) = prog.as_mut() {
                    match field {
                        // The first of each (others are other languages).
                        Field::Title if p.title.is_empty() => p.title = t.into(),
                        Field::SubTitle if p.subtitle.is_empty() => p.subtitle = t.into(),
                        Field::Desc if p.description.is_empty() => {
                            p.description = t.chars().take(1500).collect()
                        }
                        Field::Category if !t.is_empty() && p.categories.len() < 6 => {
                            if !p.categories.iter().any(|c| c == t) {
                                p.categories.push(t.into());
                            }
                        }
                        Field::Episode { onscreen: true } => episode_onscreen = t.into(),
                        Field::Episode { onscreen: false } => episode_ns = xmltv_ns(t),
                        Field::Rating if p.rating.is_empty() => p.rating = t.into(),
                        _ => {}
                    }
                }
                if let (Some(c), Field::DisplayName) = (chan.as_mut(), field) {
                    if !t.is_empty() {
                        c.1.push(t.into());
                    }
                }
                field = Field::None;
                text.clear();
                match e.name().as_ref() {
                    b"programme" => {
                        if let Some((channel, mut p)) = prog.take() {
                            p.episode = if !episode_ns.is_empty() {
                                episode_ns.clone()
                            } else {
                                episode_onscreen.chars().take(40).collect()
                            };
                            if !p.title.is_empty() {
                                guide.programmes.entry(channel).or_default().push(p);
                            }
                        }
                    }
                    b"channel" => {
                        if let Some((id, names, icon)) = chan.take() {
                            guide.channels.insert(id, (names, icon));
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        buf.clear();
    }
    // Programmes without a stop end where the next starts; others are
    // kept as they are (the shell orders them and cuts overlaps).
    for list in guide.programmes.values_mut() {
        list.sort_by_key(|p| p.start);
        for i in 0..list.len() {
            if list[i].end == 0 {
                list[i].end = list.get(i + 1).map_or(list[i].start + 3600, |n| n.start);
            }
        }
        list.retain(|p| p.end > from && p.end > p.start);
    }
    Ok(guide)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_with_and_without_an_offset() {
        // 2025-12-07 19:30:00 UTC.
        assert_eq!(parse_time("20251207193000 +0000"), Some(1_765_135_800));
        assert_eq!(parse_time("20251207203000 +0100"), Some(1_765_135_800));
        assert_eq!(parse_time("20251207143000 -0500"), Some(1_765_135_800));
        assert_eq!(parse_time("20251207193000"), Some(1_765_135_800));
        assert_eq!(parse_time("202512071930"), Some(1_765_135_800));
        assert_eq!(parse_time("1970010100000"), Some(0));
        assert_eq!(parse_time("2025130119"), None);
        assert_eq!(parse_time("x"), None);
    }

    #[test]
    fn reads_channels_and_programmes_in_the_window() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<tv>
  <channel id="news.uk"><display-name>News 24</display-name><icon src="http://l/n.png"/></channel>
  <channel id="film.uk"><display-name lang="en">Film Four</display-name></channel>
  <programme start="20251207190000 +0000" stop="20251207200000 +0000" channel="news.uk">
    <title lang="en">Tom &amp; Jerry&#39;s News</title>
    <title lang="fr">Les infos</title>
    <sub-title>Evening</sub-title>
    <desc><![CDATA[What <happened> today.]]></desc>
    <category>News</category><category>Current affairs</category>
    <episode-num system="xmltv_ns">1.3.0/1</episode-num>
    <rating system="UK"><value>PG</value></rating>
  </programme>
  <programme start="20251207200000 +0000" channel="news.uk"><title>Late</title></programme>
  <programme start="20251207210000 +0000" stop="20251207220000 +0000" channel="news.uk"><title>Night</title></programme>
  <programme start="20251201100000 +0000" stop="20251201110000 +0000" channel="news.uk"><title>Old</title></programme>
  <programme start="20251207190000 +0000" stop="20251207200000 +0000" channel="other"><title>Unwanted</title></programme>
</tv>"#;
        let from = 1_765_133_000; // 18:43
        let g = read(xml.as_bytes(), from, from + 86400, |c| c != "other").unwrap();
        assert_eq!(g.channels["news.uk"].0, ["News 24"]);
        assert_eq!(g.channels["news.uk"].1.as_deref(), Some("http://l/n.png"));
        let p = &g.programmes["news.uk"];
        assert_eq!(p.len(), 3, "the old one is left out");
        assert_eq!(p[0].title, "Tom & Jerry's News");
        assert_eq!(p[0].subtitle, "Evening");
        assert_eq!(p[0].description, "What <happened> today.");
        assert_eq!(p[0].categories, ["News", "Current affairs"]);
        assert_eq!(p[0].episode, "S2 E4");
        assert_eq!(p[0].rating, "PG");
        assert_eq!(p[1].end, p[2].start, "no stop: until the next");
        assert!(!g.programmes.contains_key("other"));
        assert_eq!(g.find("NEWS.UK", &[]), Some("news.uk"));
        assert_eq!(g.find("", &["film four"]), Some("film.uk"));
        assert_eq!(g.find("nope", &["Nope"]), None);
    }
}
