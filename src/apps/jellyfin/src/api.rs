//! The part of Jellyfin's HTTP API the app uses (server 10.9 and later).
//!
//! Everything the server sends is checked or limited here: sizes, ids (they
//! go into URLs), missing fields. Calls block: the app makes them on
//! worker threads.

use serde::{Deserialize, Serialize};
use tvos_http::{Client, Error, Headers};

/// Jellyfin counts time in 100 ns ticks.
const TICKS_PER_MS: u64 = 10_000;
/// The largest answer taken: a page of items is far below it.
const MAX_JSON: u64 = 8 << 20;
const MAX_IMAGE: u64 = 8 << 20;
/// Items asked for at a time.
pub const PAGE: usize = 100;
/// Seasons of a show, episodes of a season: one request, at most this many.
const MAX_CHILDREN: usize = 1000;

/// What is kept between boots: where the server is and the access token
/// it gave. Never the password.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Session {
    /// This box, for the server's list of devices: random, made once.
    pub device_id: String,
    /// "http://nas:8096", without a final slash.
    pub server: Option<Server>,
    pub user: Option<User>,
    /// The other servers set up, each with who is signed in there.
    #[serde(default)]
    pub others: Vec<Account>,
}

/// A server set up, not the one in use.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Account {
    pub server: Server,
    pub user: Option<User>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Server {
    pub url: String,
    pub name: String,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct User {
    pub id: String,
    pub name: String,
    pub token: String,
}

/// The token is never printed.
impl std::fmt::Debug for User {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "User({})", self.name)
    }
}

impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "Session({:?}, {:?})", self.server, self.user)
    }
}

/// A user the server offers on its sign-in screen.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct PublicUser {
    pub name: String,
    #[serde(default)]
    pub has_password: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
pub enum Kind {
    Movie,
    Series,
    Season,
    Episode,
    #[default]
    #[serde(other)]
    Other,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Item {
    pub id: String,
    #[serde(deserialize_with = "or_default")]
    pub name: String,
    #[serde(rename = "Type")]
    pub kind: Kind,
    #[serde(deserialize_with = "or_default")]
    pub overview: String,
    pub production_year: Option<u32>,
    pub official_rating: Option<String>,
    pub run_time_ticks: Option<u64>,
    /// Season or episode number.
    pub index_number: Option<u32>,
    pub parent_index_number: Option<u32>,
    #[serde(deserialize_with = "or_default")]
    pub series_name: String,
    #[serde(deserialize_with = "or_default")]
    image_tags: ImageTags,
    #[serde(deserialize_with = "or_default")]
    user_data: UserData,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
struct ImageTags {
    primary: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
struct UserData {
    playback_position_ticks: u64,
    played: bool,
    unplayed_item_count: Option<u32>,
}

/// What the player's About and Chapters show of an item, beyond what
/// lists carry.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Details {
    #[serde(deserialize_with = "or_default")]
    pub genres: Vec<String>,
    /// Out of 10.
    pub community_rating: Option<f32>,
    #[serde(deserialize_with = "or_default")]
    pub people: Vec<Person>,
    #[serde(deserialize_with = "or_default")]
    pub chapters: Vec<ChapterInfo>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Person {
    #[serde(deserialize_with = "or_default")]
    pub name: String,
    /// "Director", "Actor", "Writer"...
    #[serde(rename = "Type", deserialize_with = "or_default")]
    pub kind: String,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct ChapterInfo {
    #[serde(deserialize_with = "or_default")]
    pub name: String,
    pub start_position_ticks: u64,
}

impl ChapterInfo {
    pub fn start_ms(&self) -> u64 {
        self.start_position_ticks / TICKS_PER_MS
    }
}

/// `null` reads as the default: Jellyfin sends both null and nothing.
fn or_default<'de, D: serde::Deserializer<'de>, T: Default + Deserialize<'de>>(
    d: D,
) -> Result<T, D::Error> {
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

impl Item {
    pub fn has_poster(&self) -> bool {
        self.image_tags.primary.is_some()
    }

    pub fn played(&self) -> bool {
        self.user_data.played
    }

    /// Episodes not seen yet (series and seasons).
    pub fn unplayed(&self) -> Option<u32> {
        self.user_data.unplayed_item_count
    }

    pub fn runtime_ms(&self) -> Option<u64> {
        self.run_time_ticks
            .map(|t| t / TICKS_PER_MS)
            .filter(|t| *t > 0)
    }

    /// Where it was left, 0 from the start.
    pub fn resume_ms(&self) -> u64 {
        self.user_data.playback_position_ticks / TICKS_PER_MS
    }

    /// How much of it was seen, if it was left in the middle.
    pub fn progress(&self) -> f32 {
        match self.runtime_ms() {
            Some(t) => (self.resume_ms() as f32 / t as f32).clamp(0.0, 1.0),
            None => 0.0,
        }
    }
}

/// One page of a list.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Items {
    pub items: Vec<Item>,
    /// Items the server sent, before any was left out: where the next page
    /// starts.
    pub received: usize,
    pub total: usize,
}

/// What is being watched, for the server to remember.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Report {
    Started,
    Progress,
    Stopped,
}

/// A host of the home network, by its address or the kind of its name:
/// the only ones tried over plain HTTP without the user asking for it.
fn is_local(host: &str) -> bool {
    use std::net::{Ipv4Addr, Ipv6Addr};
    let name = match host.rsplit_once(':') {
        Some((h, p)) if !host.ends_with(']') && p.parse::<u16>().is_ok() => h,
        _ => host,
    };
    let name = name
        .trim_matches(|c| c == '[' || c == ']')
        .to_ascii_lowercase();
    if let Ok(a) = name.parse::<Ipv4Addr>() {
        return a.is_private() || a.is_loopback() || a.is_link_local();
    }
    if let Ok(a) = name.parse::<Ipv6Addr>() {
        let s = a.segments()[0];
        return a.is_loopback() || s & 0xfe00 == 0xfc00 || s & 0xffc0 == 0xfe80;
    }
    let last = name.rsplit('.').next().unwrap_or_default();
    // A number in the last place is an address in an odd notation.
    let number =
        last.is_empty() || last.starts_with("0x") || last.bytes().all(|b| b.is_ascii_digit());
    !number
        && (!name.contains('.')
            || name.ends_with(".home.arpa")
            || matches!(last, "local" | "lan" | "home" | "internal"))
}

/// The addresses to try for what the user typed. Encrypted first; plain
/// HTTP, how Jellyfin runs on most home networks, only for a host of the
/// home network: anywhere else someone on the way could block HTTPS to be
/// sent the password in the clear. There it takes a typed "http://".
pub fn candidates(typed: &str) -> Vec<String> {
    // As copied from a browser: "http://nas:8096/web/#/home".
    let t = typed.trim().split(['#', '?']).next().unwrap_or_default();
    let lower = t.to_ascii_lowercase();
    let scheme = ["http://", "https://"]
        .into_iter()
        .find(|s| lower.starts_with(s));
    let t = &t[scheme.map_or(0, str::len)..];
    if t.contains("://") || t.contains(|c: char| c.is_whitespace() || c.is_control() || c == '@') {
        return vec![];
    }
    let (host, path) = t.split_once('/').unwrap_or((t, ""));
    // Letter case says nothing in a host: one server is listed once.
    let host = host.to_ascii_lowercase();
    if host.is_empty() || (scheme.is_none() && path.is_empty() && host.ends_with(':')) {
        return vec![];
    }
    // "/web" is only dropped from the path: a host may have that name.
    let path = format!("/{path}");
    let path = path.trim_end_matches("index.html").trim_end_matches('/');
    let path = path
        .strip_suffix("/web")
        .unwrap_or(path)
        .trim_end_matches('/');
    if let Some(scheme) = scheme {
        return vec![format!("{scheme}{host}{path}")];
    }
    let host = host.as_str();
    let has_port = match host.rsplit_once(':') {
        Some((before, port)) => !before.ends_with(':') && port.parse::<u16>().is_ok(),
        None => false,
    };
    if !is_local(host) {
        vec![format!("https://{host}{path}")]
    } else if has_port {
        vec![
            format!("https://{host}{path}"),
            format!("http://{host}{path}"),
        ]
    } else {
        vec![
            format!("https://{host}{path}"),
            format!("http://{host}:8096{path}"),
            format!("http://{host}{path}"),
        ]
    }
}

/// The same local address with Jellyfin's usual port, if another was typed.
pub fn usual_port(typed: &str) -> Option<String> {
    let first = candidates(typed).into_iter().last()?;
    let (scheme, rest) = first.split_once("://")?;
    let host = rest.split('/').next()?;
    let typed_scheme = ["http://", "https://"]
        .iter()
        .any(|s| typed.trim().to_ascii_lowercase().starts_with(s));
    let (host, port) = match host.rsplit_once(':').filter(|_| !host.ends_with(']')) {
        Some(x) => x,
        // Without a scheme, the usual port was tried already.
        None if typed_scheme => (host, "0"),
        None => return None,
    };
    (port.parse::<u16>().is_ok_and(|p| p != 8096) && is_local(host)).then(|| {
        if typed_scheme {
            format!("{scheme}://{host}:8096")
        } else {
            format!("{host}:8096")
        }
    })
}

fn is_id(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && s.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
}

/// A value in a URL's query, whatever the user typed.
fn encoded(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// A value inside the quotes of the Authorization header.
fn quoted(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_graphic() && !matches!(c, '"' | '\\' | ','))
        .collect()
}

fn parse<T: for<'de> Deserialize<'de>>(body: &[u8]) -> Result<T, Error> {
    serde_json::from_slice(body).map_err(|e| {
        log::warn!("jellyfin: can't read the answer: {e}");
        Error::Network("the server's answer makes no sense".into())
    })
}

/// A sign-in waiting for its code to be entered on another device. The
/// secret is as good as a password until then: no Debug.
#[derive(Clone, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct QuickConnect {
    pub code: String,
    secret: String,
}

/// Talks to one server, as one user once signed in.
#[derive(Clone)]
pub struct Api {
    http: Client,
    pub url: String,
    device_id: String,
    user: Option<User>,
}

impl Api {
    pub fn new(http: Client, url: &str, device_id: &str, user: Option<User>) -> Self {
        Self {
            http,
            url: url.trim_end_matches('/').into(),
            device_id: device_id.into(),
            user,
        }
    }

    pub fn headers(&self) -> Headers {
        let mut v = format!(
            "MediaBrowser Client=\"TV OS\", Device=\"TV OS\", DeviceId=\"{}\", Version=\"{}\"",
            quoted(&self.device_id),
            env!("CARGO_PKG_VERSION")
        );
        if let Some(u) = &self.user {
            v.push_str(&format!(", Token=\"{}\"", quoted(&u.token)));
        }
        vec![("Authorization".into(), v)]
    }

    fn get<T: for<'de> Deserialize<'de>>(&self, path: &str) -> Result<T, Error> {
        parse(
            &self
                .http
                .get(&format!("{}{path}", self.url), &self.headers(), MAX_JSON)?,
        )
    }

    /// Same server, same sign-in.
    pub fn same_session(&self, other: &Api) -> bool {
        self.url == other.url && self.user == other.user
    }

    fn post(&self, path: &str, body: &serde_json::Value) -> Result<Vec<u8>, Error> {
        self.http.post(
            &format!("{}{path}", self.url),
            &self.headers(),
            &body.to_string(),
            MAX_JSON,
        )
    }

    fn user_id(&self) -> &str {
        self.user
            .as_ref()
            .map(|u| u.id.as_str())
            .unwrap_or_default()
    }

    /// Whether a Jellyfin server answers there, and its name.
    pub fn server(&self) -> Result<Server, Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "PascalCase")]
        struct Info {
            id: String,
            #[serde(default, deserialize_with = "or_default")]
            server_name: String,
        }
        const PATH: &str = "/System/Info/Public";
        let (body, located) =
            self.http
                .get_located(&format!("{}{PATH}", self.url), &self.headers(), MAX_JSON)?;
        let i: Info = parse(&body)?;
        // Redirected to HTTPS: used from now on, as a sign-in can't follow a
        // redirect and would send the password in the clear first.
        let url = match located.strip_suffix(PATH) {
            Some(u) if u.starts_with("https://") => u.to_string(),
            _ => self.url.clone(),
        };
        if !is_id(&i.id) {
            return Err(Error::Network("this isn't a Jellyfin server".into()));
        }
        let name = if i.server_name.is_empty() {
            "Jellyfin".into()
        } else {
            i.server_name
        };
        Ok(Server { url, name })
    }

    pub fn public_users(&self) -> Result<Vec<PublicUser>, Error> {
        let mut u: Vec<PublicUser> = self.get("/Users/Public")?;
        u.truncate(50);
        Ok(u)
    }

    /// Whether users can sign in with a code (the server may have it off).
    pub fn quick_connect_enabled(&self) -> Result<bool, Error> {
        self.get("/QuickConnect/Enabled")
    }

    /// A new code to show.
    pub fn quick_connect(&self) -> Result<QuickConnect, Error> {
        let q: QuickConnect = parse(&self.post("/QuickConnect/Initiate", &serde_json::json!({}))?)?;
        let ok = |s: &str, max| {
            !s.is_empty() && s.len() <= max && s.bytes().all(|b| b.is_ascii_alphanumeric())
        };
        if ok(&q.code, 12) && ok(&q.secret, 256) {
            Ok(q)
        } else {
            Err(Error::Network("the server's answer makes no sense".into()))
        }
    }

    /// Whether the code was entered by a signed-in user.
    pub fn quick_connect_approved(&self, q: &QuickConnect) -> Result<bool, Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "PascalCase")]
        struct Answer {
            #[serde(default)]
            authenticated: bool,
        }
        self.get::<Answer>(&format!("/QuickConnect/Connect?secret={}", q.secret))
            .map(|a| a.authenticated)
    }

    pub fn sign_in_with_code(&self, q: &QuickConnect) -> Result<User, Error> {
        self.signed_in(
            "/Users/AuthenticateWithQuickConnect",
            &serde_json::json!({ "Secret": q.secret }),
        )
    }

    pub fn sign_in(&self, name: &str, password: &str) -> Result<User, Error> {
        self.signed_in(
            "/Users/AuthenticateByName",
            &serde_json::json!({ "Username": name, "Pw": password }),
        )
    }

    fn signed_in(&self, path: &str, body: &serde_json::Value) -> Result<User, Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "PascalCase")]
        struct Answer {
            user: AnswerUser,
            access_token: String,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "PascalCase")]
        struct AnswerUser {
            id: String,
            name: String,
        }
        let a: Answer = parse(&self.post(path, body)?)?;
        if !is_id(&a.user.id) || a.access_token.is_empty() {
            return Err(Error::Network("the server's answer makes no sense".into()));
        }
        Ok(User {
            id: a.user.id,
            name: a.user.name,
            token: a.access_token,
        })
    }

    /// The server forgets the token.
    pub fn sign_out(&self) -> Result<(), Error> {
        self.post("/Sessions/Logout", &serde_json::json!({}))
            .map(|_| ())
    }

    fn items(&self, path: &str) -> Result<Items, Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "PascalCase")]
        struct Answer {
            #[serde(default)]
            items: Vec<serde_json::Value>,
            #[serde(default)]
            total_record_count: usize,
        }
        let a: Answer = self.get(path)?;
        let received = a.items.len();
        // One that can't be read is left out, not the whole page.
        let read = |v| {
            serde_json::from_value::<Item>(v)
                .map_err(|e| log::warn!("jellyfin: item left out: {e}"))
                .ok()
        };
        let items: Vec<Item> = a
            .items
            .into_iter()
            .filter_map(read)
            .filter(|i| is_id(&i.id))
            .collect();
        Ok(Items {
            items,
            received,
            total: a.total_record_count,
        })
    }

    /// Every film, or every show, by name, from the `start`th.
    // Uncollapsed: a film in a collection is listed itself, where the server
    // would put the collection, which can't be opened here.
    pub fn library(&self, kind: Kind, start: usize) -> Result<Items, Error> {
        let kind = if kind == Kind::Series {
            "Series"
        } else {
            "Movie"
        };
        self.items(&format!(
            "/Items?userId={}&includeItemTypes={kind}&recursive=true&sortBy=SortName&sortOrder=Ascending\
             &startIndex={start}&limit={PAGE}&enableImageTypes=Primary&imageTypeLimit=1&collapseBoxSetItems=false&fields=Overview",
            self.user_id()
        ))
    }

    /// Films and shows whose name has `term` in it, best match first.
    pub fn search(&self, term: &str, start: usize) -> Result<Items, Error> {
        self.items(&format!(
            "/Items?userId={}&searchTerm={}&includeItemTypes=Movie,Series&recursive=true\
             &startIndex={start}&limit={PAGE}&enableImageTypes=Primary&imageTypeLimit=1&collapseBoxSetItems=false&fields=Overview",
            self.user_id(),
            encoded(term)
        ))
    }

    /// The next episode of each show being watched (Jellyfin's Next up):
    /// the one left in the middle, else the one after the last watched.
    pub fn next_up(&self, limit: usize) -> Result<Items, Error> {
        self.items(&format!(
            "/Shows/NextUp?userId={}&limit={limit}&fields=Overview&enableImageTypes=Primary&imageTypeLimit=1",
            self.user_id()
        ))
    }

    pub fn seasons(&self, series: &str) -> Result<Items, Error> {
        self.items(&format!(
            "/Shows/{series}/Seasons?userId={}&fields=Overview&limit={MAX_CHILDREN}",
            self.user_id()
        ))
    }

    pub fn episodes(&self, series: &str, season: &str) -> Result<Items, Error> {
        self.items(&format!(
            "/Shows/{series}/Episodes?userId={}&seasonId={season}&fields=Overview&limit={MAX_CHILDREN}",
            self.user_id()
        ))
    }

    /// One item as it is now (its position changes as it is watched).
    pub fn item(&self, id: &str) -> Result<Item, Error> {
        let i: Item = self.get(&format!("/Items/{id}?userId={}", self.user_id()))?;
        if is_id(&i.id) {
            Ok(i)
        } else {
            Err(Error::Network("the server's answer makes no sense".into()))
        }
    }

    /// Genres, people and chapters of one item, for the player.
    pub fn details(&self, id: &str) -> Result<Details, Error> {
        self.get(&format!(
            "/Items/{id}?userId={}&fields=Genres,People,Chapters",
            self.user_id()
        ))
    }

    /// The poster, about `width` pixels wide.
    pub fn poster(&self, id: &str, width: u32, height: u32) -> Result<Vec<u8>, Error> {
        let url = format!(
            "{}/Items/{id}/Images/Primary?fillWidth={width}&fillHeight={height}&quality=90",
            self.url
        );
        self.http.get(&url, &self.headers(), MAX_IMAGE)
    }

    /// The file itself, as it is: `static` means never transcoded. The
    /// token goes in the headers.
    pub fn stream_url(&self, id: &str) -> String {
        format!(
            "{}/Videos/{id}/stream?static=true&mediaSourceId={id}",
            self.url
        )
    }

    pub fn report(
        &self,
        what: Report,
        id: &str,
        play_session: &str,
        position_ms: u64,
        paused: bool,
    ) -> Result<(), Error> {
        let path = match what {
            Report::Started => "/Sessions/Playing",
            Report::Progress => "/Sessions/Playing/Progress",
            Report::Stopped => "/Sessions/Playing/Stopped",
        };
        let body = serde_json::json!({
            "ItemId": id,
            "MediaSourceId": id,
            "PlaySessionId": play_session,
            "PositionTicks": position_ms.saturating_mul(TICKS_PER_MS),
            "IsPaused": paused,
            "CanSeek": true,
            "PlayMethod": "DirectPlay",
        });
        self.post(path, &body).map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::sync::mpsc::{channel, Receiver};

    /// A server that answers every request with `body`, and sends what it
    /// got: (request line, Authorization, body).
    fn server(status: u16, body: &'static str) -> (Api, Receiver<(String, String, String)>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            for s in l.incoming() {
                let mut s = s.unwrap();
                let mut r = BufReader::new(s.try_clone().unwrap());
                let (mut first, mut auth, mut len) = (String::new(), String::new(), 0usize);
                loop {
                    let mut line = String::new();
                    if r.read_line(&mut line).unwrap_or(0) == 0 || line.trim().is_empty() {
                        break;
                    }
                    let line = line.trim().to_string();
                    let low = line.to_ascii_lowercase();
                    if first.is_empty() {
                        first = line;
                    } else if low.starts_with("authorization:") {
                        auth = line;
                    } else if let Some(n) = low.strip_prefix("content-length:") {
                        len = n.trim().parse().unwrap();
                    }
                }
                let mut b = vec![0; len];
                r.read_exact(&mut b).unwrap();
                let _ = write!(
                    s,
                    "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = tx.send((first, auth, String::from_utf8(b).unwrap()));
            }
        });
        let user = User {
            id: "ab12".into(),
            name: "Ana".into(),
            token: "t0k\"en".into(),
        };
        (Api::new(Client::default(), &url, "dev-1", Some(user)), rx)
    }

    #[test]
    fn addresses_to_try() {
        assert_eq!(
            candidates("nas"),
            ["https://nas", "http://nas:8096", "http://nas"]
        );
        assert_eq!(
            candidates(" 192.168.1.5:8096/ "),
            ["https://192.168.1.5:8096", "http://192.168.1.5:8096"]
        );
        assert_eq!(candidates("HTTP://NAS/Jelly/"), ["http://nas/Jelly"]);
        assert_eq!(
            candidates("http://web"),
            ["http://web"],
            "a host of that name"
        );
        assert_eq!(candidates("https://web/web/#/home"), ["https://web"]);
        assert_eq!(
            candidates("a.example/jf"),
            ["https://a.example/jf"],
            "no plain HTTP outside the home network"
        );
        for copied in [
            "/web/#/home",
            "/web/index.html#!/login.html?x=y",
            "/web",
            "/web/",
            "/#/home",
        ] {
            assert_eq!(
                candidates(&format!("http://10.0.0.9:8096{copied}")),
                ["http://10.0.0.9:8096"],
                "{copied}"
            );
        }
        assert_eq!(
            candidates("http://nas/jelly/web/#/home"),
            ["http://nas/jelly"]
        );
        assert_eq!(candidates("8.8.8.8:8096"), ["https://8.8.8.8:8096"]);
        assert_eq!(
            candidates("http://a.example"),
            ["http://a.example"],
            "unless asked for"
        );
        for local in [
            "jelly.local",
            "jellyfin.home:8096",
            "10.0.2.2:8096",
            "[fe80::1]:8096",
            "127.0.0.1",
        ] {
            assert!(candidates(local).len() > 1, "{local}");
        }
        for far in [
            "134744072",
            "172.32.0.1",
            "[2001:db8::1]:8096",
            "local.example.com",
        ] {
            assert_eq!(candidates(far).len(), 1, "{far}");
        }
        for bad in [
            "",
            "  ",
            "a b",
            "ftp://x",
            "http://",
            "user@host",
            "#/home",
            "user@host/web/#x",
        ] {
            assert!(candidates(bad).is_empty(), "{bad}");
        }
    }

    #[test]
    fn the_usual_port_is_offered_for_another_one() {
        assert_eq!(
            usual_port("192.168.1.190:8086").as_deref(),
            Some("192.168.1.190:8096")
        );
        assert_eq!(
            usual_port("http://nas:80/web/#/home").as_deref(),
            Some("http://nas:8096")
        );
        assert_eq!(
            usual_port("http://192.168.1.20").as_deref(),
            Some("http://192.168.1.20:8096")
        );
        for none in [
            "192.168.1.190:8096",
            "nas",
            "httpbox",
            "a.example:8086",
            "",
            "8.8.8.8:1",
        ] {
            assert_eq!(usual_port(none), None, "{none}");
        }
    }

    #[test]
    fn sign_in_with_a_code() {
        let (api, rx) = server(
            200,
            r#"{"Code":"123456","Secret":"ab12","Authenticated":true}"#,
        );
        let q = api.quick_connect().unwrap();
        assert_eq!(q.code, "123456");
        assert!(api.quick_connect_approved(&q).unwrap());
        assert!(rx
            .recv()
            .unwrap()
            .0
            .starts_with("POST /QuickConnect/Initiate"));
        assert!(rx
            .recv()
            .unwrap()
            .0
            .starts_with("GET /QuickConnect/Connect?secret=ab12"));
        let (bad, _rx) = server(200, r#"{"Code":"1","Secret":"a&b"}"#);
        assert!(
            bad.quick_connect().is_err(),
            "a secret that would change the URL"
        );
    }

    #[test]
    fn items_survive_missing_and_null_fields_and_bad_ids() {
        let (api, rx) = server(
            200,
            r#"{"Items":[
                {"Id":"00ff","Name":"A","Type":"Movie","RunTimeTicks":36000000000,"Overview":null,
                 "ImageTags":{"Primary":"x"},"UserData":{"PlaybackPositionTicks":18000000000,"Played":false}},
                {"Id":"../../evil","Name":"B","Type":"Movie"},
                {"Id":"02","Name":"C","Type":"Episode","IndexNumber":-1},
                {"Id":"01","Name":null,"Type":"Hologram","UserData":null,"ImageTags":null}],
               "TotalRecordCount":7}"#,
        );
        let got = api.library(Kind::Movie, 100).unwrap();
        assert_eq!((got.items.len(), got.received, got.total), (2, 4, 7));
        let a = &got.items[0];
        assert_eq!(
            (a.runtime_ms(), a.resume_ms(), a.progress()),
            (Some(3_600_000), 1_800_000, 0.5)
        );
        assert!(a.has_poster() && a.overview.is_empty());
        assert_eq!(
            (
                got.items[1].kind,
                got.items[1].has_poster(),
                got.items[1].progress()
            ),
            (Kind::Other, false, 0.0)
        );
        let (line, auth, _) = rx.recv().unwrap();
        assert!(
            line.contains("includeItemTypes=Movie")
                && line.contains("startIndex=100")
                && line.contains("userId=ab12"),
            "{line}"
        );
        assert!(!line.contains("t0k"), "the token is never in the URL");
        assert!(
            auth.contains("Token=\"t0ken\"") && auth.contains("DeviceId=\"dev-1\""),
            "{auth}"
        );
    }

    #[test]
    fn what_is_searched_stays_in_its_parameter() {
        let (api, rx) = server(
            200,
            r#"{"Items":[{"Id":"01","Type":"Series"}],"TotalRecordCount":1}"#,
        );
        assert_eq!(api.search("é a&b=c#/ +%", 0).unwrap().items.len(), 1);
        let line = rx.recv().unwrap().0;
        assert!(
            line.contains(
                "&searchTerm=%C3%A9%20a%26b%3Dc%23%2F%20%2B%25&includeItemTypes=Movie,Series&"
            ),
            "{line}"
        );
    }

    #[test]
    fn signing_in() {
        let (api, rx) = server(
            200,
            r#"{"User":{"Id":"ab-12","Name":"Ana"},"AccessToken":"secret"}"#,
        );
        let u = api.sign_in("Ana", "p\"w").unwrap();
        assert_eq!((u.id.as_str(), u.token.as_str()), ("ab-12", "secret"));
        assert!(!format!("{u:?}").contains("secret"));
        let (line, _, body) = rx.recv().unwrap();
        assert!(line.starts_with("POST /Users/AuthenticateByName"));
        assert_eq!(body, r#"{"Pw":"p\"w","Username":"Ana"}"#);
        let (api, _rx) = server(401, "");
        assert_eq!(api.sign_in("Ana", "x").unwrap_err(), Error::Status(401));
    }

    #[test]
    fn only_a_jellyfin_server_is_one() {
        let (api, _rx) = server(200, r#"{"Id":"abcd","ServerName":"Den"}"#);
        assert_eq!(api.server().unwrap().name, "Den");
        let (api, _rx) = server(200, "<html>a router</html>");
        assert!(api.server().is_err());
    }

    #[test]
    fn progress_reports() {
        let (api, rx) = server(204, "");
        api.report(Report::Progress, "00ff", "ps", 1500, true)
            .unwrap();
        let (line, _, body) = rx.recv().unwrap();
        assert!(line.starts_with("POST /Sessions/Playing/Progress "));
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["PositionTicks"], 15_000_000u64);
        assert_eq!(
            (&v["IsPaused"], &v["ItemId"]),
            (&true.into(), &"00ff".into())
        );
    }

    #[test]
    fn the_stream_is_the_file_itself_without_the_token() {
        let (api, _rx) = server(200, "");
        let u = api.stream_url("00ff");
        assert!(u.ends_with("/Videos/00ff/stream?static=true&mediaSourceId=00ff"));
        assert!(!u.contains("t0k"));
    }
}
