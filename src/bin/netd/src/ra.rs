//! IPv6 router advertisements: the DNS servers a link's router announces
//! (RFC 8106, RDNSS), and the ones typed in Settings (decision 0051).
//!
//! The kernel gives the links their IPv6 addresses and routes (SLAAC);
//! netd only reads the DNS servers. A raw ICMPv6 socket gets every router
//! advertisement; one is asked for (a router solicitation) when a link
//! comes up, rather than waiting minutes for the next one. What a router
//! announces lasts as long as it says, and goes with the link.

use crate::Shared;
use matte_ipc::LinkState;
use matte_ipc::Wake;
use std::collections::{BTreeMap, HashSet};
use std::io;
use std::net::{IpAddr, Ipv6Addr};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

const SOLICITATION: u8 = 133;
const ADVERTISEMENT: u8 = 134;
const RDNSS: u8 = 25;
/// <netinet/icmp6.h>: not in the libc crate.
const ICMP6_FILTER: libc::c_int = 1;
/// Asked this many times, this far apart (RFC 4861's MAX_RTR_SOLICITATIONS,
/// RTR_SOLICITATION_INTERVAL), the first once the link-local address is
/// likely through duplicate address detection.
const SOLICIT: (u8, Duration, Duration) = (3, Duration::from_secs(4), Duration::from_secs(1));

static WAKE: OnceLock<Wake> = OnceLock::new();
/// Links that joined another network: asked again.
static REJOINED: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Something it follows changed (the links, the settings, an announcement).
pub fn wake() {
    if let Some(w) = WAKE.get() {
        w.wake();
    }
}

/// `link` joined another network (Wi-Fi): what the old one's router
/// announced is gone, and the new one's is asked for.
pub fn rejoined(shared: &Shared, link: &str) {
    shared.lock().unwrap().forget_announced_dns(link);
    REJOINED.lock().unwrap().push(link.to_string());
    wake();
}

/// An advertisement's RDNSS options: each one's servers and lifetime (s).
/// `None` if it isn't a well-formed router advertisement.
pub fn rdnss(ra: &[u8]) -> Option<Vec<(Vec<Ipv6Addr>, u32)>> {
    if ra.len() < 16 || ra[0] != ADVERTISEMENT || ra[1] != 0 {
        return None;
    }
    let mut out = Vec::new();
    let mut opts = &ra[16..];
    while opts.len() >= 2 {
        let len = opts[1] as usize * 8;
        // RFC 4861: an option of length 0 makes the whole message invalid.
        if len == 0 || len > opts.len() {
            return None;
        }
        let (o, rest) = opts.split_at(len);
        // RFC 8106: length 3 or more, odd (8 bytes, then 16 per address).
        if o[0] == RDNSS && len >= 24 && (len / 8) % 2 == 1 {
            let lifetime = u32::from_be_bytes([o[4], o[5], o[6], o[7]]);
            let servers = o[8..]
                .chunks_exact(16)
                .map(|c| Ipv6Addr::from(<[u8; 16]>::try_from(c).unwrap()))
                .filter(|a| !(a.is_unspecified() || a.is_loopback() || a.is_multicast()))
                .collect();
            out.push((servers, lifetime));
        }
        opts = rest;
    }
    Some(out)
}

/// The DNS servers typed in Settings, per link; those that can't be are
/// left out (Settings checks them as they are typed).
fn typed(settings: &matte_settings::Settings) -> BTreeMap<String, Vec<IpAddr>> {
    settings
        .dns_servers
        .iter()
        .filter_map(
            |(link, servers)| match matte_settings::parse_dns_servers(&servers.join(",")) {
                Ok(s) if !s.is_empty() => Some((link.clone(), s)),
                Ok(_) => None,
                Err(e) => {
                    log::warn!("{link}: DNS servers left out: {e}");
                    None
                }
            },
        )
        .collect()
}

/// Whether a link in this state may hear its router.
pub fn has_carrier(state: LinkState) -> bool {
    matches!(
        state,
        LinkState::Configuring | LinkState::Connected | LinkState::Failed
    )
}

/// Follow the routers' announcements, their lifetimes and the settings,
/// forever (in its own thread).
pub fn run(shared: Shared) {
    let wake = WAKE.get_or_init(Wake::new);
    let socket = match Icmp6::open() {
        Ok(s) => {
            let s = Arc::new(s);
            let (s2, shared) = (s.clone(), shared.clone());
            std::thread::spawn(move || listen(&s2, &shared));
            Some(s)
        }
        Err(e) => {
            log::warn!("no IPv6 ({e}): the DNS servers are DHCP's only");
            None
        }
    };
    let mut settings = matte_settings::Reader::watched(self::wake);
    let mut up: HashSet<String> = HashSet::new();
    // Links to ask: when next, and how many times more.
    let mut solicit: Vec<(String, Instant, u8)> = Vec::new();
    loop {
        let manual = typed(settings.get());
        let now = Instant::now();
        let (links, expiry) = {
            let mut st = shared.lock().unwrap();
            st.set_manual_dns(manual);
            st.expire_dns(now);
            let links: HashSet<String> = st
                .status
                .interfaces
                .iter()
                .filter(|i| has_carrier(i.state))
                .map(|i| i.name.clone())
                .collect();
            (links, st.dns.next_expiry())
        };
        for name in REJOINED.lock().unwrap().drain(..) {
            up.remove(&name);
        }
        for name in links.difference(&up) {
            solicit.push((name.clone(), now + SOLICIT.2, SOLICIT.0));
        }
        up = links;
        solicit.retain(|(name, _, left)| up.contains(name) && *left > 0);
        if let Some(socket) = &socket {
            for (name, when, left) in solicit.iter_mut().filter(|s| s.1 <= now) {
                if let Err(e) = socket.solicit(name) {
                    log::debug!("{name}: router solicitation: {e}");
                }
                *left -= 1;
                *when = now + SOLICIT.1;
            }
            solicit.retain(|s| s.2 > 0);
        } else {
            solicit.clear();
        }
        let next = solicit.iter().map(|s| s.1).chain(expiry).min();
        wake.wait(next);
    }
}

/// Read router advertisements until the socket fails.
fn listen(socket: &Icmp6, shared: &Shared) {
    loop {
        let (msg, link, hops, from) = match socket.recv() {
            Ok(m) => m,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return log::error!("router advertisements: {e}"),
        };
        // RFC 4861 6.1.2: from a router on the link, not forwarded.
        if hops != 255 || !from.is_unicast_link_local() {
            continue;
        }
        let Some(options) = rdnss(&msg) else {
            continue;
        };
        if options.is_empty() {
            continue;
        }
        let mut st = shared.lock().unwrap();
        let Some(kind) = st
            .status
            .interfaces
            .iter()
            .find(|i| i.name == link && has_carrier(i.state))
            .map(|i| i.kind)
        else {
            continue;
        };
        let now = Instant::now();
        for (servers, lifetime) in options {
            if st.announce_dns(&link, kind, &servers, lifetime, now) {
                log::info!(
                    "{link}: DNS servers from the router {from}: {servers:?} ({lifetime} s)"
                );
            }
        }
        drop(st);
        wake();
    }
}

/// A raw ICMPv6 socket that receives router advertisements only.
struct Icmp6(OwnedFd);

impl Icmp6 {
    fn open() -> io::Result<Self> {
        let fd = unsafe {
            libc::socket(
                libc::AF_INET6,
                libc::SOCK_RAW | libc::SOCK_CLOEXEC,
                libc::IPPROTO_ICMPV6,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let s = Self(unsafe { OwnedFd::from_raw_fd(fd) });
        // A bit set blocks that type.
        let mut filter = [u32::MAX; 8];
        filter[(ADVERTISEMENT >> 5) as usize] &= !(1 << (ADVERTISEMENT & 31));
        s.set(libc::IPPROTO_ICMPV6, ICMP6_FILTER, &filter)?;
        s.set(libc::IPPROTO_IPV6, libc::IPV6_RECVPKTINFO, &1i32)?;
        s.set(libc::IPPROTO_IPV6, libc::IPV6_RECVHOPLIMIT, &1i32)?;
        // Neighbour discovery is sent with hop limit 255.
        s.set(libc::IPPROTO_IPV6, libc::IPV6_MULTICAST_HOPS, &255i32)?;
        Ok(s)
    }

    fn set<T>(&self, level: libc::c_int, name: libc::c_int, value: &T) -> io::Result<()> {
        let r = unsafe {
            libc::setsockopt(
                self.0.as_raw_fd(),
                level,
                name,
                value as *const T as *const libc::c_void,
                std::mem::size_of::<T>() as libc::socklen_t,
            )
        };
        if r < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// Ask the routers on `link` to advertise now (to ff02::2).
    fn solicit(&self, link: &str) -> io::Result<()> {
        let index = if_index(link)?;
        let mut to: libc::sockaddr_in6 = unsafe { std::mem::zeroed() };
        to.sin6_family = libc::AF_INET6 as libc::sa_family_t;
        to.sin6_addr.s6_addr = Ipv6Addr::new(0xff02, 0, 0, 0, 0, 0, 0, 2).octets();
        to.sin6_scope_id = index;
        // Type, code, checksum (the kernel's), reserved.
        let msg = [SOLICITATION, 0, 0, 0, 0, 0, 0, 0];
        let r = unsafe {
            libc::sendto(
                self.0.as_raw_fd(),
                msg.as_ptr() as *const libc::c_void,
                msg.len(),
                0,
                &to as *const _ as *const libc::sockaddr,
                std::mem::size_of_val(&to) as libc::socklen_t,
            )
        };
        if r < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// The next message: its bytes, the link it came on, its hop limit and
    /// its sender.
    fn recv(&self) -> io::Result<(Vec<u8>, String, i32, Ipv6Addr)> {
        let mut buf = vec![0u8; 1500];
        let mut from: libc::sockaddr_in6 = unsafe { std::mem::zeroed() };
        let mut iov = libc::iovec {
            iov_base: buf.as_mut_ptr() as *mut libc::c_void,
            iov_len: buf.len(),
        };
        let mut control = [0u64; 16];
        let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
        msg.msg_name = &mut from as *mut _ as *mut libc::c_void;
        msg.msg_namelen = std::mem::size_of_val(&from) as libc::socklen_t;
        msg.msg_iov = &mut iov;
        msg.msg_iovlen = 1;
        msg.msg_control = control.as_mut_ptr() as *mut libc::c_void;
        msg.msg_controllen = std::mem::size_of_val(&control) as _;
        let n = unsafe { libc::recvmsg(self.0.as_raw_fd(), &mut msg, 0) };
        if n < 0 {
            return Err(io::Error::last_os_error());
        }
        buf.truncate(n as usize);
        let (mut index, mut hops) = (0u32, -1i32);
        unsafe {
            let mut c = libc::CMSG_FIRSTHDR(&msg);
            while !c.is_null() {
                let data = libc::CMSG_DATA(c);
                match ((*c).cmsg_level, (*c).cmsg_type) {
                    (libc::IPPROTO_IPV6, libc::IPV6_PKTINFO) => {
                        let info = std::ptr::read_unaligned(data as *const libc::in6_pktinfo);
                        index = info.ipi6_ifindex as u32;
                    }
                    (libc::IPPROTO_IPV6, libc::IPV6_HOPLIMIT) => {
                        hops = std::ptr::read_unaligned(data as *const i32);
                    }
                    _ => {}
                }
                c = libc::CMSG_NXTHDR(&msg, c);
            }
        }
        let name = if_name(index).unwrap_or_default();
        Ok((buf, name, hops, Ipv6Addr::from(from.sin6_addr.s6_addr)))
    }
}

/// Be a router on `link`, forever, as tools/vpn-test.sh needs one: an
/// advertisement every second, to all nodes, of the /64 `prefix` (for
/// addresses, SLAAC) and of the DNS server `dns`.
#[cfg(test)]
pub fn advertise(link: &str, prefix: Ipv6Addr, dns: Ipv6Addr) -> ! {
    let socket = Icmp6::open().expect("an ICMPv6 socket");
    let index = if_index(link).expect(link);
    // Header: type, code, checksum (the kernel's), hop limit, flags, router
    // lifetime (1800 s), reachable and retransmission times.
    let mut msg = vec![ADVERTISEMENT, 0, 0, 0, 64, 0, 0x07, 0x08];
    msg.extend([0; 8]);
    // Prefix information: /64, on link and for addresses, valid and
    // preferred for an hour.
    msg.extend([3, 4, 64, 0xc0]);
    msg.extend(3600u32.to_be_bytes());
    msg.extend(3600u32.to_be_bytes());
    msg.extend([0; 4]);
    msg.extend(prefix.octets());
    msg.extend([RDNSS, 3, 0, 0]);
    msg.extend(1800u32.to_be_bytes());
    msg.extend(dns.octets());
    let mut to: libc::sockaddr_in6 = unsafe { std::mem::zeroed() };
    to.sin6_family = libc::AF_INET6 as libc::sa_family_t;
    to.sin6_addr.s6_addr = Ipv6Addr::new(0xff02, 0, 0, 0, 0, 0, 0, 1).octets();
    to.sin6_scope_id = index;
    loop {
        // Fails until the link-local address is through DAD.
        unsafe {
            libc::sendto(
                socket.0.as_raw_fd(),
                msg.as_ptr() as *const libc::c_void,
                msg.len(),
                0,
                &to as *const _ as *const libc::sockaddr,
                std::mem::size_of_val(&to) as libc::socklen_t,
            )
        };
        std::thread::sleep(Duration::from_secs(1));
    }
}

fn if_index(name: &str) -> io::Result<u32> {
    let c = std::ffi::CString::new(name).map_err(|_| io::ErrorKind::InvalidInput)?;
    match unsafe { libc::if_nametoindex(c.as_ptr()) } {
        0 => Err(io::Error::last_os_error()),
        i => Ok(i),
    }
}

fn if_name(index: u32) -> Option<String> {
    let mut buf = [0 as libc::c_char; libc::IF_NAMESIZE];
    let p = unsafe { libc::if_indextoname(index, buf.as_mut_ptr()) };
    (!p.is_null()).then(|| {
        unsafe { std::ffi::CStr::from_ptr(p) }
            .to_string_lossy()
            .into_owned()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A router advertisement with these options after its header.
    fn ra(options: &[u8]) -> Vec<u8> {
        let mut m = vec![ADVERTISEMENT, 0, 0, 0, 64, 0, 0x07, 0x08];
        m.extend([0; 8]);
        m.extend(options);
        m
    }

    fn rdnss_option(lifetime: u32, servers: &[&str]) -> Vec<u8> {
        let mut o = vec![RDNSS, (1 + 2 * servers.len()) as u8, 0, 0];
        o.extend(lifetime.to_be_bytes());
        for s in servers {
            o.extend(s.parse::<Ipv6Addr>().unwrap().octets());
        }
        o
    }

    #[test]
    fn reads_the_dns_servers_a_router_announces() {
        // A source link-layer address option first, as routers send it.
        let mut opts = vec![1, 1, 0x02, 0, 0, 0, 0, 1];
        opts.extend(rdnss_option(1800, &["fe80::1", "2001:db8::53"]));
        assert_eq!(
            rdnss(&ra(&opts)),
            Some(vec![(
                vec!["fe80::1".parse().unwrap(), "2001:db8::53".parse().unwrap()],
                1800
            )])
        );
        assert_eq!(rdnss(&ra(&[1, 1, 0, 0, 0, 0, 0, 1])), Some(vec![]), "none");
        assert_eq!(
            rdnss(&ra(&rdnss_option(0, &["ff02::1", "2001:db8::53"]))),
            Some(vec![(vec!["2001:db8::53".parse().unwrap()], 0)]),
            "multicast is no server"
        );
    }

    #[test]
    fn malformed_ones_are_ignored() {
        assert_eq!(rdnss(&[ADVERTISEMENT, 0, 0]), None, "short");
        assert_eq!(rdnss(&ra(&[1, 0, 0, 0])), None, "an option of length 0");
        assert_eq!(
            rdnss(&ra(&[25, 5, 0, 0, 0, 0, 0, 1])),
            None,
            "longer than the message"
        );
        let mut even = rdnss_option(60, &["2001:db8::53"]);
        even[1] = 2;
        even.truncate(16);
        assert_eq!(rdnss(&ra(&even)), Some(vec![]), "an RDNSS of even length");
        let mut solicitation = ra(&[]);
        solicitation[0] = SOLICITATION;
        assert_eq!(rdnss(&solicitation), None);
    }
}
