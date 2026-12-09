//! WireGuard configuration files (`wg-quick`'s format), as netd applies
//! them and Settings checks them before adding one (decision 0032).
//!
//! What the box can't do is left out and said in `Config::notes`: IPv6 (the
//! tunnel carries IPv4) and commands (`PostUp`...), which are never run. What
//! would leave a tunnel that can't work is an error. Errors are for the
//! viewer and never quote a key.

use std::fmt;
use std::net::{Ipv4Addr, Ipv6Addr};

/// The largest file read: a real one is under 1 KiB.
pub const MAX_BYTES: usize = 64 * 1024;
/// Together they keep what netd sends the kernel in one netlink message.
const MAX_PEERS: usize = 16;
const MAX_ROUTES: usize = 1000;

/// A 32-byte key. `Debug` doesn't show it: it may be a private one.
#[derive(Clone, PartialEq, Eq)]
pub struct Key(pub [u8; 32]);

impl fmt::Debug for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Key(..)")
    }
}

const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

impl Key {
    /// From base64: 43 characters and a `=`.
    pub fn parse(s: &str) -> Result<Self, String> {
        let b = s.trim().as_bytes();
        if b.len() != 44 || b[43] != b'=' {
            return Err("A key is 44 characters long and ends with =".into());
        }
        let mut out = Vec::with_capacity(33);
        let (mut acc, mut bits) = (0u32, 0);
        for c in &b[..43] {
            let Some(v) = BASE64.iter().position(|x| x == c) else {
                return Err("A key has only letters, digits, + and /".into());
            };
            acc = (acc << 6) | v as u32;
            bits += 6;
            if bits >= 8 {
                bits -= 8;
                out.push((acc >> bits) as u8);
                acc &= (1 << bits) - 1;
            }
        }
        // The last character carries two bits too many: zero in a real key.
        if acc != 0 {
            return Err("This key has a wrong character".into());
        }
        Ok(Self(out.try_into().expect("43 characters are 32 bytes")))
    }

    pub fn to_base64(&self) -> String {
        let mut s = String::with_capacity(44);
        for c in self.0.chunks(3) {
            let n = (c[0] as u32) << 16
                | (*c.get(1).unwrap_or(&0) as u32) << 8
                | *c.get(2).unwrap_or(&0) as u32;
            for i in 0..=c.len() {
                s.push(BASE64[(n >> (18 - 6 * i)) as usize & 63] as char);
            }
        }
        s.push('=');
        s
    }
}

/// An IPv4 network, or an address with its network's length.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cidr {
    pub address: Ipv4Addr,
    pub prefix: u8,
}

impl Cidr {
    pub fn netmask(&self) -> Ipv4Addr {
        Ipv4Addr::from(u32::MAX.checked_shl(32 - self.prefix as u32).unwrap_or(0))
    }

    /// The network: its address without the host's bits.
    pub fn network(&self) -> Self {
        Self {
            address: Ipv4Addr::from(u32::from(self.address) & u32::from(self.netmask())),
            prefix: self.prefix,
        }
    }

    pub fn contains(&self, ip: Ipv4Addr) -> bool {
        u32::from(ip) & u32::from(self.netmask()) == u32::from(self.network().address)
    }
}

impl fmt::Display for Cidr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.address, self.prefix)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    /// A name or an IPv4 address.
    pub host: String,
    pub port: u16,
}

impl Endpoint {
    pub fn parse(s: &str) -> Result<Self, String> {
        let s = s.trim();
        if s.starts_with('[') || s.parse::<Ipv6Addr>().is_ok() {
            return Err("The server's address is IPv6, which Matte doesn't support".into());
        }
        let Some((host, port)) = s.rsplit_once(':') else {
            return Err("The server's address needs its port, like vpn.example.org:51820".into());
        };
        let name = |c: char| c.is_ascii_alphanumeric() || "-._".contains(c);
        if host.is_empty() || host.len() > 253 || !host.chars().all(name) {
            return Err("The server's address isn't a name or an IPv4 address".into());
        }
        match port.parse() {
            Ok(port) if port != 0 => Ok(Self {
                host: host.into(),
                port,
            }),
            _ => Err("The server's port is a number from 1 to 65535".into()),
        }
    }
}

impl fmt::Display for Endpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.host, self.port)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Peer {
    pub public_key: Key,
    pub preshared_key: Option<Key>,
    pub endpoint: Option<Endpoint>,
    /// What goes through this peer.
    pub allowed_ips: Vec<Cidr>,
    /// Seconds; `None`: not in the file.
    pub keepalive: Option<u16>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub private_key: Key,
    pub address: Cidr,
    pub dns: Vec<Ipv4Addr>,
    pub mtu: Option<u16>,
    pub listen_port: Option<u16>,
    pub peers: Vec<Peer>,
    /// The file sends IPv6 networks through the tunnel (`AllowedIPs`),
    /// which carries IPv4 only.
    pub ipv6_networks: bool,
    /// What the file asks for and the box doesn't do, for the viewer.
    pub notes: Vec<String>,
}

impl Config {
    /// Every network that goes through the tunnel.
    pub fn routes(&self) -> impl Iterator<Item = Cidr> + '_ {
        self.peers
            .iter()
            .flat_map(|p| p.allowed_ips.iter().copied())
    }

    /// Whether everything goes through it: `0.0.0.0/0`, or its two halves.
    pub fn everything(&self) -> bool {
        let has = |a: [u8; 4], prefix| {
            let to = Cidr {
                address: a.into(),
                prefix,
            };
            self.routes().any(|r| r == to)
        };
        has([0; 4], 0) || (has([0; 4], 1) && has([128, 0, 0, 0], 1))
    }

    /// Whether IPv6 traffic should go through it too: it takes everything,
    /// or names IPv6 networks. The tunnel carries IPv4 only, so while it is
    /// in use the box has no IPv6 at all (decision 0032).
    pub fn wants_ipv6(&self) -> bool {
        self.ipv6_networks || self.everything()
    }

    /// The server: the first peer that has an address.
    pub fn server(&self) -> Option<(&Peer, &Endpoint)> {
        self.peers
            .iter()
            .find_map(|p| Some((p, p.endpoint.as_ref()?)))
    }
}

/// The MTUs taken: less breaks IPv4, more is no real link.
pub const MTU_RANGE: std::ops::RangeInclusive<u16> = 576..=9000;

/// What a comma-separated list holds: IPv4 networks, and how many IPv6 ones
/// were left out.
pub fn parse_cidrs(s: &str) -> Result<(Vec<Cidr>, usize), String> {
    let (mut v4, mut v6) = (Vec::new(), 0);
    for item in s.split(',').map(str::trim).filter(|i| !i.is_empty()) {
        let (ip, prefix) = match item.split_once('/') {
            Some((ip, p)) => (ip, Some(p)),
            None => (item, None),
        };
        if ip.parse::<Ipv6Addr>().is_ok() {
            v6 += 1;
            continue;
        }
        let wrong = || format!("{item} isn't an IPv4 address or network");
        let address = ip.parse().map_err(|_| wrong())?;
        let prefix = match prefix {
            None => 32,
            Some(p) => p.parse().ok().filter(|p| *p <= 32).ok_or_else(wrong)?,
        };
        v4.push(Cidr { address, prefix });
    }
    Ok((v4, v6))
}

/// DNS servers; what isn't an IPv4 address (IPv6, search domains) is left
/// out and counted.
pub fn parse_dns(s: &str) -> (Vec<Ipv4Addr>, usize) {
    let items: Vec<&str> = s
        .split(',')
        .map(str::trim)
        .filter(|i| !i.is_empty())
        .collect();
    let v4: Vec<Ipv4Addr> = items.iter().filter_map(|i| i.parse().ok()).collect();
    let left_out = items.len() - v4.len();
    (v4, left_out)
}

#[derive(Default)]
struct RawPeer {
    public_key: Option<Key>,
    preshared_key: Option<Key>,
    endpoint: Option<Endpoint>,
    allowed_ips: Vec<Cidr>,
    keepalive: Option<u16>,
}

/// Read a configuration file.
pub fn parse(text: &str) -> Result<Config, String> {
    if text.len() > MAX_BYTES {
        return Err("This file is too large to be a WireGuard configuration".into());
    }
    enum Section {
        None,
        Interface,
        Peer,
    }
    let mut section = Section::None;
    let mut private_key = None;
    let mut addresses = Vec::new();
    let mut dns = Vec::new();
    let (mut mtu, mut listen_port) = (None, None);
    let mut peers: Vec<RawPeer> = Vec::new();
    let (mut ipv6, mut commands, mut other_dns) = (false, false, false);
    let mut ipv6_networks = false;
    let mut unknown: Vec<String> = Vec::new();

    for (n, line) in text.trim_start_matches('\u{feff}').lines().enumerate() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let at = |e: String| format!("Line {}: {e}", n + 1);
        if line.starts_with('[') {
            section = match line.to_ascii_lowercase().as_str() {
                "[interface]" => Section::Interface,
                "[peer]" => {
                    peers.push(RawPeer::default());
                    Section::Peer
                }
                _ => return Err(at("not a WireGuard section".into())),
            };
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            return Err(at("not a WireGuard setting".into()));
        };
        let (key, value) = (key.trim().to_ascii_lowercase(), value.trim());
        let number = |what: &str| {
            value
                .parse::<u16>()
                .map_err(|_| at(format!("{what} isn't a number from 0 to 65535")))
        };
        match (&section, key.as_str()) {
            (Section::None, _) => {
                return Err("This isn't a WireGuard configuration".into());
            }
            (Section::Interface, "privatekey") => {
                private_key = Some(Key::parse(value).map_err(at)?)
            }
            (Section::Interface, "address") => {
                let (v4, v6) = parse_cidrs(value).map_err(at)?;
                addresses.extend(v4);
                ipv6 |= v6 > 0;
            }
            (Section::Interface, "dns") => {
                let (v4, left_out) = parse_dns(value);
                dns.extend(v4);
                other_dns |= left_out > 0;
            }
            (Section::Interface, "mtu") => {
                let m = number("MTU")?;
                if !MTU_RANGE.contains(&m) {
                    return Err(at("MTU is from 576 to 9000".into()));
                }
                mtu = Some(m);
            }
            (Section::Interface, "listenport") => listen_port = Some(number("ListenPort")?),
            (Section::Interface, "preup" | "postup" | "predown" | "postdown") => commands = true,
            (Section::Peer, k) => {
                let p = peers.last_mut().expect("in a [Peer]");
                match k {
                    "publickey" => p.public_key = Some(Key::parse(value).map_err(at)?),
                    "presharedkey" => p.preshared_key = Some(Key::parse(value).map_err(at)?),
                    "endpoint" => p.endpoint = Some(Endpoint::parse(value).map_err(at)?),
                    "allowedips" => {
                        let (v4, v6) = parse_cidrs(value).map_err(at)?;
                        p.allowed_ips.extend(v4.iter().map(Cidr::network));
                        ipv6 |= v6 > 0;
                        ipv6_networks |= v6 > 0;
                    }
                    "persistentkeepalive" if value.eq_ignore_ascii_case("off") => {
                        p.keepalive = Some(0)
                    }
                    "persistentkeepalive" => p.keepalive = Some(number("PersistentKeepalive")?),
                    _ => unknown.push(k.into()),
                }
            }
            (Section::Interface, k) => unknown.push(k.into()),
        }
    }

    let private_key = private_key.ok_or("The private key is missing")?;
    let Some(&address) = addresses.first() else {
        return Err(if ipv6 {
            "The box's address in the VPN is only IPv6, which Matte doesn't support".into()
        } else {
            "The box's address in the VPN is missing".into()
        });
    };
    let peers = peers
        .into_iter()
        .map(|p| {
            Ok(Peer {
                public_key: p.public_key.ok_or("The server's public key is missing")?,
                preshared_key: p.preshared_key,
                endpoint: p.endpoint,
                allowed_ips: p.allowed_ips,
                keepalive: p.keepalive,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    if peers.is_empty() {
        return Err("The server ([Peer]) is missing".into());
    }
    if peers.iter().all(|p| p.endpoint.is_none()) {
        return Err("The server's address (Endpoint) is missing".into());
    }
    let routes: usize = peers.iter().map(|p| p.allowed_ips.len()).sum();
    if routes == 0 {
        return Err("No IPv4 network goes through this VPN (AllowedIPs)".into());
    }
    if peers.len() > MAX_PEERS || routes > MAX_ROUTES {
        return Err("This configuration has too many servers or networks".into());
    }

    let mut notes = Vec::new();
    if ipv6_networks {
        notes.push(
            "The VPN carries IPv4 only: while it is in use, the box has no IPv6.".to_string(),
        );
    } else if ipv6 {
        notes.push("Its IPv6 addresses aren't used: the VPN carries IPv4 only.".to_string());
    }
    if addresses.len() > 1 {
        notes.push(format!("Only its first address is used: {address}."));
    }
    if other_dns {
        notes.push("Only its IPv4 DNS servers are used.".into());
    }
    if commands {
        notes.push("Its commands (PostUp and the like) are never run.".into());
    }
    if !unknown.is_empty() {
        notes.push("Some of its settings aren't supported and are ignored.".into());
    }
    Ok(Config {
        private_key,
        address,
        dns,
        mtu,
        listen_port,
        peers,
        ipv6_networks,
        notes,
    })
}

/// The fields typed in Settings, as the viewer left them.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Typed {
    pub private_key: String,
    pub address: String,
    pub public_key: String,
    pub endpoint: String,
    pub allowed_ips: String,
    pub dns: String,
    pub preshared_key: String,
    pub mtu: String,
    pub listen_port: String,
    pub keepalive: String,
}

impl fmt::Debug for Typed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Typed(..)")
    }
}

impl Typed {
    /// The file they make: added like any other, through `parse`.
    pub fn to_conf(&self) -> String {
        let line = |s: &mut String, k: &str, v: &str| {
            // One value stays one line, whatever was typed.
            let v: String = v.chars().filter(|c| !c.is_control()).collect();
            if !v.trim().is_empty() {
                s.push_str(&format!("{k} = {}\n", v.trim()));
            }
        };
        let mut s = String::from("[Interface]\n");
        line(&mut s, "PrivateKey", &self.private_key);
        line(&mut s, "Address", &self.address);
        line(&mut s, "DNS", &self.dns);
        line(&mut s, "MTU", &self.mtu);
        line(&mut s, "ListenPort", &self.listen_port);
        s.push_str("\n[Peer]\n");
        line(&mut s, "PublicKey", &self.public_key);
        line(&mut s, "PresharedKey", &self.preshared_key);
        line(&mut s, "Endpoint", &self.endpoint);
        line(&mut s, "AllowedIPs", &self.allowed_ips);
        line(&mut s, "PersistentKeepalive", &self.keepalive);
        s
    }
}

/// A setting of a saved file that can be changed: the box's own, or its
/// server's (`Config::server`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Setting {
    PrivateKey,
    Address,
    Dns,
    PublicKey,
    PresharedKey,
    Endpoint,
    AllowedIps,
    Mtu,
    ListenPort,
    Keepalive,
}

impl Setting {
    fn key(self) -> &'static str {
        match self {
            Setting::PrivateKey => "PrivateKey",
            Setting::Address => "Address",
            Setting::Dns => "DNS",
            Setting::PublicKey => "PublicKey",
            Setting::PresharedKey => "PresharedKey",
            Setting::Endpoint => "Endpoint",
            Setting::AllowedIps => "AllowedIPs",
            Setting::Mtu => "MTU",
            Setting::ListenPort => "ListenPort",
            Setting::Keepalive => "PersistentKeepalive",
        }
    }

    fn of_the_box(self) -> bool {
        matches!(
            self,
            Setting::PrivateKey
                | Setting::Address
                | Setting::Dns
                | Setting::Mtu
                | Setting::ListenPort
        )
    }
}

/// `text` with these settings changed (an empty value: removed), and
/// everything else in it as it was. An error if it couldn't work any more.
pub fn edit(text: &str, changes: &[(Setting, String)]) -> Result<String, String> {
    let server = parse(text)?
        .peers
        .iter()
        .position(|p| p.endpoint.is_some())
        .expect("parse wants a server");
    let mut out = String::new();
    // In the section being read: the changes that belong there.
    let mut here: Vec<&(Setting, String)> = Vec::new();
    let (mut peers, mut interface_seen) = (0, false);
    for line in text.trim_start_matches('\u{feff}').lines() {
        let bare = line.split('#').next().unwrap_or("").trim();
        if bare.starts_with('[') {
            let interface = bare.eq_ignore_ascii_case("[interface]");
            let ours = interface || peers == server;
            here = changes
                .iter()
                .filter(|(s, _)| ours && s.of_the_box() == interface)
                .collect();
            out.push_str(line);
            out.push('\n');
            if !(interface && interface_seen) {
                for (s, v) in &here {
                    // One value stays one line, whatever was typed.
                    let v: String = v.chars().filter(|c| !c.is_control()).collect();
                    if !v.trim().is_empty() {
                        out.push_str(&format!("{} = {}\n", s.key(), v.trim()));
                    }
                }
            }
            if interface {
                interface_seen = true;
            } else {
                peers += 1;
            }
            continue;
        }
        let key = bare.split('=').next().unwrap_or("").trim();
        if !here.iter().any(|(s, _)| s.key().eq_ignore_ascii_case(key)) {
            out.push_str(line);
            out.push('\n');
        }
    }
    parse(&out)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PRIVATE: &str = "yAnz5TF+lXXJte14tji3zlMNq+hd2rYUIgJBgB3fBmk=";
    const PUBLIC: &str = "xTIBA5rboUvnH4htodjb6e697QjLERt1NAB4mZqp8Dg=";

    fn conf(interface: &str, peer: &str) -> String {
        format!(
            "[Interface]\nPrivateKey = {PRIVATE}\n{interface}\n[Peer]\nPublicKey = {PUBLIC}\n{peer}\n"
        )
    }

    fn cidr(s: &str) -> Cidr {
        parse_cidrs(s).unwrap().0[0]
    }

    #[test]
    fn keys_round_trip_and_are_never_shown() {
        let k = Key::parse(PRIVATE).unwrap();
        assert_eq!(k.to_base64(), PRIVATE);
        assert_eq!(k.0[0], 0xc8);
        assert_eq!(format!("{k:?}"), "Key(..)");
        for bad in ["", "abc", &PRIVATE[1..], &PRIVATE.replace('+', "-")] {
            let e = Key::parse(bad).unwrap_err();
            assert!(bad.len() < 10 || !e.contains(bad), "{e}");
        }
        // Bits past the 32nd byte.
        assert!(Key::parse(&PRIVATE.replace("mk=", "ml=")).is_err());
        let c = parse(&conf(
            "Address = 10.0.0.2/32",
            "Endpoint = a.b:1\nAllowedIPs = 10.0.0.0/24",
        ))
        .unwrap();
        assert!(!format!("{c:?}").contains(PRIVATE));
    }

    #[test]
    fn a_whole_file() {
        let c = parse(&conf(
            "Address = 10.8.0.2/24 # the box\nDNS = 10.8.0.1\nMTU = 1380\nListenPort=51821",
            &format!("PresharedKey = {PRIVATE}\nEndpoint = vpn.example.org:51820\nAllowedIPs = 10.8.0.7/24, 192.168.1.0/24\nPersistentKeepalive = 15"),
        ))
        .unwrap();
        assert_eq!(c.address.to_string(), "10.8.0.2/24");
        assert_eq!(c.dns, [Ipv4Addr::new(10, 8, 0, 1)]);
        assert_eq!((c.mtu, c.listen_port), (Some(1380), Some(51821)));
        let (p, e) = c.server().unwrap();
        assert_eq!(e.to_string(), "vpn.example.org:51820");
        assert_eq!(p.keepalive, Some(15));
        assert!(p.preshared_key.is_some());
        // Host bits are cleared, as the kernel wants in a route.
        let routes: Vec<String> = c.routes().map(|r| r.to_string()).collect();
        assert_eq!(routes, ["10.8.0.0/24", "192.168.1.0/24"]);
        assert!(c.notes.is_empty(), "{:?}", c.notes);
    }

    #[test]
    fn case_bom_and_line_ends_dont_matter() {
        let t = conf(
            "address=10.0.0.2",
            "ENDPOINT=1.2.3.4:51820\nallowedips=0.0.0.0/0",
        );
        let c = parse(&format!("\u{feff}{}", t.replace('\n', "\r\n"))).unwrap();
        assert_eq!(c.address.prefix, 32);
        assert_eq!(c.routes().next().unwrap().to_string(), "0.0.0.0/0");
    }

    #[test]
    fn ipv6_and_commands_are_left_out_and_said() {
        let c = parse(&conf(
            "Address = 10.0.0.2/32, fd00::2/128\nDNS = 10.0.0.1, fd00::1, lan\nPostUp = rm -rf /",
            "Endpoint = 1.2.3.4:51820\nAllowedIPs = 0.0.0.0/0, ::/0",
        ))
        .unwrap();
        assert_eq!(c.routes().count(), 1);
        assert_eq!(c.dns.len(), 1);
        assert_eq!(c.notes.len(), 3, "{:?}", c.notes);
        assert!(!format!("{:?}", c.notes).contains("rm -rf"));
    }

    #[test]
    fn what_cant_work_is_refused() {
        let peer = "Endpoint = 1.2.3.4:51820\nAllowedIPs = 0.0.0.0/0";
        for (text, why) in [
            ("".into(), "private key"),
            ("hello".into(), "not a WireGuard setting"),
            ("a = b".into(), "isn't a WireGuard"),
            (conf("", peer), "address in the VPN is missing"),
            (conf("Address = fd00::2/128", peer), "only IPv6"),
            (conf("Address = 10.0.0.2/33", peer), "10.0.0.2/33"),
            (
                conf("Address = 10.0.0.2", "AllowedIPs = 0.0.0.0/0"),
                "Endpoint",
            ),
            (
                conf("Address = 10.0.0.2", "Endpoint = [fd00::1]:51820"),
                "IPv6",
            ),
            (
                conf("Address = 10.0.0.2", "Endpoint = a.b:1\nAllowedIPs = ::/0"),
                "AllowedIPs",
            ),
            (
                format!("[Interface]\nPrivateKey = {PRIVATE}\nAddress = 10.0.0.2"),
                "[Peer]",
            ),
        ] {
            let e = parse(&text).unwrap_err();
            assert!(e.contains(why), "{e} (expected {why})");
            assert!(!e.contains(PRIVATE));
        }
        assert!(parse(&"#".repeat(MAX_BYTES + 1)).is_err());
    }

    #[test]
    fn endpoints() {
        assert!(Endpoint::parse("my-box.example.org:51820").is_ok());
        for bad in ["example.org", "example.org:0", "a b:1", ":51820", "x:99999"] {
            assert!(Endpoint::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn everything_or_some_networks() {
        let all = |ips: &str| {
            let peer = format!("Endpoint = a.b:1\nAllowedIPs = {ips}");
            parse(&conf("Address = 10.0.0.2", &peer))
                .unwrap()
                .everything()
        };
        assert!(all("10.0.0.0/8, 0.0.0.0/0"));
        assert!(all("0.0.0.0/1, 128.0.0.0/1"));
        assert!(!all("0.0.0.0/1"));
        assert!(!all("10.0.0.0/8"));
    }

    #[test]
    fn ipv6_is_wanted_with_everything_or_ipv6_networks() {
        let v6 = |address: &str, ips: &str| {
            let peer = format!("Endpoint = a.b:1\nAllowedIPs = {ips}");
            parse(&conf(&format!("Address = {address}"), &peer))
                .unwrap()
                .wants_ipv6()
        };
        assert!(v6("10.0.0.2", "0.0.0.0/0"), "everything");
        assert!(v6("10.0.0.2", "10.0.0.0/8, fd00::/8"), "an IPv6 network");
        assert!(!v6("10.0.0.2", "10.0.0.0/8"), "IPv4 networks only");
        assert!(
            !v6("10.0.0.2, fd00::2/128", "10.0.0.0/8"),
            "an IPv6 address alone sends nothing through"
        );
    }

    #[test]
    fn networks() {
        assert!(cidr("192.168.1.0/24").contains(Ipv4Addr::new(192, 168, 1, 9)));
        assert!(!cidr("192.168.1.0/24").contains(Ipv4Addr::new(192, 168, 2, 9)));
        assert!(cidr("0.0.0.0/0").contains(Ipv4Addr::new(8, 8, 8, 8)));
        assert_eq!(cidr("0.0.0.0/0").netmask(), Ipv4Addr::UNSPECIFIED);
        assert_eq!(cidr("10.0.0.1").netmask(), Ipv4Addr::BROADCAST);
    }

    #[test]
    fn an_edit_changes_only_what_it_names() {
        // Two peers: the server is the second, the one with an address.
        let text = format!(
            "# mine\n[Interface]\nPrivateKey = {PRIVATE}\nAddress = 10.0.0.2/32\nMTU = 1380\nDNS = 10.0.0.1\n\n[Peer]\nPublicKey = {PUBLIC}\nAllowedIPs = 10.1.0.0/24\n\n[Peer]\npublickey = {PUBLIC}\nPresharedKey = {PRIVATE}\nEndpoint = old.example.org:51820\nAllowedIPs = 10.0.0.0/24\nAllowedIPs = 10.2.0.0/24\nPersistentKeepalive = 15\n"
        );
        let before = parse(&text).unwrap();
        assert_eq!(parse(&edit(&text, &[]).unwrap()).unwrap(), before);
        let new = edit(
            &text,
            &[
                (Setting::Endpoint, "new.example.org:1234".into()),
                (Setting::AllowedIps, "0.0.0.0/0".into()),
                (Setting::PresharedKey, String::new()),
                (Setting::Dns, String::new()),
                (Setting::Mtu, "1280".into()),
                (Setting::ListenPort, "51821".into()),
                (Setting::Keepalive, String::new()),
            ],
        )
        .unwrap();
        assert!(new.starts_with("# mine\n"));
        let mut want = before.clone();
        want.dns.clear();
        (want.mtu, want.listen_port) = (Some(1280), Some(51821));
        want.peers[1].keepalive = None;
        want.peers[1].endpoint = Some(Endpoint::parse("new.example.org:1234").unwrap());
        want.peers[1].allowed_ips = vec![cidr("0.0.0.0/0")];
        want.peers[1].preshared_key = None;
        assert_eq!(parse(&new).unwrap(), want);
        // What couldn't work is refused, and no line can be slipped in.
        assert!(edit(&text, &[(Setting::Endpoint, String::new())]).is_err());
        assert!(edit(&text, &[(Setting::PrivateKey, "x".into())]).is_err());
        assert!(edit(&text, &[(Setting::Address, "10.0.0.3\nMTU = 600".into())]).is_err());
    }

    #[test]
    fn typed_fields_make_a_file() {
        let t = Typed {
            private_key: PRIVATE.into(),
            address: " 10.0.0.2/32 ".into(),
            public_key: PUBLIC.into(),
            endpoint: "vpn.example.org:51820".into(),
            // A line break can't add a setting of its own.
            allowed_ips: "10.0.0.0/24\nEndpoint = evil:1".into(),
            ..Default::default()
        };
        assert!(parse(&t.to_conf()).is_err());
        let t = Typed {
            allowed_ips: "10.0.0.0/24".into(),
            ..t
        };
        let c = parse(&t.to_conf()).unwrap();
        assert_eq!(c.server().unwrap().1.host, "vpn.example.org");
        assert!(c.dns.is_empty());
        assert_eq!(
            (c.mtu, c.listen_port, c.peers[0].keepalive),
            (None, None, None)
        );
        let t = Typed {
            mtu: "1280".into(),
            listen_port: "51821".into(),
            keepalive: "15".into(),
            ..t
        };
        let c = parse(&t.to_conf()).unwrap();
        assert_eq!(
            (c.mtu, c.listen_port, c.peers[0].keepalive),
            (Some(1280), Some(51821), Some(15))
        );
        assert_eq!(format!("{t:?}"), "Typed(..)");
    }
}
