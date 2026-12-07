//! M3U playlists of channels, as IPTV services and tuners (HDHomeRun,
//! tvheadend, Jellyfin's Live TV) serve them:
//!
//! ```text
//! #EXTM3U url-tvg="http://example.com/guide.xml.gz"
//! #EXTINF:-1 tvg-id="news.uk" tvg-chno="2" tvg-logo="http://…/news.png" group-title="News",News 24
//! #EXTVLCOPT:http-user-agent=Mozilla/5.0
//! http://example.com/live/news.ts
//! ```

/// One channel of a playlist.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Entry {
    pub name: String,
    /// Its id in the guide (XMLTV's channel id).
    pub tvg_id: String,
    /// Its name in the guide, when the playlist's isn't.
    pub tvg_name: String,
    pub logo: String,
    /// Its number ("2", "5.1").
    pub number: String,
    pub groups: Vec<String>,
    pub url: String,
    /// Sent with every request for it (`#EXTVLCOPT:http-…`).
    pub headers: Vec<(String, String)>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Playlist {
    /// Where its guide is (the header's `url-tvg`, `x-tvg-url`): one or
    /// more, comma-separated there.
    pub guides: Vec<String>,
    pub entries: Vec<Entry>,
}

/// The value of `key="…"` in an `#EXTM3U` or `#EXTINF` line.
fn attr(line: &str, key: &str) -> Option<String> {
    let mut rest = line;
    while let Some(i) = rest.find(key) {
        let before = rest[..i].chars().last();
        let after = &rest[i + key.len()..];
        if before.is_none_or(|c| c.is_whitespace() || c == ',') {
            if let Some(v) = after.strip_prefix("=\"") {
                return v.find('"').map(|e| v[..e].trim().to_string());
            }
        }
        rest = after;
    }
    None
}

/// The text after the attributes of an `#EXTINF` line: its name. Commas
/// inside quoted values don't count.
fn title(line: &str) -> &str {
    let mut quoted = false;
    for (i, c) in line.char_indices() {
        match c {
            '"' => quoted = !quoted,
            ',' if !quoted => return line[i + 1..].trim(),
            _ => {}
        }
    }
    ""
}

pub fn parse(text: &str) -> Playlist {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut list = Playlist::default();
    let mut pending: Option<Entry> = None;
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if line.starts_with("#EXTM3U") {
            for key in ["url-tvg", "x-tvg-url", "tvg-url"] {
                if let Some(v) = attr(line, key) {
                    list.guides.extend(
                        v.split(',')
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(String::from),
                    );
                }
            }
        } else if let Some(info) = line.strip_prefix("#EXTINF:") {
            let get = |k| attr(info, k).unwrap_or_default();
            let groups = get("group-title")
                .split(';')
                .map(str::trim)
                .filter(|g| !g.is_empty())
                .map(String::from)
                .collect();
            let mut name = title(info).to_string();
            if name.is_empty() {
                name = get("tvg-name");
            }
            pending = Some(Entry {
                name,
                tvg_id: get("tvg-id"),
                tvg_name: get("tvg-name"),
                logo: get("tvg-logo"),
                number: {
                    let n = get("tvg-chno");
                    if n.is_empty() {
                        get("channel-number")
                    } else {
                        n
                    }
                },
                groups,
                ..Default::default()
            });
        } else if let Some(g) = line.strip_prefix("#EXTGRP:") {
            if let Some(e) = pending.as_mut() {
                if e.groups.is_empty() {
                    e.groups.push(g.trim().to_string());
                }
            }
        } else if let Some(opt) = line.strip_prefix("#EXTVLCOPT:") {
            if let Some(e) = pending.as_mut() {
                let (k, v) = opt.split_once('=').unwrap_or((opt, ""));
                let header = match k.trim() {
                    "http-user-agent" => Some("User-Agent"),
                    "http-referrer" | "http-referer" => Some("Referer"),
                    "http-origin" => Some("Origin"),
                    _ => None,
                };
                if let Some(h) = header {
                    e.headers.push((h.into(), v.trim().into()));
                }
            }
        } else if !line.starts_with('#') {
            // The stream; a bare URL without #EXTINF is a channel too.
            let mut e = pending.take().unwrap_or_default();
            e.url = line.to_string();
            if e.name.is_empty() {
                e.name = line
                    .rsplit('/')
                    .find(|s| !s.is_empty())
                    .unwrap_or(line)
                    .to_string();
            }
            list.entries.push(e);
        }
    }
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_channels_with_their_attributes() {
        let p = parse(
            "\u{feff}#EXTM3U url-tvg=\"http://g/a.xml.gz, http://g/b.xml\"\n\
             #EXTINF:-1 tvg-id=\"news.uk\" tvg-chno=\"2\" tvg-logo=\"http://l/n.png\" group-title=\"News;UK\",News 24, Live\n\
             #EXTVLCOPT:http-user-agent=Box/1.0\n\
             http://s/news.ts\n\
             \n\
             #EXTINF:0,Film \"Four\"\n\
             #EXTGRP:Films\n\
             https://s/four.ts\n\
             http://s/bare/\n",
        );
        assert_eq!(p.guides, ["http://g/a.xml.gz", "http://g/b.xml"]);
        assert_eq!(p.entries.len(), 3);
        let n = &p.entries[0];
        assert_eq!(n.name, "News 24, Live");
        assert_eq!((n.tvg_id.as_str(), n.number.as_str()), ("news.uk", "2"));
        assert_eq!(n.logo, "http://l/n.png");
        assert_eq!(n.groups, ["News", "UK"]);
        assert_eq!(
            n.headers,
            [("User-Agent".to_string(), "Box/1.0".to_string())]
        );
        assert_eq!(n.url, "http://s/news.ts");
        assert_eq!(p.entries[1].name, "Film \"Four\"");
        assert_eq!(p.entries[1].groups, ["Films"]);
        assert_eq!(p.entries[2].name, "bare");
    }

    #[test]
    fn attributes_are_found_whole() {
        // `tvg-id` mustn't be read from `xtvg-id`, nor a comma in a value
        // end the attributes.
        let line = "-1 xtvg-id=\"no\" tvg-id=\"yes\" group-title=\"A, B\",Name";
        assert_eq!(attr(line, "tvg-id").as_deref(), Some("yes"));
        assert_eq!(title(line), "Name");
    }
}
