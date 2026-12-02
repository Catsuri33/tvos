//! tvos-cecd: HDMI-CEC through the kernel's /dev/cec* interface.
//!
//! We claim one Playback logical address and run in follower mode. The kernel
//! answers the core housekeeping messages (physical address, CEC version,
//! vendor ID, OSD name). Everything else that we react to is listed in
//! `handle_message`; any other message is ignored. We never switch the TV's
//! input or power on our own: only when the shell asks (One Touch Play,
//! Standby, volume keys).
//!
//! PCs have no CEC on their HDMI ports; a Pulse-Eight USB adapter adds it.
//! It is a USB serial device: `attach_pulse8` hands its tty to the kernel's
//! pulse8-cec driver (what inputattach does elsewhere), which then creates
//! /dev/cec*.

mod msg;
mod tx;

use msg::*;
use std::fs::{File, OpenOptions};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tvos_ipc::*;
use tvos_policy::Keymap;

const CEC_ADAP_G_CAPS: libc::c_ulong = 0xc04c6100;
const CEC_ADAP_G_PHYS_ADDR: libc::c_ulong = 0x80026101;
const CEC_ADAP_G_LOG_ADDRS: libc::c_ulong = 0x805c6103;
const CEC_ADAP_S_LOG_ADDRS: libc::c_ulong = 0xc05c6104;
const CEC_TRANSMIT: libc::c_ulong = 0xc0386105;
const CEC_RECEIVE: libc::c_ulong = 0xc0386106;
const CEC_S_MODE: libc::c_ulong = 0x40046109;
const CEC_MODE_INITIATOR: u32 = 1;
const CEC_MODE_FOLLOWER: u32 = 0x10;

#[repr(C)]
struct CecCaps {
    driver: [u8; 32],
    name: [u8; 32],
    available_log_addrs: u32,
    capabilities: u32,
    version: u32,
}

#[repr(C)]
struct CecLogAddrs {
    log_addr: [u8; 4],
    log_addr_mask: u16,
    cec_version: u8,
    num_log_addrs: u8,
    vendor_id: u32,
    flags: u32,
    osd_name: [u8; 15],
    primary_device_type: [u8; 4],
    log_addr_type: [u8; 4],
    all_device_types: [u8; 4],
    features: [[u8; 12]; 4],
    _pad: u8,
}

#[repr(C)]
#[derive(Default)]
struct CecMsg {
    tx_ts: u64,
    rx_ts: u64,
    len: u32,
    timeout: u32,
    sequence: u32,
    flags: u32,
    msg: [u8; 16],
    reply: u8,
    rx_status: u8,
    tx_status: u8,
    tx_arb_lost_cnt: u8,
    tx_nack_cnt: u8,
    tx_low_drive_cnt: u8,
    tx_error_cnt: u8,
    _pad: u8,
}

const _: () = assert!(std::mem::size_of::<CecCaps>() == 76);
const _: () = assert!(std::mem::size_of::<CecLogAddrs>() == 92);
const _: () = assert!(std::mem::size_of::<CecMsg>() == 56);

struct Adapter {
    file: File,
    name: String,
    logical: Option<u8>,
}

impl Adapter {
    fn ioctl<T>(&self, req: libc::c_ulong, arg: &mut T) -> std::io::Result<()> {
        if unsafe { libc::ioctl(self.file.as_raw_fd(), req as _, arg as *mut T) } < 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    }

    fn open(path: &str) -> std::io::Result<Self> {
        let file = OpenOptions::new().read(true).write(true).open(path)?;
        let mut a = Self { file, name: String::new(), logical: None };
        let mut caps: CecCaps = unsafe { std::mem::zeroed() };
        a.ioctl(CEC_ADAP_G_CAPS, &mut caps)?;
        let cstr = |b: &[u8]| String::from_utf8_lossy(&b[..b.iter().position(|&c| c == 0).unwrap_or(b.len())]).into_owned();
        a.name = format!("{} ({})", cstr(&caps.name), cstr(&caps.driver));
        let mut mode = CEC_MODE_INITIATOR | CEC_MODE_FOLLOWER;
        a.ioctl(CEC_S_MODE, &mut mode)?;
        Ok(a)
    }

    fn claim_playback(&mut self) -> std::io::Result<()> {
        let mut la: CecLogAddrs = unsafe { std::mem::zeroed() };
        la.cec_version = 6; // CEC 2.0
        la.num_log_addrs = 1;
        la.vendor_id = 0xffffff; // none
        la.osd_name[..5].copy_from_slice(b"TV OS");
        la.primary_device_type[0] = 4; // playback
        la.log_addr_type[0] = 3; // playback
        la.all_device_types[0] = 0x10; // playback
        self.ioctl(CEC_ADAP_S_LOG_ADDRS, &mut la)?;
        let mut got: CecLogAddrs = unsafe { std::mem::zeroed() };
        self.ioctl(CEC_ADAP_G_LOG_ADDRS, &mut got)?;
        self.logical = (got.num_log_addrs > 0 && got.log_addr[0] != 0xff).then_some(got.log_addr[0]);
        Ok(())
    }

    fn physical_address(&self) -> Option<u16> {
        let mut pa: u16 = 0xffff;
        self.ioctl(CEC_ADAP_G_PHYS_ADDR, &mut pa).ok()?;
        (pa != 0xffff).then_some(pa)
    }

    fn transmit(&self, bytes: &[u8]) -> std::io::Result<()> {
        let mut m = CecMsg { len: bytes.len() as u32, timeout: 1000, ..Default::default() };
        m.msg[..bytes.len()].copy_from_slice(bytes);
        self.ioctl(CEC_TRANSMIT, &mut m)?;
        // tx_status bit 0 = OK
        if m.tx_status & 1 == 0 {
            return Err(std::io::Error::other(format!("transmit failed (status {:#x})", m.tx_status)));
        }
        Ok(())
    }

    /// The next message; blocks until there is one (timeout 0: none).
    fn receive(&self) -> std::io::Result<Vec<u8>> {
        let mut m = CecMsg { timeout: 0, ..Default::default() };
        self.ioctl(CEC_RECEIVE, &mut m)?;
        Ok(m.msg[..(m.len as usize).min(16)].to_vec())
    }
}

fn find_adapter() -> Option<String> {
    let mut v: Vec<String> = std::fs::read_dir("/dev")
        .ok()?
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("cec"))
        .map(|n| format!("/dev/{n}"))
        .collect();
    v.sort();
    v.into_iter().next()
}

/// Pulse-Eight USB-CEC adapter: a USB serial device (2548:1002).
const PULSE8: (&str, &str) = ("2548", "1002");
/// The serio line discipline (N_MOUSE, which serport registers).
const N_SERIO: libc::c_int = 2;
/// _IOW('q', 0x01, unsigned long) and the serio type of the pulse8-cec driver.
const SPIOCSTYPE: libc::c_ulong = 0x4008_7101;
const SERIO_PULSE8_CEC: libc::c_ulong = 0x40;

/// ttyACM devices that are Pulse-Eight adapters.
fn pulse8_ttys() -> Vec<String> {
    let read = |p: &Path, f: &str| std::fs::read_to_string(p.join(f)).ok().map(|s| s.trim().to_string());
    let mut v: Vec<String> = std::fs::read_dir("/sys/class/tty")
        .map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with("ttyACM")).collect())
        .unwrap_or_default();
    v.retain(|n| {
        // device: the USB interface; its parent: the USB device.
        let usb = Path::new("/sys/class/tty").join(n).join("device/..");
        (read(&usb, "idVendor"), read(&usb, "idProduct")) == (Some(PULSE8.0.into()), Some(PULSE8.1.into()))
    });
    v.sort();
    v
}

/// Hand a Pulse-Eight's tty to the kernel's pulse8-cec driver: raw 9600
/// 8N1, serio line discipline, serio type. The driver stays bound while
/// the returned file is open.
fn attach_pulse8(tty: &str) -> std::io::Result<File> {
    let f = OpenOptions::new().read(true).write(true).custom_flags(libc::O_NOCTTY).open(format!("/dev/{tty}"))?;
    let fd = f.as_raw_fd();
    let check = |r: libc::c_int| if r < 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) };
    unsafe {
        let mut t: libc::termios = std::mem::zeroed();
        check(libc::tcgetattr(fd, &mut t))?;
        libc::cfmakeraw(&mut t);
        t.c_cflag |= libc::CS8 | libc::CREAD | libc::CLOCAL;
        check(libc::cfsetspeed(&mut t, libc::B9600))?;
        check(libc::tcsetattr(fd, libc::TCSANOW, &t))?;
        check(libc::ioctl(fd, libc::TIOCSETD, &N_SERIO))?;
        check(libc::ioctl(fd, SPIOCSTYPE as _, &SERIO_PULSE8_CEC))?;
    }
    Ok(f)
}

struct Shared {
    /// Shared with the transmit thread, which sends without the lock (a
    /// frame can take a second).
    adapter: Option<Arc<Adapter>>,
    tv_power_on: Option<bool>,
}

fn status(s: &Shared) -> CecStatus {
    let a = s.adapter.as_ref();
    CecStatus {
        adapter: a.map(|a| a.name.clone()),
        physical_address: a.and_then(|a| a.physical_address()).map(format_pa),
        logical_address: a.and_then(|a| a.logical),
        tv_power_on: s.tv_power_on,
    }
}

/// Remote keys go to the shell over one connection, opened again if the
/// shell restarted.
#[derive(Default)]
struct ToShell(Option<Connection>);

impl ToShell {
    fn send(&mut self, action: Action) {
        let msg = ShellMessage::Action { action };
        if let Some(c) = &mut self.0 {
            if c.send(&msg).is_ok() {
                return;
            }
        }
        match Connection::connect("shell") {
            Ok(mut c) => {
                let _ = c.send(&msg);
                self.0 = Some(c);
            }
            Err(e) => {
                log::warn!("cannot reach shell: {e}");
                self.0 = None;
            }
        }
    }
}

/// React to one received message. Returns replies to transmit (queued
/// with everything else, see `tx`).
fn handle_message(m: &[u8], me: u8, keymap: &Keymap, shell: &mut ToShell, shared: &Mutex<Shared>) -> Vec<Vec<u8>> {
    let Some(parsed) = parse(m) else { return vec![] };
    match parsed {
        Message::UserControlPressed { operand, .. } => {
            match keymap.lookup(&format!("{operand:02x}")) {
                Some(action) => shell.send(action),
                None => log::debug!("ignored remote key {operand:#04x}"),
            }
            vec![]
        }
        Message::GiveDevicePowerStatus { from } => vec![report_power_status(me, from, true)],
        Message::MenuRequest { from, .. } => vec![menu_status(me, from, true)],
        Message::ReportPowerStatus { from: 0, on } => {
            shared.lock().unwrap().tv_power_on = Some(on);
            vec![]
        }
        Message::RequestActiveSource => vec![], // we never claim active source unasked
        Message::Other { opcode, from } => {
            log::debug!("ignored opcode {opcode:#04x} from {from}");
            vec![]
        }
        _ => vec![],
    }
}

fn main() {
    tvos_ipc::logger::init("cecd");
    let keymap = match Keymap::load("cec") {
        Ok(k) => k,
        Err(e) => {
            log::error!("{e}");
            std::process::exit(1);
        }
    };
    let shared = Arc::new(Mutex::new(Shared { adapter: None, tv_power_on: None }));
    let queue = Arc::new(tx::Queue::default());

    // Transmit thread: every frame we send, one request after the other.
    {
        let shared = shared.clone();
        let queue = queue.clone();
        std::thread::Builder::new()
            .name("cec-tx".into())
            .spawn(move || {
                tx::run(&queue, |what| {
                    let adapter = shared.lock().unwrap().adapter.clone();
                    let Some(a) = adapter else {
                        return CecResponse::Error { message: "No HDMI-CEC adapter".into() };
                    };
                    let frames = match tx::frames(what, a.logical.unwrap_or(4), a.physical_address()) {
                        Ok(f) => f,
                        Err(message) => return CecResponse::Error { message },
                    };
                    match frames.iter().try_for_each(|f| a.transmit(f)) {
                        Ok(()) => CecResponse::Ok,
                        Err(e) => CecResponse::Error { message: format!("CEC: {e}") },
                    }
                })
            })
            .expect("spawn the transmit thread");
    }

    // Adapter thread: open, claim an address, read messages.
    {
        let shared = shared.clone();
        let queue = queue.clone();
        let mut shell = ToShell::default();
        // Pulse-Eight ttys handed to the kernel (closed once they're gone).
        let mut attached: Vec<(String, File)> = Vec::new();
        std::thread::spawn(move || loop {
            let ttys = pulse8_ttys();
            attached.retain(|(t, _)| ttys.contains(t));
            for tty in ttys {
                if !attached.iter().any(|(t, _)| *t == tty) {
                    match attach_pulse8(&tty) {
                        Ok(f) => {
                            log::info!("{tty}: Pulse-Eight USB-CEC adapter attached");
                            attached.push((tty, f));
                        }
                        Err(e) => log::warn!("{tty}: can't attach the Pulse-Eight adapter: {e}"),
                    }
                }
            }
            let Some(path) = find_adapter() else {
                std::thread::sleep(Duration::from_secs(5));
                continue;
            };
            let mut a = match Adapter::open(&path) {
                Ok(a) => a,
                Err(e) => {
                    log::warn!("{path}: {e}");
                    std::thread::sleep(Duration::from_secs(5));
                    continue;
                }
            };
            if let Err(e) = a.claim_playback() {
                log::warn!("{path}: cannot claim a logical address: {e}");
            }
            log::info!("{path}: {} logical address {:?}", a.name, a.logical);
            let rx = match a.file.try_clone() {
                Ok(f) => Adapter { file: f, name: a.name.clone(), logical: a.logical },
                Err(_) => continue,
            };
            shared.lock().unwrap().adapter = Some(Arc::new(a));
            loop {
                match rx.receive() {
                    Ok(m) => {
                        let me = rx.logical.unwrap_or(4);
                        for reply in handle_message(&m, me, &keymap, &mut shell, &shared) {
                            queue.push(tx::What::Reply(reply), None);
                        }
                    }
                    Err(e) if e.raw_os_error() == Some(libc::ETIMEDOUT) => {}
                    Err(e) => {
                        log::warn!("receive: {e}");
                        shared.lock().unwrap().adapter = None;
                        break;
                    }
                }
            }
        });
    }

    let server = match Server::bind("cecd") {
        Ok(s) => s,
        Err(e) => {
            log::error!("cannot bind socket: {e}");
            std::process::exit(1);
        }
    };
    server.serve(move |mut c| {
        while let Ok(Some(req)) = c.recv::<CecRequest>() {
            let what = match req {
                CecRequest::Status => {
                    let st = status(&shared.lock().unwrap());
                    if c.send(&CecResponse::Status(st)).is_err() {
                        return;
                    }
                    continue;
                }
                CecRequest::ActiveSource => tx::What::ActiveSource,
                CecRequest::Standby => tx::What::Standby,
                CecRequest::Volume { up } => tx::What::Volume { up },
                CecRequest::Mute => tx::What::Mute,
            };
            // Sent by the transmit thread, after what was asked before.
            let (done, outcome) = std::sync::mpsc::channel();
            queue.push(what, Some(done));
            let resp = outcome.recv().unwrap_or(CecResponse::Error { message: "CEC: not sent".into() });
            if c.send(&resp).is_err() {
                return;
            }
        }
    });
}
