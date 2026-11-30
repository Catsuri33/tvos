//! tvos-netd: network links.
//!
//! Policy (all of it is here):
//! - Ethernet interfaces are brought up and configured with DHCPv4 when a
//!   cable is present. Address removed when the cable goes away.
//! - Wi-Fi: iwd associates (see wifi.rs); once the link is up netd
//!   configures it with DHCPv4 exactly like Ethernet.
//! - With both up, Ethernet wins: its default route has the lower metric
//!   (100 vs 600) and its DNS servers are the ones written.
//! - DNS servers from DHCP are written to /run/resolv.conf (the read-only
//!   root links /etc/resolv.conf there).
//!
//! Only with `--manage` does netd change anything. Without it (desktop
//! development) it observes the host's interfaces read-only.

mod dhcp;
mod testbed;
mod wifi;

use std::net::{Ipv4Addr, SocketAddrV4, UdpSocket};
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
    /// to /run/resolv.conf.
    dns: Vec<(String, LinkKind, Vec<Ipv4Addr>)>,
}

impl State {
    fn set_dns(&mut self, name: &str, kind: LinkKind, servers: Vec<Ipv4Addr>) {
        self.dns.retain(|(n, _, _)| n != name);
        if !servers.is_empty() {
            self.dns.push((name.to_string(), kind, servers));
        }
        // Ethernet first, then Wi-Fi.
        let preferred = self
            .dns
            .iter()
            .find(|d| d.1 == LinkKind::Ethernet)
            .or_else(|| self.dns.first())
            .map(|d| d.2.clone())
            .unwrap_or_default();
        write_resolv(&preferred);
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
        match self.status.interfaces.iter_mut().find(|i| i.name == iface.name) {
            Some(i) if *i == iface => return,
            Some(i) => *i = iface,
            None => {
                self.status.interfaces.push(iface);
                self.status.interfaces.sort_by(|a, b| a.name.cmp(&b.name));
            }
        }
        self.notify();
    }

    /// A Wi-Fi connection failed: shown with the next status.
    pub fn set_wifi_error(&mut self, e: WifiError) {
        self.wifi_error = Some(e);
        let wifi = self.status.wifi.clone();
        self.set_wifi(wifi);
    }

    fn notify(&mut self) {
        self.publisher.publish(&NetResponse::Status(self.status.clone()));
    }
}

fn sysfs(iface: &str, file: &str) -> Option<String> {
    std::fs::read_to_string(format!("/sys/class/net/{iface}/{file}")).ok().map(|s| s.trim().to_string())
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
            sin_addr: libc::in_addr { s_addr: u32::from(ip).to_be() },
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

    fn default_route(&self, req: libc::c_ulong, name: &str, gw: Ipv4Addr, metric: u16) -> std::io::Result<()> {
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
    let opt = |level, name, val: *const libc::c_void, len| unsafe { libc::setsockopt(fd, level, name, val, len) };
    let int = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
    if opt(libc::SOL_SOCKET, libc::SO_REUSEADDR, &one as *const _ as *const _, int) < 0
        || opt(libc::SOL_SOCKET, libc::SO_BROADCAST, &one as *const _ as *const _, int) < 0
        || opt(libc::SOL_SOCKET, libc::SO_BINDTODEVICE, name.as_ptr() as *const _, name.as_bytes_with_nul().len() as libc::socklen_t) < 0
    {
        return Err(std::io::Error::last_os_error());
    }
    let mut addr: libc::sockaddr_in = unsafe { std::mem::zeroed() };
    addr.sin_family = libc::AF_INET as u16;
    addr.sin_port = port.to_be();
    if unsafe { libc::bind(fd, &addr as *const _ as *const libc::sockaddr, std::mem::size_of::<libc::sockaddr_in>() as u32) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(sock)
}

fn exchange(sock: &UdpSocket, msg: &[u8], xid: u32, mac: [u8; 6], want: u8) -> Option<dhcp::Reply> {
    let dest = SocketAddrV4::new(Ipv4Addr::BROADCAST, 67);
    for attempt in 0..4u32 {
        let _ = sock.send_to(msg, dest);
        let deadline = Instant::now() + Duration::from_secs(2 << attempt.min(2));
        let mut buf = [0u8; 1500];
        while let Some(left) = deadline.checked_duration_since(Instant::now()) {
            let _ = sock.set_read_timeout(Some(left.max(Duration::from_millis(10))));
            let Ok((n, _)) = sock.recv_from(&mut buf) else { break };
            if let Some(r) = dhcp::parse(&buf[..n], mac) {
                if r.xid == xid && (r.kind == want || r.kind == dhcp::NAK) {
                    return Some(r);
                }
            }
        }
    }
    None
}

fn acquire(iface: &str, mac: [u8; 6]) -> Result<dhcp::Lease, String> {
    let sock = dhcp_socket(iface).map_err(|e| format!("socket: {e}"))?;
    // A fresh random transaction id: a late reply to an earlier exchange
    // must not match this one.
    let mut b = [0u8; 4];
    unsafe { libc::getrandom(b.as_mut_ptr().cast(), b.len(), 0) };
    let xid = u32::from_ne_bytes(b) ^ u32::from_be_bytes([mac[2], mac[3], mac[4], mac[5]]);
    let host = std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default();
    let host = host.trim();
    let offer = exchange(&sock, &dhcp::build(dhcp::DISCOVER, xid, mac, None, None, host), xid, mac, dhcp::OFFER)
        .ok_or("no DHCP offer")?;
    let server = offer.server.ok_or("offer without server id")?;
    let ack = exchange(
        &sock,
        &dhcp::build(dhcp::REQUEST, xid, mac, Some(offer.yiaddr), Some(server), host),
        xid,
        mac,
        dhcp::ACK,
    )
    .ok_or("no DHCP ack")?;
    if ack.kind == dhcp::NAK {
        return Err("DHCP server refused the address".into());
    }
    Ok(dhcp::Lease {
        address: ack.yiaddr,
        netmask: ack.netmask.unwrap_or(Ipv4Addr::new(255, 255, 255, 0)),
        router: ack.router,
        dns: ack.dns,
        server,
        lease_secs: ack.lease_secs.unwrap_or(3600),
    })
}

fn write_resolv(dns: &[Ipv4Addr]) {
    let text: String = dns.iter().map(|d| format!("nameserver {d}\n")).collect();
    let tmp = "/run/resolv.conf.tmp";
    if std::fs::write(tmp, text).and_then(|_| std::fs::rename(tmp, "/run/resolv.conf")).is_err() {
        log::warn!("cannot write /run/resolv.conf");
    }
}

fn iface_status(name: &str, kind: LinkKind, state: LinkState, lease: Option<&dhcp::Lease>) -> Interface {
    let mac = mac_of(name);
    Interface {
        name: name.into(),
        kind,
        mac: mac.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(":"),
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

/// Manage one interface forever: DHCP while the link is up (cable in, or
/// Wi-Fi associated), nothing while it's down.
pub fn manage_link(name: String, kind: LinkKind, shared: Shared) {
    let ctl = match Ctl::new() {
        Ok(c) => c,
        Err(e) => return log::error!("{name}: {e}"),
    };
    if let Err(e) = ctl.set_up(&name) {
        log::error!("{name}: cannot bring up: {e}");
    }
    let mac = mac_of(&name);
    let set = |state, lease: Option<&dhcp::Lease>| {
        shared.lock().unwrap().set_iface(iface_status(&name, kind, state, lease));
    };
    let metric = route_metric(kind);
    let drop_lease = |l: &dhcp::Lease| {
        if let Some(gw) = l.router {
            ctl.del_default_route(&name, gw, metric);
        }
        let _ = ctl.set_addr(&name, Ipv4Addr::UNSPECIFIED, Ipv4Addr::UNSPECIFIED);
        shared.lock().unwrap().set_dns(&name, kind, vec![]);
    };
    let mut lease: Option<(dhcp::Lease, Instant)> = None;
    let mut retry_at = Instant::now();
    loop {
        if !carrier(&name) {
            if let Some((l, _)) = lease.take() {
                log::info!("{name}: link down, address removed");
                drop_lease(&l);
            }
            set(LinkState::NoCarrier, None);
            std::thread::sleep(Duration::from_secs(1));
            continue;
        }
        let renew_due = lease.as_ref().is_some_and(|(l, t)| t.elapsed() >= Duration::from_secs(l.lease_secs as u64 / 2));
        if (lease.is_none() && Instant::now() >= retry_at) || renew_due {
            if lease.is_none() {
                set(LinkState::Configuring, None);
            }
            match acquire(&name, mac) {
                Ok(l) => {
                    let changed = lease.as_ref().map(|(old, _)| old.address != l.address).unwrap_or(true);
                    if changed {
                        if let Some((old, _)) = &lease {
                            drop_lease(old);
                        }
                        if let Err(e) = ctl.set_addr(&name, l.address, l.netmask) {
                            log::error!("{name}: cannot set address: {e}");
                        }
                        if let Some(gw) = l.router {
                            if let Err(e) = ctl.add_default_route(&name, gw, metric) {
                                log::error!("{name}: cannot add route: {e}");
                            }
                        }
                        shared.lock().unwrap().set_dns(&name, kind, l.dns.clone());
                        log::info!(
                            "{name}: {}/{} via {} (lease {} s from {})",
                            l.address,
                            l.prefix_len(),
                            l.router.map(|r| r.to_string()).unwrap_or_else(|| "-".into()),
                            l.lease_secs,
                            l.server
                        );
                    }
                    set(LinkState::Connected, Some(&l));
                    lease = Some((l, Instant::now()));
                }
                Err(e) => {
                    log::warn!("{name}: {e}");
                    match &lease {
                        // Keep the address until the lease really expires.
                        Some((l, t)) if t.elapsed() < Duration::from_secs(l.lease_secs as u64) => {}
                        _ => {
                            if let Some((old, _)) = lease.take() {
                                drop_lease(&old);
                            }
                            set(LinkState::Failed, None);
                            retry_at = Instant::now() + Duration::from_secs(10);
                        }
                    }
                }
            }
        }
        std::thread::sleep(Duration::from_secs(1));
    }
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
            let ipv4 = addrs.iter().find(|(n, _, _)| *n == name).map(|(_, a, p)| Ipv4Config {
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
            let name = unsafe { std::ffi::CStr::from_ptr(ifa.ifa_name) }.to_string_lossy().into_owned();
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
        let iface = std::env::args().nth(i + 1).unwrap_or_else(|| "wlan1".into());
        testbed::run(&iface);
    }
    let manage = std::env::args().any(|a| a == "--manage");
    let shared: Shared = Arc::new(Mutex::new(State::default()));

    if manage {
        // Loopback first: local sockets need it.
        if let Ok(ctl) = Ctl::new() {
            let _ = ctl.set_addr("lo", Ipv4Addr::LOCALHOST, Ipv4Addr::new(255, 0, 0, 0));
            let _ = ctl.set_up("lo");
        }
        if interfaces().is_empty() {
            log::warn!("no supported network interfaces");
        }
        // Ethernet links, including USB adapters plugged in later: looked
        // for every 5 s. Wi-Fi interfaces are taken on when iwd reports them
        // as stations (wifi.rs): an interface iwd runs as an access point
        // must not get a DHCP client.
        {
            let shared = shared.clone();
            std::thread::spawn(move || {
                let mut managed = std::collections::HashSet::new();
                loop {
                    for (name, kind) in interfaces() {
                        if kind == LinkKind::Ethernet && managed.insert(name.clone()) {
                            let shared = shared.clone();
                            std::thread::spawn(move || manage_link(name, kind, shared));
                        }
                    }
                    std::thread::sleep(Duration::from_secs(5));
                }
            });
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
                NetRequest::Subscribe => {
                    let st = shared.lock().unwrap();
                    st.publisher.subscribe(&c, &NetResponse::Status(st.status.clone()));
                }
            }
        }
    });
}
