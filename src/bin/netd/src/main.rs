//! tvos-netd: network links.
//!
//! Policy (all of it is here):
//! - Ethernet interfaces are brought up and configured with DHCPv4 when a
//!   cable is present. Address removed when the cable goes away. Links
//!   are followed through the kernel's link events (links.rs): adapters
//!   plugged in later are managed, unplugged ones forgotten.
//! - Leases are renewed (unicast at T1), rebound (broadcast at T2) and
//!   dropped when they expire (RFC 2131).
//! - Wi-Fi: iwd associates (see wifi.rs); once the link is up netd
//!   configures it with DHCPv4 exactly like Ethernet.
//! - With both up, Ethernet wins: its default route has the lower metric
//!   (100 vs 600) and its DNS servers are the ones written.
//! - VPN: a WireGuard tunnel over the preferred link (see vpn.rs). Its DNS
//!   servers, if it has any, replace the link's while it works.
//! - The clock is set from the network (see sntp.rs).
//! - DNS servers from DHCP are written to /run/dns/resolv.conf (the read-only
//!   root links /etc/resolv.conf there).
//!
//! Only with `--manage` does netd change anything. Without it (desktop
//! development) it observes the host's interfaces read-only.

mod dhcp;
mod links;
mod sntp;
mod testbed;
mod vpn;
mod wg;
mod wifi;

use std::net::{Ipv4Addr, SocketAddrV4, UdpSocket};
use std::sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tvos_ipc::*;

pub type Shared = Arc<Mutex<State>>;

/// Default-route metric per link kind: lower wins.
fn route_metric(kind: LinkKind) -> u16 {
    match kind {
        LinkKind::Ethernet => 100,
        LinkKind::Wifi => 600,
    }
}

#[derive(Default)]
pub struct State {
    pub status: NetStatus,
    publisher: Publisher,
    /// The last failed Wi-Fi connection: kept here, not only in the polled
    /// status, so a poll that started before the failure can't erase it.
    wifi_error: Option<WifiError>,
    /// DNS servers per interface from its lease; the preferred link's go
    /// to /run/dns/resolv.conf.
    dns: Vec<(String, LinkKind, Vec<Ipv4Addr>)>,
    /// Time servers per interface, from its lease.
    ntp: Vec<(String, LinkKind, Vec<Ipv4Addr>)>,
    /// The VPN's DNS servers while it works: used instead.
    vpn_dns: Vec<Ipv4Addr>,
    /// The kill switch blocks everything: no DNS servers at all, or names
    /// would still go out through the local network's.
    dns_blocked: bool,
    /// Since when the VPN is connected, while it is.
    vpn_since: Option<Instant>,
}

/// What asking for the time depends on.
#[derive(Debug, Clone, PartialEq)]
struct ClockNetwork {
    /// The box's addresses, one per connected link.
    addresses: Vec<String>,
    /// The preferred link's time servers.
    servers: Vec<String>,
    vpn: Option<(VpnState, VpnBlocked)>,
}

impl State {
    fn set_ntp(&mut self, name: &str, kind: LinkKind, servers: Vec<Ipv4Addr>) {
        self.ntp.retain(|(n, _, _)| n != name);
        if !servers.is_empty() {
            self.ntp.push((name.to_string(), kind, servers));
        }
        sntp::wake();
    }

    fn clock_network(&self) -> ClockNetwork {
        ClockNetwork {
            addresses: self
                .status
                .interfaces
                .iter()
                .filter(|i| i.state == LinkState::Connected)
                .filter_map(|i| Some(i.ipv4.as_ref()?.address.clone()))
                .collect(),
            // Ethernet's, then Wi-Fi's.
            servers: self
                .ntp
                .iter()
                .find(|n| n.1 == LinkKind::Ethernet)
                .or_else(|| self.ntp.first())
                .map(|n| n.2.iter().map(|a| a.to_string()).collect())
                .unwrap_or_default(),
            vpn: self
                .status
                .vpn
                .as_ref()
                .map(|v| (v.state.clone(), v.blocked)),
        }
    }

    fn set_clock(&mut self, clock: ClockStatus) {
        if self.status.clock.as_ref() != Some(&clock) {
            self.status.clock = Some(clock);
            self.notify();
        }
    }

    fn set_dns(&mut self, name: &str, kind: LinkKind, servers: Vec<Ipv4Addr>) {
        self.dns.retain(|(n, _, _)| n != name);
        if !servers.is_empty() {
            self.dns.push((name.to_string(), kind, servers));
        }
        write_resolv(&self.preferred_dns());
    }

    /// The VPN's servers, if any; without them, whether the links' are kept
    /// from being used.
    fn set_vpn_dns(&mut self, servers: Vec<Ipv4Addr>, blocked: bool) {
        if self.vpn_dns != servers || self.dns_blocked != blocked {
            self.vpn_dns = servers;
            self.dns_blocked = blocked;
            write_resolv(&self.preferred_dns());
        }
    }

    /// The VPN's, then Ethernet's, then Wi-Fi's.
    fn preferred_dns(&self) -> Vec<Ipv4Addr> {
        if !self.vpn_dns.is_empty() {
            return self.vpn_dns.clone();
        }
        if self.dns_blocked {
            return Vec::new();
        }
        self.link_dns()
    }

    /// Ethernet's, then Wi-Fi's.
    fn link_dns(&self) -> Vec<Ipv4Addr> {
        self.dns
            .iter()
            .find(|d| d.1 == LinkKind::Ethernet)
            .or_else(|| self.dns.first())
            .map(|d| d.2.clone())
            .unwrap_or_default()
    }

    fn set_vpn(&mut self, vpn: VpnStatus) {
        if vpn.state != VpnState::Connected {
            self.vpn_since = None;
        } else if self.vpn_since.is_none() {
            self.vpn_since = Some(Instant::now());
        }
        if self.status.vpn.as_ref() != Some(&vpn) {
            self.status.vpn = Some(vpn);
            self.notify();
            sntp::wake();
        }
    }

    pub fn set_wifi(&mut self, mut wifi: Option<WifiStatus>) {
        if let Some(w) = &mut wifi {
            w.last_error = self.wifi_error.clone();
        }
        if self.status.wifi != wifi {
            self.status.wifi = wifi;
            self.notify();
        }
    }

    fn set_iface(&mut self, iface: Interface) {
        match self
            .status
            .interfaces
            .iter_mut()
            .find(|i| i.name == iface.name)
        {
            Some(i) if *i == iface => return,
            Some(i) => *i = iface,
            None => {
                self.status.interfaces.push(iface);
                self.status.interfaces.sort_by(|a, b| a.name.cmp(&b.name));
            }
        }
        self.notify();
        vpn::wake();
        sntp::wake();
    }

    /// A Wi-Fi connection failed: shown with the next status.
    pub fn set_wifi_error(&mut self, e: WifiError) {
        self.wifi_error = Some(e);
        let wifi = self.status.wifi.clone();
        self.set_wifi(wifi);
    }

    fn remove_iface(&mut self, name: &str) {
        let before = self.status.interfaces.len();
        self.status.interfaces.retain(|i| i.name != name);
        if self.status.interfaces.len() != before {
            self.notify();
            vpn::wake();
            sntp::wake();
        }
    }

    fn notify(&mut self) {
        self.publisher
            .publish(&NetResponse::Status(self.status.clone()));
    }
}

fn sysfs(iface: &str, file: &str) -> Option<String> {
    std::fs::read_to_string(format!("/sys/class/net/{iface}/{file}"))
        .ok()
        .map(|s| s.trim().to_string())
}

fn link_kind(iface: &str) -> Option<LinkKind> {
    if std::path::Path::new(&format!("/sys/class/net/{iface}/wireless")).exists()
        || std::path::Path::new(&format!("/sys/class/net/{iface}/phy80211")).exists()
    {
        return Some(LinkKind::Wifi);
    }
    // ARPHRD_ETHER, and a real device (virtual bridges/veths have no device link).
    let is_ether = sysfs(iface, "type").as_deref() == Some("1");
    let has_device = std::path::Path::new(&format!("/sys/class/net/{iface}/device")).exists();
    (is_ether && has_device).then_some(LinkKind::Ethernet)
}

fn interfaces() -> Vec<(String, LinkKind)> {
    let mut v: Vec<_> = std::fs::read_dir("/sys/class/net")
        .map(|d| {
            d.flatten()
                .filter_map(|e| {
                    let name = e.file_name().to_string_lossy().into_owned();
                    link_kind(&name).map(|k| (name, k))
                })
                .collect()
        })
        .unwrap_or_default();
    v.sort_by(|a, b| a.0.cmp(&b.0));
    v
}

fn mac_of(iface: &str) -> [u8; 6] {
    let mut mac = [0u8; 6];
    if let Some(s) = sysfs(iface, "address") {
        for (i, part) in s.split(':').take(6).enumerate() {
            mac[i] = u8::from_str_radix(part, 16).unwrap_or(0);
        }
    }
    mac
}

fn carrier(iface: &str) -> bool {
    sysfs(iface, "carrier").as_deref() == Some("1")
}

// ------------------------------------------------------------- ioctls ------

struct Ctl(i32);

impl Ctl {
    fn new() -> std::io::Result<Self> {
        let fd = unsafe { libc::socket(libc::AF_INET, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC, 0) };
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(Self(fd))
    }

    fn ifreq(name: &str) -> libc::ifreq {
        let mut r: libc::ifreq = unsafe { std::mem::zeroed() };
        for (d, s) in r.ifr_name.iter_mut().zip(name.bytes().take(15)) {
            *d = s as libc::c_char;
        }
        r
    }

    fn ioctl(&self, req: libc::c_ulong, arg: *mut libc::c_void) -> std::io::Result<()> {
        if unsafe { libc::ioctl(self.0, req as _, arg) } < 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    }

    fn sockaddr(ip: Ipv4Addr) -> libc::sockaddr {
        let sin = libc::sockaddr_in {
            sin_family: libc::AF_INET as libc::sa_family_t,
            sin_port: 0,
            sin_addr: libc::in_addr {
                s_addr: u32::from(ip).to_be(),
            },
            sin_zero: [0; 8],
        };
        unsafe { std::mem::transmute::<libc::sockaddr_in, libc::sockaddr>(sin) }
    }

    fn set_up(&self, name: &str) -> std::io::Result<()> {
        let mut r = Self::ifreq(name);
        self.ioctl(libc::SIOCGIFFLAGS, &mut r as *mut _ as *mut _)?;
        unsafe { r.ifr_ifru.ifru_flags |= (libc::IFF_UP | libc::IFF_RUNNING) as libc::c_short };
        self.ioctl(libc::SIOCSIFFLAGS, &mut r as *mut _ as *mut _)
    }

    fn set_addr(&self, name: &str, ip: Ipv4Addr, mask: Ipv4Addr) -> std::io::Result<()> {
        let mut r = Self::ifreq(name);
        r.ifr_ifru.ifru_addr = Self::sockaddr(ip);
        self.ioctl(libc::SIOCSIFADDR, &mut r as *mut _ as *mut _)?;
        if ip.is_unspecified() {
            return Ok(());
        }
        let mut r = Self::ifreq(name);
        r.ifr_ifru.ifru_netmask = Self::sockaddr(mask);
        self.ioctl(libc::SIOCSIFNETMASK, &mut r as *mut _ as *mut _)
    }

    fn default_route(
        &self,
        req: libc::c_ulong,
        name: &str,
        gw: Ipv4Addr,
        metric: u16,
    ) -> std::io::Result<()> {
        let mut rt: libc::rtentry = unsafe { std::mem::zeroed() };
        rt.rt_dst = Self::sockaddr(Ipv4Addr::UNSPECIFIED);
        rt.rt_genmask = Self::sockaddr(Ipv4Addr::UNSPECIFIED);
        rt.rt_gateway = Self::sockaddr(gw);
        rt.rt_flags = libc::RTF_UP | libc::RTF_GATEWAY;
        // The ioctl's metric is the route metric + 1.
        rt.rt_metric = (metric + 1) as i16;
        let dev = std::ffi::CString::new(name).unwrap();
        rt.rt_dev = dev.as_ptr() as *mut _;
        self.ioctl(req, &mut rt as *mut _ as *mut _)
    }

    fn add_default_route(&self, name: &str, gw: Ipv4Addr, metric: u16) -> std::io::Result<()> {
        match self.default_route(libc::SIOCADDRT, name, gw, metric) {
            Err(e) if e.raw_os_error() == Some(libc::EEXIST) => Ok(()),
            r => r,
        }
    }

    /// Remove the route a lost lease left behind (Wi-Fi keeps the interface
    /// up between networks, so the kernel won't drop it by itself).
    fn del_default_route(&self, name: &str, gw: Ipv4Addr, metric: u16) {
        let _ = self.default_route(libc::SIOCDELRT, name, gw, metric);
    }
}

impl Drop for Ctl {
    fn drop(&mut self) {
        unsafe { libc::close(self.0) };
    }
}

// --------------------------------------------------------------- DHCP ------

fn dhcp_socket(iface: &str) -> std::io::Result<UdpSocket> {
    udp_on(iface, 68)
}

/// A broadcast UDP socket on `port`, pinned to one interface. SO_REUSEADDR
/// and binding to the device before the port let one per interface coexist
/// (Ethernet and Wi-Fi each run their DHCP client on port 68).
fn udp_on(iface: &str, port: u16) -> std::io::Result<UdpSocket> {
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
fn exchange(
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
fn new_xid(mac: [u8; 6]) -> u32 {
    let mut b = [0u8; 4];
    unsafe { libc::getrandom(b.as_mut_ptr().cast(), b.len(), 0) };
    u32::from_ne_bytes(b) ^ u32::from_be_bytes([mac[2], mac[3], mac[4], mac[5]])
}

fn hostname() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .unwrap_or_default()
        .trim()
        .to_string()
}

/// INIT: DISCOVER, then REQUEST the offered address (broadcast).
fn acquire(iface: &str, mac: [u8; 6]) -> Result<dhcp::Lease, String> {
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
enum Renewal {
    Extended(dhcp::Lease),
    /// NAK: the address is no longer ours.
    Refused,
    /// No answer: try again later.
    NoAnswer,
}

/// RENEWING (unicast to the lease's server) or REBINDING (broadcast).
fn renew(iface: &str, mac: [u8; 6], lease: &dhcp::Lease, phase: dhcp::Phase) -> Renewal {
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

/// Where the DNS servers go: a folder of its own, so sandboxed apps with
/// the network permission get it (read-only) and nothing else of /run
/// (decision 0037). /etc/resolv.conf links here, on the host and in every
/// app's payload.
pub const RESOLV: &str = "/run/dns/resolv.conf";

fn write_resolv(dns: &[Ipv4Addr]) {
    let text: String = dns.iter().map(|d| format!("nameserver {d}\n")).collect();
    let tmp = "/run/dns/resolv.conf.tmp";
    if std::fs::create_dir_all("/run/dns")
        .and_then(|_| std::fs::write(tmp, text))
        .and_then(|_| std::fs::rename(tmp, RESOLV))
        .is_err()
    {
        log::warn!("cannot write {RESOLV}");
    }
}

fn iface_status(
    name: &str,
    kind: LinkKind,
    state: LinkState,
    lease: Option<&dhcp::Lease>,
) -> Interface {
    let mac = mac_of(name);
    Interface {
        name: name.into(),
        kind,
        mac: mac
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<Vec<_>>()
            .join(":"),
        state,
        ipv4: lease.map(|l| Ipv4Config {
            address: l.address.to_string(),
            prefix_len: l.prefix_len(),
            gateway: l.router.map(|r| r.to_string()),
            dns: l.dns.iter().map(|d| d.to_string()).collect(),
            lease_secs: l.lease_secs,
        }),
    }
}

/// One managed link: DHCP while it is up (cable in, or Wi-Fi associated),
/// nothing while it's down, until it goes away. Fed by the kernel's link
/// events (links.rs) and, for Wi-Fi, by iwd changing networks.
struct Link<'a> {
    name: String,
    kind: LinkKind,
    mac: [u8; 6],
    ctl: Ctl,
    shared: &'a Shared,
    /// IFF_LOWER_UP: carrier, or Wi-Fi associated.
    up: bool,
    /// The lease and when it was granted.
    lease: Option<(dhcp::Lease, Instant)>,
    /// When the link last went down.
    last_down: Option<Instant>,
    /// When to act next (start DHCP, renew, rebind, give up the lease).
    next: Instant,
}

/// What a link event asks of the thread.
enum After {
    Continue,
    /// What was underway (a DHCP exchange) is out of date.
    Restart,
    Exit,
}

impl Link<'_> {
    fn metric(&self) -> u16 {
        route_metric(self.kind)
    }

    fn set(&self, state: LinkState) {
        let lease = self.lease.as_ref().map(|(l, _)| l);
        self.shared
            .lock()
            .unwrap()
            .set_iface(iface_status(&self.name, self.kind, state, lease));
    }

    fn drop_lease(&mut self, why: &str) {
        if let Some((l, _)) = self.lease.take() {
            log::info!("{}: {why}, address {} removed", self.name, l.address);
            if let Some(gw) = l.router {
                self.ctl.del_default_route(&self.name, gw, self.metric());
            }
            let _ = self
                .ctl
                .set_addr(&self.name, Ipv4Addr::UNSPECIFIED, Ipv4Addr::UNSPECIFIED);
            let mut st = self.shared.lock().unwrap();
            st.set_dns(&self.name, self.kind, vec![]);
            st.set_ntp(&self.name, self.kind, vec![]);
        }
    }

    /// Configure the interface for `new`, changing only what differs from
    /// the lease it replaces (address and netmask, route, DNS servers).
    fn apply(&mut self, new: dhcp::Lease) {
        let old = self.lease.take().map(|(l, _)| l);
        let metric = self.metric();
        let addr_changed = old
            .as_ref()
            .is_none_or(|o| o.address != new.address || o.netmask != new.netmask);
        let route_changed = addr_changed || old.as_ref().is_some_and(|o| o.router != new.router);
        if let Some(o) = &old {
            if route_changed {
                if let Some(gw) = o.router {
                    self.ctl.del_default_route(&self.name, gw, metric);
                }
            }
            if addr_changed {
                let _ = self
                    .ctl
                    .set_addr(&self.name, Ipv4Addr::UNSPECIFIED, Ipv4Addr::UNSPECIFIED);
            }
        }
        if addr_changed {
            if let Err(e) = self.ctl.set_addr(&self.name, new.address, new.netmask) {
                log::error!("{}: cannot set address: {e}", self.name);
            }
        }
        if route_changed {
            if let Some(gw) = new.router {
                if let Err(e) = self.ctl.add_default_route(&self.name, gw, metric) {
                    log::error!("{}: cannot add route: {e}", self.name);
                }
            }
        }
        if old.as_ref().is_none_or(|o| o.dns != new.dns) {
            self.shared
                .lock()
                .unwrap()
                .set_dns(&self.name, self.kind, new.dns.clone());
        }
        if old.as_ref().is_none_or(|o| o.ntp != new.ntp) {
            self.shared
                .lock()
                .unwrap()
                .set_ntp(&self.name, self.kind, new.ntp.clone());
        }
        if old.as_ref().is_none_or(|o| !o.same_config(&new)) {
            log::info!(
                "{}: {}/{} via {} (lease {} s from {})",
                self.name,
                new.address,
                new.prefix_len(),
                new.router
                    .map(|r| r.to_string())
                    .unwrap_or_else(|| "-".into()),
                new.lease_secs,
                new.server
            );
        } else {
            log::debug!("{}: lease renewed ({} s)", self.name, new.lease_secs);
        }
        self.next = Instant::now() + new.t1();
        self.lease = Some((new, Instant::now()));
        self.set(LinkState::Connected);
    }

    fn on(&mut self, ev: links::Event) -> After {
        match ev {
            links::Event::Gone => After::Exit,
            links::Event::Rejoin => {
                // Wi-Fi polls iwd every second: a link that went down since
                // already dropped the old network's lease (one held now is
                // from the new network).
                if self
                    .last_down
                    .is_some_and(|t| t.elapsed() < Duration::from_secs(3))
                {
                    return After::Continue;
                }
                if self.lease.is_some() {
                    self.drop_lease("joined another network");
                }
                self.next = Instant::now();
                if self.up {
                    self.set(LinkState::Configuring);
                }
                After::Restart
            }
            links::Event::Flags(f) => {
                // Ethernet is ours to bring up; Wi-Fi's iwd's (it powers
                // the radio off by taking the interface down).
                if self.kind == LinkKind::Ethernet && f & links::IFF_UP == 0 {
                    log::info!("{}: was down, bringing it up", self.name);
                    if let Err(e) = self.ctl.set_up(&self.name) {
                        log::error!("{}: cannot bring up: {e}", self.name);
                    }
                }
                let up = f & links::IFF_LOWER_UP != 0;
                if up == self.up {
                    return After::Continue;
                }
                self.up = up;
                if up {
                    self.next = Instant::now();
                    self.set(LinkState::Configuring);
                } else {
                    self.last_down = Some(Instant::now());
                    self.drop_lease("link down");
                    self.set(LinkState::NoCarrier);
                }
                After::Restart
            }
        }
    }

    /// Events that came while DHCP ran: whether its result still stands.
    fn drain(&mut self, rx: &Receiver<links::Event>) -> After {
        let mut after = After::Continue;
        loop {
            match rx.try_recv() {
                Ok(ev) => match self.on(ev) {
                    After::Exit => return After::Exit,
                    After::Restart => after = After::Restart,
                    After::Continue => {}
                },
                Err(TryRecvError::Empty) => return after,
                Err(TryRecvError::Disconnected) => return After::Exit,
            }
        }
    }

    /// The DHCP step that is due.
    fn act(&mut self, rx: &Receiver<links::Event>) -> After {
        let Some((lease, got)) = self.lease.clone() else {
            self.set(LinkState::Configuring);
            let r = acquire(&self.name, self.mac);
            let after = self.drain(rx);
            if !matches!(after, After::Continue) {
                return after;
            }
            match r {
                Ok(l) => self.apply(l),
                Err(e) => {
                    log::warn!("{}: {e}", self.name);
                    self.set(LinkState::Failed);
                    self.next = Instant::now() + Duration::from_secs(10);
                }
            }
            return After::Continue;
        };
        let phase = lease.phase(got.elapsed());
        match phase {
            dhcp::Phase::Bound => self.next = got + lease.t1(),
            dhcp::Phase::Expired => {
                self.drop_lease("lease expired");
                self.next = Instant::now();
            }
            dhcp::Phase::Renewing | dhcp::Phase::Rebinding => {
                let r = renew(&self.name, self.mac, &lease, phase);
                let after = self.drain(rx);
                if !matches!(after, After::Continue) {
                    return after;
                }
                match r {
                    Renewal::Extended(l) => self.apply(l),
                    Renewal::Refused => {
                        self.drop_lease("the DHCP server refused to extend the lease");
                        self.next = Instant::now();
                    }
                    Renewal::NoAnswer => {
                        // Keep the address until the lease really expires.
                        let wait = lease.retry_in(got.elapsed());
                        log::warn!(
                            "{}: no answer {} the lease; next try in {} s",
                            self.name,
                            if phase == dhcp::Phase::Renewing {
                                "renewing"
                            } else {
                                "rebinding"
                            },
                            wait.as_secs()
                        );
                        self.next = Instant::now() + wait;
                    }
                }
            }
        }
        After::Continue
    }
}

/// Manage one interface until it goes away (`flags`: its flags when it
/// was found).
pub fn manage_link(
    name: String,
    kind: LinkKind,
    flags: u32,
    rx: Receiver<links::Event>,
    shared: Shared,
) {
    let ctl = match Ctl::new() {
        Ok(c) => c,
        Err(e) => return log::error!("{name}: {e}"),
    };
    if flags & links::IFF_UP == 0 {
        if let Err(e) = ctl.set_up(&name) {
            log::error!("{name}: cannot bring up: {e}");
        }
    }
    let mut link = Link {
        mac: mac_of(&name),
        name,
        kind,
        ctl,
        shared: &shared,
        up: flags & links::IFF_LOWER_UP != 0,
        lease: None,
        last_down: None,
        next: Instant::now(),
    };
    link.set(if link.up {
        LinkState::Configuring
    } else {
        LinkState::NoCarrier
    });
    loop {
        let ev = if link.up {
            match rx.recv_timeout(link.next.saturating_duration_since(Instant::now())) {
                Ok(ev) => Some(ev),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => break,
            }
        } else {
            match rx.recv() {
                Ok(ev) => Some(ev),
                Err(_) => break,
            }
        };
        let after = match ev {
            Some(ev) => link.on(ev),
            None => link.act(&rx),
        };
        if matches!(after, After::Exit) {
            break;
        }
    }
    // Gone: its address and route went with it, its DNS servers and
    // status must go too.
    link.drop_lease("gone");
    shared.lock().unwrap().remove_iface(&link.name);
}

/// Read-only view of the host's network (desktop development).
fn observe(shared: Shared) {
    loop {
        let route = std::fs::read_to_string("/proc/net/route").unwrap_or_default();
        let dns: Vec<String> = std::fs::read_to_string("/etc/resolv.conf")
            .unwrap_or_default()
            .lines()
            .filter_map(|l| l.strip_prefix("nameserver ").map(|s| s.trim().to_string()))
            .filter(|s| s.parse::<Ipv4Addr>().is_ok())
            .collect();
        let addrs = ipv4_addrs();
        for (name, kind) in interfaces() {
            let gw = route.lines().skip(1).find_map(|l| {
                let f: Vec<&str> = l.split_whitespace().collect();
                (f.len() > 2 && f[0] == name && f[1] == "00000000")
                    .then(|| u32::from_str_radix(f[2], 16).ok())
                    .flatten()
                    .map(|g| Ipv4Addr::from(u32::from_be(g)).to_string())
            });
            let ipv4 = addrs
                .iter()
                .find(|(n, _, _)| *n == name)
                .map(|(_, a, p)| Ipv4Config {
                    address: a.to_string(),
                    prefix_len: *p,
                    gateway: gw,
                    dns: dns.clone(),
                    lease_secs: 0,
                });
            let state = match (carrier(&name), &ipv4) {
                (_, Some(_)) => LinkState::Connected,
                (true, None) => LinkState::Configuring,
                (false, None) => LinkState::NoCarrier,
            };
            let mut i = iface_status(&name, kind, state, None);
            i.ipv4 = ipv4;
            shared.lock().unwrap().set_iface(i);
        }
        std::thread::sleep(Duration::from_secs(2));
    }
}

fn ipv4_addrs() -> Vec<(String, Ipv4Addr, u8)> {
    let mut out = Vec::new();
    let mut ifap: *mut libc::ifaddrs = std::ptr::null_mut();
    if unsafe { libc::getifaddrs(&mut ifap) } != 0 {
        return out;
    }
    let mut p = ifap;
    while !p.is_null() {
        let ifa = unsafe { &*p };
        if !ifa.ifa_addr.is_null() && unsafe { (*ifa.ifa_addr).sa_family } as i32 == libc::AF_INET {
            let a = unsafe { &*(ifa.ifa_addr as *const libc::sockaddr_in) };
            let m = unsafe { &*(ifa.ifa_netmask as *const libc::sockaddr_in) };
            let name = unsafe { std::ffi::CStr::from_ptr(ifa.ifa_name) }
                .to_string_lossy()
                .into_owned();
            out.push((
                name,
                Ipv4Addr::from(u32::from_be(a.sin_addr.s_addr)),
                u32::from_be(m.sin_addr.s_addr).count_ones() as u8,
            ));
        }
        p = ifa.ifa_next;
    }
    unsafe { libc::freeifaddrs(ifap) };
    out
}

fn main() {
    tvos_ipc::logger::init("netd");
    // QEMU smoke test only: run a WPA2 access point with a DHCP server.
    if let Some(i) = std::env::args().position(|a| a == "--testbed-ap") {
        let iface = std::env::args()
            .nth(i + 1)
            .unwrap_or_else(|| "wlan1".into());
        testbed::run(&iface);
    }
    // The same for the VPN: its server.
    if std::env::args().any(|a| a == "--testbed-vpn") {
        testbed::run_vpn();
    }
    let manage = std::env::args().any(|a| a == "--manage");
    let shared: Shared = Arc::new(Mutex::new(State::default()));

    if manage {
        // Loopback first: local sockets need it.
        if let Ok(ctl) = Ctl::new() {
            let _ = ctl.set_addr("lo", Ipv4Addr::LOCALHOST, Ipv4Addr::new(255, 0, 0, 0));
            let _ = ctl.set_up("lo");
        }
        // Before any link is configured: the kill switch may have to be up.
        vpn::prepare(&shared);
        // Links as the kernel reports them: Ethernet ones, including USB
        // adapters plugged in later, are managed at once; Wi-Fi ones when
        // iwd reports them as stations (wifi.rs). See links.rs.
        {
            let shared = shared.clone();
            std::thread::spawn(move || links::run(shared));
        }
        {
            let shared = shared.clone();
            std::thread::spawn(move || vpn::run(shared));
        }
        {
            let shared = shared.clone();
            std::thread::spawn(move || sntp::run(shared));
        }
        let shared = shared.clone();
        std::thread::spawn(move || wifi::run(shared));
    } else {
        log::info!("observe-only mode (pass --manage to configure interfaces)");
        let shared = shared.clone();
        std::thread::spawn(move || observe(shared));
    }

    let server = match Server::bind("netd") {
        Ok(s) => s,
        Err(e) => {
            log::error!("cannot bind socket: {e}");
            std::process::exit(1);
        }
    };
    server.serve(move |mut c| {
        while let Ok(Some(req)) = c.recv::<NetRequest>() {
            match req {
                NetRequest::Status => {
                    let s = shared.lock().unwrap().status.clone();
                    if c.send(&NetResponse::Status(s)).is_err() {
                        return;
                    }
                }
                NetRequest::WifiScan
                | NetRequest::WifiConnect { .. }
                | NetRequest::WifiDisconnect
                | NetRequest::WifiForget { .. } => {
                    let reply = match wifi::command(&shared, req) {
                        Ok(()) => NetResponse::Ok,
                        Err(message) => NetResponse::Error { message },
                    };
                    if c.send(&reply).is_err() {
                        return;
                    }
                }
                NetRequest::VpnStats => {
                    if c.send(&vpn::stats(&shared)).is_err() {
                        return;
                    }
                }
                NetRequest::VpnImport { .. }
                | NetRequest::VpnEdit { .. }
                | NetRequest::VpnRemove { .. } => {
                    if c.send(&vpn::command(req)).is_err() {
                        return;
                    }
                }
                NetRequest::Subscribe => {
                    let st = shared.lock().unwrap();
                    st.publisher
                        .subscribe(&c, &NetResponse::Status(st.status.clone()));
                }
            }
        }
    });
}
