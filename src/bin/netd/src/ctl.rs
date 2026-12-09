//! Interface ioctls: addresses, routes, flags.

use super::*;

pub(super) struct Ctl(i32);

impl Ctl {
    pub(super) fn new() -> std::io::Result<Self> {
        let fd = unsafe { libc::socket(libc::AF_INET, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC, 0) };
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(Self(fd))
    }

    pub(super) fn ifreq(name: &str) -> libc::ifreq {
        let mut r: libc::ifreq = unsafe { std::mem::zeroed() };
        for (d, s) in r.ifr_name.iter_mut().zip(name.bytes().take(15)) {
            *d = s as libc::c_char;
        }
        r
    }

    pub(super) fn ioctl(&self, req: libc::c_ulong, arg: *mut libc::c_void) -> std::io::Result<()> {
        if unsafe { libc::ioctl(self.0, req as _, arg) } < 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    }

    pub(super) fn sockaddr(ip: Ipv4Addr) -> libc::sockaddr {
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

    pub(super) fn set_up(&self, name: &str) -> std::io::Result<()> {
        let mut r = Self::ifreq(name);
        self.ioctl(libc::SIOCGIFFLAGS, &mut r as *mut _ as *mut _)?;
        unsafe { r.ifr_ifru.ifru_flags |= (libc::IFF_UP | libc::IFF_RUNNING) as libc::c_short };
        self.ioctl(libc::SIOCSIFFLAGS, &mut r as *mut _ as *mut _)
    }

    pub(super) fn set_addr(&self, name: &str, ip: Ipv4Addr, mask: Ipv4Addr) -> std::io::Result<()> {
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

    pub(super) fn default_route(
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

    pub(super) fn add_default_route(
        &self,
        name: &str,
        gw: Ipv4Addr,
        metric: u16,
    ) -> std::io::Result<()> {
        match self.default_route(libc::SIOCADDRT, name, gw, metric) {
            Err(e) if e.raw_os_error() == Some(libc::EEXIST) => Ok(()),
            r => r,
        }
    }

    /// Remove the route a lost lease left behind (Wi-Fi keeps the interface
    /// up between networks, so the kernel won't drop it by itself).
    pub(super) fn del_default_route(&self, name: &str, gw: Ipv4Addr, metric: u16) {
        let _ = self.default_route(libc::SIOCDELRT, name, gw, metric);
    }
}

impl Drop for Ctl {
    fn drop(&mut self) {
        unsafe { libc::close(self.0) };
    }
}
