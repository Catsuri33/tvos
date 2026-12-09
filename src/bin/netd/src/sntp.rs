//! The time, from the network (SNTP, RFC 4330; decision 0035).
//!
//! Policy:
//! - Asked as soon as a link has an address, then every 12 hours; after a
//!   failure, 5 s later, then twice as long each time, up to 15 minutes. A
//!   network that changes starts that over.
//! - The servers the router gives (DHCP) first, then policy/time.toml's. The
//!   one chosen in Settings (`time_server`) is asked alone: never the others.
//! - A small difference is made up for slowly; a large one at once. The
//!   hardware clock is written too.
//! - Requests take the same way as everything else: through the VPN while it
//!   works, nowhere while its kill switch blocks the internet.

use crate::{vpn, Shared};
use std::collections::HashMap;
use std::net::{SocketAddr, ToSocketAddrs, UdpSocket};
use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime};
use matte_ipc::{ClockStatus, Wake};
use matte_settings::parse_time_server;

/// 1 December 2026, in Unix time: no server can be right and say less. It
/// also tells which of NTP's 136-year eras a time is in (one ends in 2036).
const FLOOR: u64 = 1_796_083_200;
/// Nor more than this later.
const CEILING: u64 = FLOOR + 50 * 365 * 86_400;
/// From NTP's epoch (1900) to Unix's (1970), in seconds.
const NTP_TO_UNIX: u64 = 2_208_988_800;

const AGAIN: Duration = Duration::from_secs(12 * 3600);
const RETRY: Duration = Duration::from_secs(5);
const RETRY_MAX: Duration = Duration::from_secs(15 * 60);
/// A server that says not to ask it is left alone this long.
const REFUSED: Duration = Duration::from_secs(24 * 3600);
const ANSWER: Duration = Duration::from_secs(2);
const TRIES: u32 = 2;
/// An answer that took longer says too little about the time now.
const MAX_TRIP: Duration = Duration::from_secs(1);
/// Below this, the clock is slowed or hurried instead of set.
const STEP_NS: i64 = 500_000_000;

static WAKE: OnceLock<Wake> = OnceLock::new();

/// Something it depends on changed (the links, the VPN, the settings).
pub fn wake() {
    if let Some(w) = WAKE.get() {
        w.wake();
    }
}

// ------------------------------------------------------------ messages ----

/// A client's request. `nonce` goes where our time would: the server sends
/// it back, and needs nothing else from us.
fn request(nonce: [u8; 8]) -> [u8; 48] {
    let mut p = [0u8; 48];
    p[0] = 4 << 3 | 3; // version 4, client
    p[40..].copy_from_slice(&nonce);
    p
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Bad {
    /// "Kiss of death": the server doesn't want to be asked.
    Refused,
    /// Not an answer to this request, or not one to trust.
    Invalid(&'static str),
    Silent,
}

/// Unix time of an NTP timestamp, in the era that makes it plausible.
fn unix(b: &[u8]) -> Option<Duration> {
    let secs = u32::from_be_bytes(b[..4].try_into().ok()?) as u64;
    let frac = u32::from_be_bytes(b[4..8].try_into().ok()?) as u64;
    if secs == 0 && frac == 0 {
        return None; // "unknown", not the first second of 2036's era
    }
    let mut t = secs + (1 << 32) - NTP_TO_UNIX; // era 1
    if t >= 1 << 32 {
        t -= 1 << 32; // era 0, from 1970 on
    }
    if t < FLOOR {
        t += 1 << 32;
    }
    (t <= CEILING).then(|| Duration::new(t, ((frac * 1_000_000_000) >> 32) as u32))
}

/// The time when the answer `p` arrived, `trip` after the request left.
fn parse(p: &[u8], nonce: [u8; 8], trip: Duration) -> Result<Duration, Bad> {
    if p.len() < 48 || p[0] & 7 != 4 || p[24..32] != nonce {
        return Err(Bad::Invalid("not an answer to our request"));
    }
    match p[1] {
        0 => return Err(Bad::Refused),
        1..=15 => {}
        _ => return Err(Bad::Invalid("the server doesn't know the time")),
    }
    if p[0] >> 6 == 3 {
        return Err(Bad::Invalid("the server doesn't know the time"));
    }
    let (Some(got), Some(sent)) = (unix(&p[32..40]), unix(&p[40..48])) else {
        return Err(Bad::Invalid("an impossible time"));
    };
    let trip = trip.saturating_sub(sent.saturating_sub(got));
    if trip > MAX_TRIP {
        return Err(Bad::Invalid("too long on the way"));
    }
    Ok(sent + trip / 2)
}

/// The time now, and when "now" was.
#[derive(Debug, Clone, Copy)]
struct Reading {
    time: Duration,
    at: Instant,
}

fn ask(addr: SocketAddr, answer: Duration) -> Result<Reading, Bad> {
    let io = |_| Bad::Silent;
    let sock = UdpSocket::bind("0.0.0.0:0").map_err(io)?;
    // Connected: only its answers get here, and a closed port is told.
    sock.connect(addr).map_err(io)?;
    let mut bad = Bad::Silent;
    for _ in 0..TRIES {
        let mut nonce = [0u8; 8];
        unsafe { libc::getrandom(nonce.as_mut_ptr().cast(), nonce.len(), 0) };
        let left = Instant::now();
        if sock.send(&request(nonce)).is_err() {
            continue;
        }
        let mut buf = [0u8; 512];
        while let Some(wait) = answer.checked_sub(left.elapsed()).filter(|w| !w.is_zero()) {
            sock.set_read_timeout(Some(wait)).map_err(io)?;
            let Ok(n) = sock.recv(&mut buf) else { break };
            let at = Instant::now();
            match parse(&buf[..n], nonce, at - left) {
                Ok(time) => return Ok(Reading { time, at }),
                Err(Bad::Refused) => return Err(Bad::Refused),
                // A late answer to the first try, perhaps: ours may follow.
                Err(e) => bad = e,
            }
        }
    }
    Err(bad)
}

// ----------------------------------------------------------- the clock ----

/// What was done to the clock; `off`: by how much it was wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Change {
    Set { off_ns: i64 },
    Slewed { off_ns: i64 },
}

fn os_error() -> String {
    std::io::Error::last_os_error().to_string()
}

/// linux/rtc.h's `struct rtc_time` for `t` (Unix time), to the nearest
/// second, in UTC.
fn rtc_time(t: Duration) -> [libc::c_int; 9] {
    let secs = (t + Duration::from_millis(500)).as_secs() as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::gmtime_r(&secs, &mut tm) };
    [
        tm.tm_sec, tm.tm_min, tm.tm_hour, tm.tm_mday, tm.tm_mon, tm.tm_year, tm.tm_wday,
        tm.tm_yday, 0,
    ]
}

fn set_hardware_clock(t: Duration) -> std::io::Result<()> {
    use std::os::fd::AsRawFd;
    // _IOW('p', 0x0a, struct rtc_time)
    const RTC_SET_TIME: libc::c_ulong = 0x4024_700a;
    let rtc = std::fs::File::open("/dev/rtc0")?;
    let tm = rtc_time(t);
    if unsafe { libc::ioctl(rtc.as_raw_fd(), RTC_SET_TIME as _, tm.as_ptr()) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// Make the system's clock say what `r` does.
fn set_clock(r: Reading) -> Result<Change, String> {
    let right = r.time + r.at.elapsed();
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default();
    let off_ns = right.as_nanos() as i64 - now.as_nanos() as i64;
    let change = if off_ns.abs() < STEP_NS {
        let mut t: libc::timex = unsafe { std::mem::zeroed() };
        t.modes = libc::ADJ_OFFSET_SINGLESHOT;
        t.offset = (off_ns / 1000) as _;
        if unsafe { libc::adjtimex(&mut t) } < 0 {
            return Err(os_error());
        }
        Change::Slewed { off_ns }
    } else {
        let t = libc::timespec {
            tv_sec: right.as_secs() as _,
            tv_nsec: right.subsec_nanos() as _,
        };
        if unsafe { libc::clock_settime(libc::CLOCK_REALTIME, &t) } < 0 {
            return Err(os_error());
        }
        Change::Set { off_ns }
    };
    // At once, whatever happens to the box next.
    if let Err(e) = set_hardware_clock(r.time + r.at.elapsed()) {
        log::warn!("clock: can't set the hardware's: {e}");
    }
    // Synchronized, for the kernel: it keeps the hardware clock to the
    // fraction of a second, when it finds the right moment (RTC_SYSTOHC).
    let mut t: libc::timex = unsafe { std::mem::zeroed() };
    t.modes = libc::ADJ_STATUS | libc::ADJ_MAXERROR | libc::ADJ_ESTERROR;
    if unsafe { libc::adjtimex(&mut t) } < 0 {
        log::warn!("clock: the kernel doesn't take it as right: {}", os_error());
    }
    Ok(change)
}

// ------------------------------------------------------------- servers ----

/// Who to ask, in order.
fn servers(chosen: Option<&str>, router: &[String], policy: &[String]) -> Vec<String> {
    match chosen {
        Some(s) => vec![s.to_string()],
        None => router.iter().chain(policy).cloned().collect(),
    }
}

/// Ask them in turn until one gives the time.
fn ask_all(
    servers: &[String],
    refused: &mut HashMap<String, Instant>,
    answer: Duration,
) -> Option<(String, Reading)> {
    refused.retain(|_, t| t.elapsed() < REFUSED);
    for s in servers.iter() {
        if refused.contains_key(s) {
            continue;
        }
        let Some((host, port)) = parse_time_server(s) else {
            log::warn!("clock: {s}: not a server's name");
            continue;
        };
        let addr = match (host.as_str(), port).to_socket_addrs() {
            Ok(mut a) => a.find(|a| a.is_ipv4()),
            Err(_) => None,
        };
        let Some(addr) = addr else {
            log::info!("clock: {s}: its name wasn't found");
            continue;
        };
        match ask(addr, answer) {
            Ok(r) => return Some((s.clone(), r)),
            Err(Bad::Silent) => log::info!("clock: {s}: no answer"),
            Err(Bad::Invalid(why)) => log::warn!("clock: {s}: {why}"),
            Err(Bad::Refused) => {
                log::warn!("clock: {s}: asks to be left alone");
                refused.insert(s.clone(), Instant::now());
            }
        }
    }
    None
}

/// How long after the `n`th failure in a row (from 1).
fn retry(n: u32) -> Duration {
    (RETRY * (1 << (n.max(1) - 1).min(8))).min(RETRY_MAX)
}

/// Keep the clock right, forever (in its own thread).
pub fn run(shared: Shared) {
    let wake = WAKE.get_or_init(Wake::new);
    let mut settings = matte_settings::Reader::watched(self::wake);
    let policy = match matte_policy::TimePolicy::load() {
        Ok(p) => p.servers,
        Err(e) => {
            log::error!("{e}");
            vec![]
        }
    };
    let mut chosen: Option<Option<String>> = None;
    let mut network = None;
    let mut refused = HashMap::new();
    let mut failures = 0;
    let mut right = false;
    let mut due = Instant::now();
    loop {
        let want = settings.get().time_server.clone();
        if chosen.as_ref() != Some(&want) {
            // Asked at once, also with the time known: the viewer wants to
            // see whether it works.
            chosen = Some(want.clone());
            (failures, right, due) = (0, false, Instant::now());
            refused.clear();
            shared.lock().unwrap().set_clock(ClockStatus::default());
        }
        let now = shared.lock().unwrap().clock_network();
        if network.as_ref() != Some(&now) {
            if !right {
                (failures, due) = (0, Instant::now());
            }
            network = Some(now.clone());
        }
        if now.addresses.is_empty() {
            wake.wait(None);
            continue;
        }
        if Instant::now() < due {
            wake.wait(Some(due));
            continue;
        }
        let list = servers(want.as_deref(), &now.servers, &policy);
        let outcome = match ask_all(&list, &mut refused, ANSWER) {
            Some((server, r)) => set_clock(r).map(|c| (server, c)).map_err(|e| {
                log::error!("clock: can't set it: {e}");
                "The clock couldn't be set".to_string()
            }),
            None => Err(match &want {
                Some(s) => format!("No answer from {s}"),
                None => "No time server answered".into(),
            }),
        };
        match outcome {
            Ok((server, change)) => {
                (failures, right) = (0, true);
                due = Instant::now() + AGAIN;
                match change {
                    Change::Set { off_ns } => {
                        log::info!(
                            "clock: set by {server}, it was {} s off",
                            off_ns / 1_000_000_000
                        );
                        // A handshake's age is told by this clock.
                        vpn::wake();
                    }
                    Change::Slewed { off_ns } => {
                        log::info!("clock: right by {server}, {} ms off", off_ns / 1_000_000)
                    }
                }
                shared.lock().unwrap().set_clock(ClockStatus {
                    server: Some(server),
                    error: None,
                });
            }
            Err(error) => {
                (failures, right) = (failures + 1, false);
                due = Instant::now() + retry(failures);
                let mut st = shared.lock().unwrap();
                let server = st.status.clock.take().and_then(|c| c.server);
                st.set_clock(ClockStatus {
                    server,
                    error: Some(error),
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONCE: [u8; 8] = [1, 2, 3, 4, 5, 6, 7, 8];
    /// 7 December 2026, 18:00 UTC.
    const NOW: u64 = 1_796_666_400;

    fn stamp(unix: u64, frac: u32) -> [u8; 8] {
        let mut b = [0u8; 8];
        b[..4].copy_from_slice(&((unix + NTP_TO_UNIX) as u32).to_be_bytes());
        b[4..].copy_from_slice(&frac.to_be_bytes());
        b
    }

    fn answer(nonce: [u8; 8], unix: u64) -> [u8; 48] {
        let mut p = [0u8; 48];
        p[0] = 4 << 3 | 4;
        p[1] = 2;
        p[24..32].copy_from_slice(&nonce);
        p[32..40].copy_from_slice(&stamp(unix, 0));
        p[40..48].copy_from_slice(&stamp(unix, 1 << 31));
        p
    }

    #[test]
    fn an_answer_gives_the_time_it_arrived() {
        let p = answer(NONCE, NOW);
        // 0.7 s in all, 0.5 of them in the server: 0.1 s each way.
        let t = parse(&p, NONCE, Duration::from_millis(700)).unwrap();
        assert_eq!(t, Duration::from_millis(NOW * 1000 + 600));
        assert_eq!(request(NONCE)[0], 0x23);
        assert_eq!(request(NONCE)[40..], NONCE);
    }

    #[test]
    fn bad_answers_are_refused() {
        let trip = Duration::from_millis(20);
        let good = answer(NONCE, NOW);
        assert!(parse(&good, NONCE, trip).is_ok());
        assert!(parse(&good[..47], NONCE, trip).is_err(), "short");
        assert!(parse(&good, [0; 8], trip).is_err(), "someone else's");
        let with = |i: usize, v: u8| {
            let mut p = good;
            p[i] = v;
            parse(&p, NONCE, trip)
        };
        assert!(with(0, 4 << 3 | 3).is_err(), "a request");
        assert!(with(0, 3 << 6 | 4 << 3 | 4).is_err(), "not synchronized");
        assert!(with(1, 16).is_err(), "not synchronized");
        assert_eq!(with(1, 0), Err(Bad::Refused));
        let mut p = good;
        p[40..48].fill(0);
        assert!(parse(&p, NONCE, trip).is_err(), "no time");
        assert!(
            parse(&answer(NONCE, 978_307_200), NONCE, trip).is_err(),
            "2001"
        );
        assert!(parse(&good, NONCE, Duration::from_secs(2)).is_err(), "slow");
    }

    #[test]
    fn times_after_2036_are_right() {
        // NTP's seconds start over at 2085978496, 7 February 2036 (that very
        // second is written as zero, which means "unknown").
        for t in [FLOOR, 2_085_978_495, 2_085_978_497, 2_500_000_000] {
            assert_eq!(unix(&stamp(t, 0)), Some(Duration::from_secs(t)));
        }
        assert_eq!(unix(&stamp(FLOOR - 1, 0)), None);
    }

    #[test]
    fn the_hardware_clock_gets_the_nearest_second_in_utc() {
        // 7 December 2026, 18:00:00.6 UTC, a Monday.
        let t = rtc_time(Duration::from_millis(NOW * 1000 + 600));
        assert_eq!(t, [1, 0, 18, 7, 11, 126, 1, 340, 0]);
    }

    #[test]
    fn retries_are_further_and_further_apart() {
        let s: Vec<u64> = (1..10).map(|n| retry(n).as_secs()).collect();
        assert_eq!(s, [5, 10, 20, 40, 80, 160, 320, 640, 900]);
        assert_eq!(retry(u32::MAX), RETRY_MAX);
    }

    #[test]
    fn a_chosen_server_is_asked_alone() {
        let l = |s: &[&str]| s.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let (router, policy) = (l(&["192.168.1.1"]), l(&["a", "b"]));
        assert_eq!(servers(None, &router, &policy), ["192.168.1.1", "a", "b"]);
        assert_eq!(servers(Some("mine"), &router, &policy), ["mine"]);
    }

    /// A server on this PC: `reply` makes each answer from the request's
    /// nonce. Its address, and how often it was asked.
    fn server(
        reply: impl Fn([u8; 8]) -> Option<[u8; 48]> + Send + 'static,
    ) -> (String, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
        let name = sock.local_addr().unwrap().to_string();
        let asked = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let n = asked.clone();
        std::thread::spawn(move || {
            let mut b = [0u8; 512];
            while let Ok((len, from)) = sock.recv_from(&mut b) {
                assert_eq!(len, 48);
                n.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                if let Some(p) = reply(b[40..48].try_into().unwrap()) {
                    let _ = sock.send_to(&p, from);
                }
            }
        });
        (name, asked)
    }

    #[test]
    fn the_next_server_is_asked_when_one_is_no_good() {
        use std::sync::atomic::Ordering::SeqCst;
        // Its answers take no time here: the half second it says it took
        // is more than the whole trip, and counts for nothing.
        let (good, _) = server(|n| Some(answer(n, NOW)));
        let (silent, tries) = server(|_| None);
        let (forged, _) = server(|_| Some(answer([9; 8], NOW)));
        let (tired, asked) = server(|n| {
            let mut p = answer(n, NOW);
            p[1] = 0;
            Some(p)
        });
        let mut refused = HashMap::new();
        let wait = Duration::from_millis(100);
        let list = [silent.clone(), forged, tired, good.clone()];
        for _ in 0..2 {
            let (by, r) = ask_all(&list, &mut refused, wait).unwrap();
            assert_eq!(by, good);
            assert_eq!(r.time.as_secs(), NOW);
        }
        assert_eq!(tries.load(SeqCst), 4, "twice each time");
        assert_eq!(asked.load(SeqCst), 1, "left alone once it said so");
        assert!(ask_all(&[silent], &mut refused, wait).is_none());
    }
}
