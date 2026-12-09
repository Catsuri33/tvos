//! A small DHCPv4 client (RFC 2131): DISCOVER -> OFFER -> REQUEST -> ACK,
//! then RENEWING (unicast REQUEST to the server at T1) and REBINDING
//! (broadcast REQUEST at T2) to keep the address.

use std::net::Ipv4Addr;
use std::time::Duration;

pub const DISCOVER: u8 = 1;
pub const OFFER: u8 = 2;
pub const REQUEST: u8 = 3;
pub const ACK: u8 = 5;
pub const NAK: u8 = 6;

const MAGIC: [u8; 4] = [99, 130, 83, 99];

#[derive(Debug, Clone, PartialEq)]
pub struct Lease {
    pub address: Ipv4Addr,
    pub netmask: Ipv4Addr,
    pub router: Option<Ipv4Addr>,
    pub dns: Vec<Ipv4Addr>,
    /// Time servers (option 42).
    pub ntp: Vec<Ipv4Addr>,
    pub server: Ipv4Addr,
    pub lease_secs: u32,
    /// T1 and T2 if the server gave them (options 58 and 59).
    pub renew_secs: Option<u32>,
    pub rebind_secs: Option<u32>,
}

impl Lease {
    pub fn prefix_len(&self) -> u8 {
        u32::from(self.netmask).count_ones() as u8
    }

    /// The lease an ACK grants. `server` is the one asked, kept when the
    /// ACK doesn't name itself (some servers omit it when renewing).
    pub fn from_ack(ack: &Reply, server: Ipv4Addr) -> Self {
        Self {
            address: ack.yiaddr,
            netmask: ack.netmask.unwrap_or(Ipv4Addr::new(255, 255, 255, 0)),
            router: ack.router,
            dns: ack.dns.clone(),
            ntp: ack.ntp.clone(),
            server: ack.server.unwrap_or(server),
            lease_secs: ack.lease_secs.unwrap_or(3600),
            renew_secs: ack.renew_secs,
            rebind_secs: ack.rebind_secs,
        }
    }

    fn total(&self) -> Duration {
        Duration::from_secs(self.lease_secs.into())
    }

    /// T1: 1/2 of the lease unless the server said otherwise.
    pub fn t1(&self) -> Duration {
        let d = self
            .renew_secs
            .map(|s| Duration::from_secs(s.into()))
            .unwrap_or(self.total() / 2);
        d.min(self.t2())
    }

    /// T2: 7/8 of the lease unless the server said otherwise.
    pub fn t2(&self) -> Duration {
        let d = self
            .rebind_secs
            .map(|s| Duration::from_secs(s.into()))
            .unwrap_or(self.total() * 7 / 8);
        d.min(self.total())
    }

    /// Where the lease stands `elapsed` after it was granted.
    pub fn phase(&self, elapsed: Duration) -> Phase {
        if elapsed < self.t1() {
            Phase::Bound
        } else if elapsed < self.t2() {
            Phase::Renewing
        } else if elapsed < self.total() {
            Phase::Rebinding
        } else {
            Phase::Expired
        }
    }

    /// How long after `elapsed` to try again when renewing or rebinding
    /// got no answer (RFC 2131 4.4.5): half the time left until T2
    /// (renewing) or the end of the lease (rebinding), at least 60 s, but
    /// never past that point. Bound: until T1.
    pub fn retry_in(&self, elapsed: Duration) -> Duration {
        let until = match self.phase(elapsed) {
            Phase::Bound => return self.t1() - elapsed,
            Phase::Renewing => self.t2(),
            Phase::Rebinding => self.total(),
            Phase::Expired => return Duration::ZERO,
        };
        let left = until - elapsed;
        (left / 2).max(Duration::from_secs(60)).min(left)
    }

    /// Whether the address configuration differs (what the interface,
    /// routes and resolv.conf hold), as opposed to the timers only.
    pub fn same_config(&self, other: &Lease) -> bool {
        self.address == other.address
            && self.netmask == other.netmask
            && self.router == other.router
            && self.dns == other.dns
            && self.ntp == other.ntp
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// Before T1: nothing to do.
    Bound,
    /// T1..T2: ask the server that granted the lease (unicast).
    Renewing,
    /// T2..end: ask any server (broadcast).
    Rebinding,
    /// Over: the address must go.
    Expired,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Reply {
    pub kind: u8,
    pub xid: u32,
    pub yiaddr: Ipv4Addr,
    pub server: Option<Ipv4Addr>,
    pub netmask: Option<Ipv4Addr>,
    pub router: Option<Ipv4Addr>,
    pub dns: Vec<Ipv4Addr>,
    pub ntp: Vec<Ipv4Addr>,
    pub lease_secs: Option<u32>,
    pub renew_secs: Option<u32>,
    pub rebind_secs: Option<u32>,
}

/// DISCOVER (INIT state).
pub fn discover(xid: u32, mac: [u8; 6], hostname: &str) -> Vec<u8> {
    build(DISCOVER, xid, mac, None, None, None, hostname)
}

/// REQUEST answering an offer (SELECTING): broadcast, with the offered
/// address and the chosen server.
pub fn request_offer(
    xid: u32,
    mac: [u8; 6],
    offered: Ipv4Addr,
    server: Ipv4Addr,
    hostname: &str,
) -> Vec<u8> {
    build(
        REQUEST,
        xid,
        mac,
        None,
        Some(offered),
        Some(server),
        hostname,
    )
}

/// REQUEST extending a lease (RENEWING, unicast to the server; REBINDING,
/// broadcast): the address goes in `ciaddr`, no requested address or
/// server identifier (RFC 2131 4.3.2).
pub fn request_renew(xid: u32, mac: [u8; 6], address: Ipv4Addr, hostname: &str) -> Vec<u8> {
    build(REQUEST, xid, mac, Some(address), None, None, hostname)
}

/// Build a client message.
fn build(
    kind: u8,
    xid: u32,
    mac: [u8; 6],
    ciaddr: Option<Ipv4Addr>,
    requested: Option<Ipv4Addr>,
    server: Option<Ipv4Addr>,
    hostname: &str,
) -> Vec<u8> {
    let mut p = vec![0u8; 240];
    p[0] = 1; // BOOTREQUEST
    p[1] = 1; // Ethernet
    p[2] = 6; // hardware address length
    p[4..8].copy_from_slice(&xid.to_be_bytes());
    match ciaddr {
        // Configured: the server answers that address directly.
        Some(ip) => p[12..16].copy_from_slice(&ip.octets()),
        // Broadcast flag: we have no address yet.
        None => p[10] = 0x80,
    }
    p[28..34].copy_from_slice(&mac);
    p[236..240].copy_from_slice(&MAGIC);
    p.extend_from_slice(&[53, 1, kind]);
    // Client identifier: hardware type + MAC.
    p.extend_from_slice(&[61, 7, 1]);
    p.extend_from_slice(&mac);
    if let Some(ip) = requested {
        p.extend_from_slice(&[50, 4]);
        p.extend_from_slice(&ip.octets());
    }
    if let Some(ip) = server {
        p.extend_from_slice(&[54, 4]);
        p.extend_from_slice(&ip.octets());
    }
    if !hostname.is_empty() && hostname.len() < 64 {
        p.extend_from_slice(&[12, hostname.len() as u8]);
        p.extend_from_slice(hostname.as_bytes());
    }
    // Parameter request list: subnet, router, DNS, time servers, lease
    // time, T1, T2.
    p.extend_from_slice(&[55, 7, 1, 3, 6, 42, 51, 58, 59]);
    p.push(255);
    p
}

fn ip(b: &[u8]) -> Option<Ipv4Addr> {
    (b.len() >= 4).then(|| Ipv4Addr::new(b[0], b[1], b[2], b[3]))
}

/// Parse a server reply addressed to `mac`.
pub fn parse(p: &[u8], mac: [u8; 6]) -> Option<Reply> {
    if p.len() < 240 || p[0] != 2 || p[236..240] != MAGIC || p[28..34] != mac {
        return None;
    }
    let mut r = Reply {
        kind: 0,
        xid: u32::from_be_bytes(p[4..8].try_into().ok()?),
        yiaddr: ip(&p[16..20])?,
        server: None,
        netmask: None,
        router: None,
        dns: Vec::new(),
        ntp: Vec::new(),
        lease_secs: None,
        renew_secs: None,
        rebind_secs: None,
    };
    let mut i = 240;
    while i < p.len() {
        let code = p[i];
        if code == 255 {
            break;
        }
        if code == 0 {
            i += 1;
            continue;
        }
        let len = *p.get(i + 1)? as usize;
        let v = p.get(i + 2..i + 2 + len)?;
        match code {
            53 => r.kind = *v.first()?,
            54 => r.server = ip(v),
            1 => r.netmask = ip(v),
            3 => r.router = ip(v),
            6 => r.dns = v.chunks_exact(4).filter_map(ip).collect(),
            42 => r.ntp = v.chunks_exact(4).filter_map(ip).collect(),
            51 => r.lease_secs = v.try_into().ok().map(u32::from_be_bytes),
            58 => r.renew_secs = v.try_into().ok().map(u32::from_be_bytes),
            59 => r.rebind_secs = v.try_into().ok().map(u32::from_be_bytes),
            _ => {}
        }
        i += 2 + len;
    }
    (r.kind != 0).then_some(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAC: [u8; 6] = [0x52, 0x54, 0, 0x12, 0x34, 0x56];

    fn server_reply(kind: u8, xid: u32) -> Vec<u8> {
        let mut p = vec![0u8; 240];
        p[0] = 2;
        p[4..8].copy_from_slice(&xid.to_be_bytes());
        p[16..20].copy_from_slice(&[10, 0, 2, 15]);
        p[28..34].copy_from_slice(&MAC);
        p[236..240].copy_from_slice(&MAGIC);
        p.extend_from_slice(&[
            53, 1, kind, 54, 4, 10, 0, 2, 2, 1, 4, 255, 255, 255, 0, 3, 4, 10, 0, 2, 2,
        ]);
        p.extend_from_slice(&[6, 8, 10, 0, 2, 3, 1, 1, 1, 1, 51, 4, 0, 0, 0x0e, 0x10, 255]);
        p
    }

    fn has(opts: &[u8], code: u8) -> bool {
        // Walk the options (a byte search could hit a value).
        let mut i = 0;
        while i < opts.len() && opts[i] != 255 {
            if opts[i] == code {
                return true;
            }
            i += 2 + opts[i + 1] as usize;
        }
        false
    }

    #[test]
    fn request_has_required_options() {
        let p = request_offer(
            7,
            MAC,
            Ipv4Addr::new(10, 0, 2, 15),
            Ipv4Addr::new(10, 0, 2, 2),
            "matte",
        );
        assert_eq!(&p[236..240], &MAGIC);
        assert_eq!(p[10], 0x80, "broadcast flag");
        assert_eq!(&p[12..16], &[0, 0, 0, 0], "no ciaddr");
        let opts = &p[240..];
        assert_eq!(&opts[..3], &[53, 1, REQUEST]);
        assert!(opts.windows(6).any(|w| w == [50, 4, 10, 0, 2, 15]));
        assert!(opts.windows(6).any(|w| w == [54, 4, 10, 0, 2, 2]));
        assert_eq!(*opts.last().unwrap(), 255);
    }

    #[test]
    fn discover_asks_for_the_timers() {
        let p = discover(9, MAC, "");
        assert_eq!(&p[4..8], &9u32.to_be_bytes());
        assert_eq!(p[10], 0x80);
        let opts = &p[240..];
        assert_eq!(&opts[..3], &[53, 1, DISCOVER]);
        assert!(opts
            .windows(9)
            .any(|w| w == [55, 7, 1, 3, 6, 42, 51, 58, 59]));
        assert!(!has(opts, 50) && !has(opts, 54) && !has(opts, 12));
    }

    #[test]
    fn renew_request_uses_ciaddr() {
        let p = request_renew(11, MAC, Ipv4Addr::new(10, 0, 2, 15), "matte");
        assert_eq!(&p[12..16], &[10, 0, 2, 15], "ciaddr");
        assert_eq!(&p[10..12], &[0, 0], "no broadcast flag");
        let opts = &p[240..];
        assert_eq!(&opts[..3], &[53, 1, REQUEST]);
        // RFC 2131 4.3.2: no requested address nor server id when renewing.
        assert!(!has(opts, 50));
        assert!(!has(opts, 54));
        assert!(has(opts, 61) && has(opts, 12));
    }

    fn lease(secs: u32) -> Lease {
        Lease::from_ack(
            &parse(&server_reply(ACK, 1), MAC).unwrap(),
            Ipv4Addr::new(10, 0, 2, 2),
        )
        .with_secs(secs)
    }

    impl Lease {
        fn with_secs(mut self, s: u32) -> Self {
            self.lease_secs = s;
            self
        }
    }

    const fn s(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    #[test]
    fn phases_follow_t1_t2() {
        let l = lease(3600);
        assert_eq!((l.t1(), l.t2()), (s(1800), s(3150)));
        assert_eq!(l.phase(s(0)), Phase::Bound);
        assert_eq!(l.phase(s(1799)), Phase::Bound);
        assert_eq!(l.phase(s(1800)), Phase::Renewing);
        assert_eq!(l.phase(s(3150)), Phase::Rebinding);
        assert_eq!(l.phase(s(3599)), Phase::Rebinding);
        assert_eq!(l.phase(s(3600)), Phase::Expired);
    }

    #[test]
    fn server_timers_are_used_but_bounded() {
        let mut l = lease(1000);
        l.renew_secs = Some(100);
        l.rebind_secs = Some(200);
        assert_eq!((l.t1(), l.t2()), (s(100), s(200)));
        // Nonsense from the server: T1 > T2 > lease.
        l.renew_secs = Some(5000);
        l.rebind_secs = Some(4000);
        assert_eq!((l.t1(), l.t2()), (s(1000), s(1000)));
    }

    #[test]
    fn retries_wait_half_the_time_left_at_least_a_minute() {
        let l = lease(3600); // T1 1800, T2 3150
        assert_eq!(l.retry_in(s(100)), s(1700), "bound: until T1");
        assert_eq!(l.retry_in(s(1800)), s(675), "renewing: (3150 - 1800) / 2");
        assert_eq!(l.retry_in(s(3000)), s(75));
        assert_eq!(l.retry_in(s(3100)), s(50), "at least 60 s, but not past T2");
        assert_eq!(l.retry_in(s(3150)), s(225), "rebinding: (3600 - 3150) / 2");
        assert_eq!(l.retry_in(s(3500)), s(60));
        assert_eq!(l.retry_in(s(3580)), s(20), "not past the end");
        assert_eq!(l.retry_in(s(3600)), s(0));
        // A retry schedule always reaches expiry in a bounded number of
        // tries, without spinning.
        let (mut t, mut tries) = (l.t1(), 0);
        while l.phase(t) != Phase::Expired {
            let d = l.retry_in(t);
            assert!(d > Duration::ZERO);
            t += d;
            tries += 1;
        }
        assert!(tries < 20, "{tries}");
    }

    #[test]
    fn config_changes_are_seen() {
        let a = lease(3600);
        let mut b = a.clone();
        b.lease_secs = 7200;
        assert!(a.same_config(&b), "timers only");
        b.router = Some(Ipv4Addr::new(10, 0, 2, 1));
        assert!(!a.same_config(&b));
        let mut c = a.clone();
        c.dns.pop();
        assert!(!a.same_config(&c));
        let mut d = a.clone();
        d.netmask = Ipv4Addr::new(255, 255, 0, 0);
        assert!(!a.same_config(&d));
    }

    #[test]
    fn parses_server_timers() {
        let mut p = server_reply(ACK, 3);
        p.pop();
        p.extend_from_slice(&[58, 4, 0, 0, 0, 100, 59, 4, 0, 0, 0, 200, 255]);
        let r = parse(&p, MAC).unwrap();
        assert_eq!((r.renew_secs, r.rebind_secs), (Some(100), Some(200)));
    }

    #[test]
    fn parses_time_servers() {
        assert!(parse(&server_reply(ACK, 1), MAC).unwrap().ntp.is_empty());
        let mut p = server_reply(ACK, 3);
        p.pop();
        p.extend_from_slice(&[42, 8, 10, 0, 2, 4, 10, 0, 2, 5, 255]);
        assert_eq!(
            parse(&p, MAC).unwrap().ntp,
            [Ipv4Addr::new(10, 0, 2, 4), Ipv4Addr::new(10, 0, 2, 5)]
        );
    }

    #[test]
    fn parses_ack() {
        let r = parse(&server_reply(ACK, 42), MAC).unwrap();
        assert_eq!(r.kind, ACK);
        assert_eq!(r.xid, 42);
        assert_eq!(r.yiaddr, Ipv4Addr::new(10, 0, 2, 15));
        assert_eq!(r.router, Some(Ipv4Addr::new(10, 0, 2, 2)));
        assert_eq!(
            r.dns,
            vec![Ipv4Addr::new(10, 0, 2, 3), Ipv4Addr::new(1, 1, 1, 1)]
        );
        assert_eq!(r.lease_secs, Some(3600));
        assert_eq!(r.netmask, Some(Ipv4Addr::new(255, 255, 255, 0)));
    }

    #[test]
    fn ignores_other_clients() {
        let mut other = MAC;
        other[5] = 0;
        assert!(parse(&server_reply(ACK, 1), other).is_none());
    }
}
