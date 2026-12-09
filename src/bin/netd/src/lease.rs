//! Getting and keeping a DHCP lease on a link (the packets are in dhcp.rs).

use super::*;

pub(super) fn dhcp_socket(iface: &str) -> std::io::Result<UdpSocket> {
    udp_on(iface, 68)
}

/// A broadcast UDP socket on `port`, pinned to one interface. SO_REUSEADDR
/// and binding to the device before the port let one per interface coexist
/// (Ethernet and Wi-Fi each run their DHCP client on port 68).
pub(super) fn udp_on(iface: &str, port: u16) -> std::io::Result<UdpSocket> {
    use std::os::fd::FromRawFd;
    let fd = unsafe { libc::socket(libc::AF_INET, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC, 0) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let sock = unsafe { UdpSocket::from_raw_fd(fd) };
    let one: libc::c_int = 1;
    let name = std::ffi::CString::new(iface).unwrap();
    let opt = |level, name, val: *const libc::c_void, len| unsafe {
        libc::setsockopt(fd, level, name, val, len)
    };
    let int = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
    if opt(
        libc::SOL_SOCKET,
        libc::SO_REUSEADDR,
        &one as *const _ as *const _,
        int,
    ) < 0
        || opt(
            libc::SOL_SOCKET,
            libc::SO_BROADCAST,
            &one as *const _ as *const _,
            int,
        ) < 0
        || opt(
            libc::SOL_SOCKET,
            libc::SO_BINDTODEVICE,
            name.as_ptr() as *const _,
            name.as_bytes_with_nul().len() as libc::socklen_t,
        ) < 0
    {
        return Err(std::io::Error::last_os_error());
    }
    let mut addr: libc::sockaddr_in = unsafe { std::mem::zeroed() };
    addr.sin_family = libc::AF_INET as u16;
    addr.sin_port = port.to_be();
    if unsafe {
        libc::bind(
            fd,
            &addr as *const _ as *const libc::sockaddr,
            std::mem::size_of::<libc::sockaddr_in>() as u32,
        )
    } < 0
    {
        return Err(std::io::Error::last_os_error());
    }
    Ok(sock)
}

/// Send `msg` to `dest` and wait for the reply to `xid` of kind `want`
/// (or a NAK), sending again up to `tries` times (2, 4, 8, 8 s apart).
pub(super) fn exchange(
    sock: &UdpSocket,
    msg: &[u8],
    dest: Ipv4Addr,
    tries: u32,
    xid: u32,
    mac: [u8; 6],
    want: u8,
) -> Option<dhcp::Reply> {
    let dest = SocketAddrV4::new(dest, 67);
    for attempt in 0..tries {
        let _ = sock.send_to(msg, dest);
        let deadline = Instant::now() + Duration::from_secs(2 << attempt.min(2));
        let mut buf = [0u8; 1500];
        while let Some(left) = deadline.checked_duration_since(Instant::now()) {
            let _ = sock.set_read_timeout(Some(left.max(Duration::from_millis(10))));
            let Ok((n, _)) = sock.recv_from(&mut buf) else {
                break;
            };
            if let Some(r) = dhcp::parse(&buf[..n], mac) {
                if r.xid == xid && (r.kind == want || r.kind == dhcp::NAK) {
                    return Some(r);
                }
            }
        }
    }
    None
}

/// A fresh random transaction id: a late reply to an earlier exchange must
/// not match this one.
pub(super) fn new_xid(mac: [u8; 6]) -> u32 {
    let mut b = [0u8; 4];
    unsafe { libc::getrandom(b.as_mut_ptr().cast(), b.len(), 0) };
    u32::from_ne_bytes(b) ^ u32::from_be_bytes([mac[2], mac[3], mac[4], mac[5]])
}

pub(super) fn hostname() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .unwrap_or_default()
        .trim()
        .to_string()
}

/// INIT: DISCOVER, then REQUEST the offered address (broadcast).
pub(super) fn acquire(iface: &str, mac: [u8; 6]) -> Result<dhcp::Lease, String> {
    let sock = dhcp_socket(iface).map_err(|e| format!("socket: {e}"))?;
    let xid = new_xid(mac);
    let host = hostname();
    let offer = exchange(
        &sock,
        &dhcp::discover(xid, mac, &host),
        Ipv4Addr::BROADCAST,
        4,
        xid,
        mac,
        dhcp::OFFER,
    )
    .ok_or("no DHCP offer")?;
    let server = offer.server.ok_or("offer without server id")?;
    let ack = exchange(
        &sock,
        &dhcp::request_offer(xid, mac, offer.yiaddr, server, &host),
        Ipv4Addr::BROADCAST,
        4,
        xid,
        mac,
        dhcp::ACK,
    )
    .ok_or("no DHCP ack")?;
    if ack.kind == dhcp::NAK {
        return Err("DHCP server refused the address".into());
    }
    Ok(dhcp::Lease::from_ack(&ack, server))
}

/// What renewing or rebinding got.
pub(super) enum Renewal {
    Extended(dhcp::Lease),
    /// NAK: the address is no longer ours.
    Refused,
    /// No answer: try again later.
    NoAnswer,
}

/// RENEWING (unicast to the lease's server) or REBINDING (broadcast).
pub(super) fn renew(iface: &str, mac: [u8; 6], lease: &dhcp::Lease, phase: dhcp::Phase) -> Renewal {
    let Ok(sock) = dhcp_socket(iface) else {
        return Renewal::NoAnswer;
    };
    let xid = new_xid(mac);
    let dest = if phase == dhcp::Phase::Renewing {
        lease.server
    } else {
        Ipv4Addr::BROADCAST
    };
    // Two sends (2 s, then 4 s): RFC 2131's retransmission is the next
    // attempt, scheduled by `Lease::retry_in`.
    match exchange(
        &sock,
        &dhcp::request_renew(xid, mac, lease.address, &hostname()),
        dest,
        2,
        xid,
        mac,
        dhcp::ACK,
    ) {
        Some(r) if r.kind == dhcp::NAK => Renewal::Refused,
        // An ACK for another address isn't an extension of this lease.
        Some(r) if r.yiaddr != lease.address && !r.yiaddr.is_unspecified() => Renewal::Refused,
        Some(mut r) => {
            r.yiaddr = lease.address;
            Renewal::Extended(dhcp::Lease::from_ack(&r, lease.server))
        }
        None => Renewal::NoAnswer,
    }
}
