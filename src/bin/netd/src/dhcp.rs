//! A small DHCPv4 client (RFC 2131): DISCOVER -> OFFER -> REQUEST -> ACK.

use std::net::Ipv4Addr;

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
    pub server: Ipv4Addr,
    pub lease_secs: u32,
}

impl Lease {
    pub fn prefix_len(&self) -> u8 {
        u32::from(self.netmask).count_ones() as u8
    }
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
    pub lease_secs: Option<u32>,
}

/// Build a client message. `requested`/`server` are set for REQUEST.
pub fn build(kind: u8, xid: u32, mac: [u8; 6], requested: Option<Ipv4Addr>, server: Option<Ipv4Addr>, hostname: &str) -> Vec<u8> {
    let mut p = vec![0u8; 240];
    p[0] = 1; // BOOTREQUEST
    p[1] = 1; // Ethernet
    p[2] = 6; // hardware address length
    p[4..8].copy_from_slice(&xid.to_be_bytes());
    p[10] = 0x80; // broadcast flag: we have no address yet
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
    // Parameter request list: subnet, router, DNS, lease time.
    p.extend_from_slice(&[55, 4, 1, 3, 6, 51]);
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
        lease_secs: None,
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
            51 => r.lease_secs = v.try_into().ok().map(u32::from_be_bytes),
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
        p.extend_from_slice(&[53, 1, kind, 54, 4, 10, 0, 2, 2, 1, 4, 255, 255, 255, 0, 3, 4, 10, 0, 2, 2]);
        p.extend_from_slice(&[6, 8, 10, 0, 2, 3, 1, 1, 1, 1, 51, 4, 0, 0, 0x0e, 0x10, 255]);
        p
    }

    #[test]
    fn request_has_required_options() {
        let p = build(REQUEST, 7, MAC, Some(Ipv4Addr::new(10, 0, 2, 15)), Some(Ipv4Addr::new(10, 0, 2, 2)), "tvos");
        assert_eq!(&p[236..240], &MAGIC);
        let opts = &p[240..];
        assert_eq!(&opts[..3], &[53, 1, REQUEST]);
        assert!(opts.windows(6).any(|w| w == [50, 4, 10, 0, 2, 15]));
        assert_eq!(*opts.last().unwrap(), 255);
    }

    #[test]
    fn parses_ack() {
        let r = parse(&server_reply(ACK, 42), MAC).unwrap();
        assert_eq!(r.kind, ACK);
        assert_eq!(r.xid, 42);
        assert_eq!(r.yiaddr, Ipv4Addr::new(10, 0, 2, 15));
        assert_eq!(r.router, Some(Ipv4Addr::new(10, 0, 2, 2)));
        assert_eq!(r.dns, vec![Ipv4Addr::new(10, 0, 2, 3), Ipv4Addr::new(1, 1, 1, 1)]);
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
