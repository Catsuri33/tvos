//! What music is, looked up on the internet (decision 0061): an audio CD
//! ([`disc`]) or a piece ([`piece`]) whose file doesn't say, on MusicBrainz
//! and the Cover Art Archive; a piece's lyrics on LRCLIB.
//!
//! Each only while the viewer's setting for it (Settings > Sound > Music,
//! both off by default) is on, read again just before every request. What
//! is sent says which music it is, never where it was or who listens. An
//! answer is kept, and used without asking again.

pub mod disc;
pub mod piece;

use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const MUSICBRAINZ: &str = "https://musicbrainz.org";
const COVERS: &str = "https://coverartarchive.org";
const LYRICS: &str = "https://lrclib.net";
/// These services ask every program to say what it is and where it comes
/// from; MusicBrainz, to ask at most once a second.
const USER_AGENT: &str = concat!(
    "matte/",
    env!("CARGO_PKG_VERSION"),
    " ( https://github.com/RichardDorian/tvos )"
);
const BETWEEN: Duration = Duration::from_millis(1100);
/// Seconds before each new try of a busy server: soon at first (it refuses
/// requests at random then), longer and longer.
const AGAIN: [u64; 9] = [0, 1, 1, 2, 3, 5, 8, 10, 15];
const MAX_ANSWER: u64 = 4 << 20;
const MAX_COVER: u64 = 4 << 20;

/// Names and covers may be looked up, as set now.
pub fn info_allowed() -> bool {
    matte_settings::Reader::new().get().music_lookup_online
}

/// Lyrics may be looked up, as set now.
pub fn lyrics_allowed() -> bool {
    matte_settings::Reader::new().get().lyrics_lookup_online
}

/// The only way out: nothing is asked unless `allowed` says so just before.
/// A server that is busy, or a connection that fails, is tried again for
/// about a minute (MusicBrainz refuses most requests at busy times), as
/// long as `allowed` says so.
/// `None`: the server has no such thing (404).
fn get(url: &str, limit: u64, allowed: &dyn Fn() -> bool) -> Result<Option<Vec<u8>>, String> {
    let mut tries = 0;
    loop {
        // MusicBrainz alone asks for room between requests; the others
        // don't wait for it.
        if url.contains("/ws/2/") {
            musicbrainz_turn();
        }
        if !allowed() {
            return Err("looking this up online is off, or no longer wanted".into());
        }
        let r = matte_http::Client::default().get(
            url,
            &vec![("User-Agent".into(), USER_AGENT.into())],
            limit,
        );
        match r {
            Ok(b) => return Ok(Some(b)),
            Err(matte_http::Error::Status(404)) => return Ok(None),
            Err(matte_http::Error::Status(503) | matte_http::Error::Network(_))
                if tries < AGAIN.len() =>
            {
                std::thread::sleep(Duration::from_secs(AGAIN[tries]));
                tries += 1;
            }
            Err(e) => return Err(e.to_string()),
        }
    }
}

/// Wait until MusicBrainz may be asked again.
fn musicbrainz_turn() {
    static NEXT: Mutex<Option<Instant>> = Mutex::new(None);
    let wait = {
        let mut next = NEXT.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        let at = next.map_or(now, |n| n.max(now));
        *next = Some(at + BETWEEN);
        at - now
    };
    std::thread::sleep(wait);
}

/// `id` is a MusicBrainz id: it goes into a URL and comes from outside.
fn plain_id(id: &str) -> bool {
    !id.is_empty() && id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
}

/// Write `path` whole or not at all.
fn write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("new");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)
}

/// Keep the `kept` newest answers (`.json`, with their `.img`) in `dir`.
fn prune(dir: &Path, kept: usize) {
    let mut all: Vec<_> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    all.sort();
    for (_, p) in all.iter().rev().skip(kept) {
        let _ = std::fs::remove_file(p);
        let _ = std::fs::remove_file(p.with_extension("img"));
    }
}

#[cfg(test)]
pub(crate) mod testing {
    use std::io::{Read, Write};
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};

    /// A server answering each request (its head) with `answer`'s bytes, or
    /// 404, and the requests it got.
    pub fn serve(
        answer: impl Fn(&str) -> Option<Vec<u8>> + Send + 'static,
    ) -> (String, Arc<Mutex<Vec<String>>>) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        std::thread::spawn(move || {
            for mut s in l.incoming().flatten() {
                let mut head = Vec::new();
                let mut b = [0; 1];
                while !head.ends_with(b"\r\n\r\n") && s.read(&mut b).is_ok_and(|n| n > 0) {
                    head.push(b[0]);
                }
                let head = String::from_utf8_lossy(&head).into_owned();
                let body = answer(&head);
                log.lock().unwrap().push(head);
                let status = if body.is_some() {
                    "200 OK"
                } else {
                    "404 Not Found"
                };
                let body = body.unwrap_or_default();
                let _ = write!(
                    s,
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = s.write_all(&body);
            }
        });
        (url, seen)
    }

    pub fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("matte-lookup-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }
}
