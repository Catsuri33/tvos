//! URIs, and the patterns apps declare to open them (docs/apps/uri.md).
//!
//! A pattern is `scheme`, `scheme://host` or `scheme://host/path`. It
//! matches a URI with that scheme (any case), that host (any case) and a
//! path starting at that path's segments: `tmdb://movie` matches
//! `tmdb://movie/1003596`, not `tmdb://show/1396`; `https://youtube.com/watch`
//! matches `https://youtube.com/watch?v=x`, not `https://youtube.com/watchlist`.

/// A URI split into what patterns look at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Uri<'a> {
    pub scheme: String,
    /// Lowercased. Empty for `file:///x` and for URIs without `//`.
    pub host: String,
    /// The path, without query or fragment.
    pub path: &'a str,
}

impl<'a> Uri<'a> {
    /// `None` if it has no scheme.
    pub fn parse(uri: &'a str) -> Option<Self> {
        let (scheme, rest) = uri.split_once(':')?;
        if scheme.is_empty()
            || !scheme.starts_with(|c: char| c.is_ascii_alphabetic())
            || !scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
        {
            return None;
        }
        let rest = rest.split(['?', '#']).next().unwrap_or_default();
        let (host, path) = match rest.strip_prefix("//") {
            Some(r) => match r.find('/') {
                Some(i) => (&r[..i], &r[i..]),
                None => (r, ""),
            },
            None => ("", rest),
        };
        // user@host:port: only the host counts.
        let host = host.rsplit('@').next().unwrap_or_default();
        let host = match host.rsplit_once(':') {
            Some((h, port)) if port.chars().all(|c| c.is_ascii_digit()) => h,
            _ => host,
        };
        Some(Self {
            scheme: scheme.to_ascii_lowercase(),
            host: host.to_ascii_lowercase(),
            path,
        })
    }
}

/// What an app says it opens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pattern {
    pub scheme: String,
    pub host: Option<String>,
    /// Path segments, without empty ones.
    pub path: Vec<String>,
}

impl Pattern {
    pub fn parse(text: &str) -> Result<Self, String> {
        let bad = || {
            format!("`{text}` isn't a URI pattern (scheme, scheme://host or scheme://host/path)")
        };
        let (scheme, rest) = match text.split_once("://") {
            Some((s, r)) => (s, Some(r)),
            None => (text, None),
        };
        if scheme.is_empty()
            || !scheme.starts_with(|c: char| c.is_ascii_alphabetic())
            || !scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
        {
            return Err(bad());
        }
        let (host, path) = match rest {
            None => (None, Vec::new()),
            Some(r) => {
                let (host, path) = r.split_once('/').unwrap_or((r, ""));
                if host.is_empty()
                    || host.contains(['?', '#', ' '])
                    || path.contains(['?', '#', ' ', '*'])
                {
                    return Err(bad());
                }
                (
                    Some(host.to_ascii_lowercase()),
                    path.split('/')
                        .filter(|s| !s.is_empty())
                        .map(String::from)
                        .collect(),
                )
            }
        };
        Ok(Self {
            scheme: scheme.to_ascii_lowercase(),
            host,
            path,
        })
    }

    /// How specific it is: a longer pattern wins over a shorter one.
    pub fn specificity(&self) -> usize {
        1 + self.host.is_some() as usize + self.path.len()
    }

    pub fn matches(&self, uri: &Uri) -> bool {
        if self.scheme != uri.scheme {
            return false;
        }
        if let Some(h) = &self.host {
            if *h != uri.host {
                return false;
            }
        }
        let mut segments = uri.path.split('/').filter(|s| !s.is_empty());
        self.path
            .iter()
            .all(|p| segments.next() == Some(p.as_str()))
    }
}

impl std::fmt::Display for Pattern {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.scheme)?;
        if let Some(h) = &self.host {
            write!(f, "://{h}")?;
            for p in &self.path {
                write!(f, "/{p}")?;
            }
        }
        Ok(())
    }
}

/// `file:///run/media/A/x y.mkv` from a path, with what a URI can't hold
/// escaped.
pub fn file_uri(path: &std::path::Path) -> String {
    let mut s = String::from("file://");
    for b in path.as_os_str().as_encoded_bytes() {
        match *b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' => {
                s.push(*b as char)
            }
            b => s.push_str(&format!("%{b:02X}")),
        }
    }
    s
}

/// The path in a `file://` URI, unescaped. `None` for other URIs and for
/// `file://` URIs naming another host.
pub fn file_path(uri: &str) -> Option<std::path::PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let path = rest.strip_prefix("localhost").unwrap_or(rest);
    if !path.starts_with('/') {
        return None;
    }
    let mut bytes = Vec::with_capacity(path.len());
    let raw = path.as_bytes();
    let mut i = 0;
    while i < raw.len() {
        if raw[i] == b'%' && i + 2 < raw.len() {
            if let Some(b) = std::str::from_utf8(&raw[i + 1..i + 3])
                .ok()
                .and_then(|h| u8::from_str_radix(h, 16).ok())
            {
                bytes.push(b);
                i += 3;
                continue;
            }
        }
        bytes.push(raw[i]);
        i += 1;
    }
    use std::os::unix::ffi::OsStringExt;
    Some(std::ffi::OsString::from_vec(bytes).into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(p: &str, u: &str) -> bool {
        Pattern::parse(p).unwrap().matches(&Uri::parse(u).unwrap())
    }

    #[test]
    fn patterns_match_by_scheme_host_and_path_segments() {
        assert!(m("tmdb", "tmdb://movie/1003596"));
        assert!(m("tmdb://movie", "tmdb://movie/1003596"));
        assert!(!m("tmdb://movie", "tmdb://show/1396/1/1"));
        assert!(m("tmdb://show", "tmdb://show/1396/1/1"));
        assert!(
            m("TMDB://Show", "tmdb://show/1396"),
            "scheme and host ignore case"
        );
        assert!(m(
            "https://youtube.com/watch",
            "https://youtube.com/watch?v=x"
        ));
        assert!(!m(
            "https://youtube.com/watch",
            "https://youtube.com/watchlist"
        ));
        assert!(m("https://youtube.com", "https://user@YouTube.com:443/x"));
        assert!(!m("https", "http://example.com"));
        assert!(m("file", "file:///run/media/A/film.mkv"));
        assert!(m("settings", "settings:display"), "no // at all");
    }

    #[test]
    fn specificity_orders_patterns() {
        let s = |p: &str| Pattern::parse(p).unwrap().specificity();
        assert!(s("tmdb://movie/x") > s("tmdb://movie") && s("tmdb://movie") > s("tmdb"));
        assert_eq!(
            Pattern::parse("tmdb://Movie/a/").unwrap().to_string(),
            "tmdb://movie/a"
        );
    }

    #[test]
    fn bad_patterns_and_uris() {
        for p in ["", "://x", "1abc", "tmdb://", "tmdb://movie/*", "a b"] {
            assert!(Pattern::parse(p).is_err(), "{p}");
        }
        assert!(Uri::parse("no scheme").is_none());
        assert!(Uri::parse("/run/media").is_none());
    }

    #[test]
    fn file_uris_round_trip() {
        let p = std::path::Path::new("/run/media/MOVIES/Été 2024/a b#1.mkv");
        let u = file_uri(p);
        assert_eq!(
            u,
            "file:///run/media/MOVIES/%C3%89t%C3%A9%202024/a%20b%231.mkv"
        );
        assert_eq!(file_path(&u).unwrap(), p);
        assert_eq!(
            file_path("file://localhost/x").unwrap(),
            std::path::Path::new("/x")
        );
        assert!(file_path("file://nas/x").is_none());
        assert!(file_path("https://x/y").is_none());
        assert_eq!(
            file_path("file:///a%2").unwrap(),
            std::path::Path::new("/a%2"),
            "a bad escape stays"
        );
    }
}
