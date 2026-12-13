//! Which system starts: one backend per boot family (decision 0054).
//!
//! - [`efi`]: amd, intel, nvidia. Two UEFI boot entries; `BootNext` for the
//!   one trial boot, `BootOrder` for the good system.
//! - [`pi`]: the Raspberry Pis. `config.txt` names the good system's folder
//!   (`os_prefix`); the Pi 4 and 5 try the other with the firmware's
//!   tryboot (`tryboot.txt`, one boot). The Pi 3 has no tryboot: it
//!   switches for good, with no automatic rollback.
//! - [`fake`]: records what it is asked, for tests.

pub mod efi;
#[cfg(test)]
pub mod fake;
pub mod pi;

use crate::slot::Slot;
use std::io::Write;
use std::path::{Path, PathBuf};

/// How the box restarts into a trial.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reboot {
    Plain,
    /// `reboot(2)` with `0 tryboot` (init's `RebootTryboot`).
    Tryboot,
}

pub trait BootControl: Send {
    fn name(&self) -> &'static str;
    /// The running system.
    fn current(&self) -> Slot;
    /// Put the kernel layer (a kernel, or a tar of a Pi's boot files) where
    /// `slot` boots it from. Never the running slot's.
    fn install_kernel(&mut self, slot: Slot, layer: &[u8]) -> Result<(), String>;
    /// Start `slot` at the next boot only (where there is a trial).
    fn try_next_boot(&mut self, slot: Slot) -> Result<(), String>;
    /// Make `slot` the one that starts from now on.
    fn mark_good(&mut self, slot: Slot) -> Result<(), String>;
    fn reboot(&self) -> Reboot {
        Reboot::Plain
    }
    /// Whether a trial that fails comes back to the good system by itself.
    fn rolls_back(&self) -> bool {
        true
    }
    /// The media type of the kernel layer this board takes.
    fn kernel_media_type(&self) -> &'static str;
    /// At start: anything to put right (missing boot entries).
    fn startup(&mut self) {}
}

pub const KERNEL: &str = "application/vnd.matte.system.kernel";
pub const KERNEL_TAR: &str = "application/vnd.matte.system.kernel.tar";

/// A FAT boot partition: mounted only while it is written to, or a plain
/// directory in tests.
#[derive(Debug, Clone)]
pub enum BootFs {
    Device { dev: PathBuf, at: PathBuf },
    #[cfg_attr(not(test), allow(dead_code))]
    Dir(PathBuf),
}

/// The boot partition, open for writing; unmounted (after a sync) when
/// dropped.
pub struct Open {
    dir: PathBuf,
    mounted: bool,
}

impl Open {
    pub fn path(&self) -> &Path {
        &self.dir
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        unsafe { libc::sync() };
        if self.mounted {
            if let Ok(c) = std::ffi::CString::new(self.dir.as_os_str().as_encoded_bytes()) {
                if unsafe { libc::umount2(c.as_ptr(), 0) } != 0 {
                    log::warn!(
                        "umount {}: {}",
                        self.dir.display(),
                        std::io::Error::last_os_error()
                    );
                }
            }
        }
    }
}

impl BootFs {
    pub fn open(&self) -> Result<Open, String> {
        match self {
            BootFs::Dir(d) => Ok(Open {
                dir: d.clone(),
                mounted: false,
            }),
            BootFs::Device { dev, at } => {
                std::fs::create_dir_all(at).map_err(|e| format!("{}: {e}", at.display()))?;
                let c = |p: &Path| {
                    std::ffi::CString::new(p.as_os_str().as_encoded_bytes())
                        .map_err(|e| e.to_string())
                };
                let (d, a) = (c(dev)?, c(at)?);
                let r = unsafe {
                    libc::mount(
                        d.as_ptr(),
                        a.as_ptr(),
                        c"vfat".as_ptr(),
                        libc::MS_NOSUID | libc::MS_NODEV | libc::MS_NOEXEC,
                        std::ptr::null(),
                    )
                };
                if r != 0 {
                    return Err(format!(
                        "mount {} on {}: {}",
                        dev.display(),
                        at.display(),
                        std::io::Error::last_os_error()
                    ));
                }
                Ok(Open {
                    dir: at.clone(),
                    mounted: true,
                })
            }
        }
    }
}

/// Replace `path` with `bytes`: a temporary file, synced, renamed, the
/// folder synced. On FAT a rename is not truly atomic; callers that can't
/// afford a torn file keep the previous one too.
pub fn write_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let e = |x: std::io::Error| format!("{}: {x}", path.display());
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d).map_err(e)?;
    }
    let tmp = path.with_extension("tmp");
    let mut f = std::fs::File::create(&tmp).map_err(e)?;
    f.write_all(bytes).map_err(e)?;
    f.sync_all().map_err(e)?;
    drop(f);
    std::fs::rename(&tmp, path).map_err(e)?;
    if let Some(d) = path.parent() {
        if let Ok(d) = std::fs::File::open(d) {
            let _ = d.sync_all();
        }
    }
    Ok(())
}

/// The backend for this board, booted from this command line, on this
/// disk. `None` when the box can't update itself (QEMU's `-kernel` board,
/// a system booted without `matte.slot`).
pub fn detect(board: &str, cmdline: &str) -> Result<Box<dyn BootControl>, String> {
    let current = crate::slot::from_cmdline(cmdline)
        .ok_or("the kernel command line names no slot (matte.slot)")?;
    let place = matte_disk::blockdev::root_place()
        .ok_or("the system is not on a partition: no second system to update")?;
    let boot_dev = matte_disk::blockdev::partition(&place.disk, 1)
        .ok_or_else(|| format!("{}: no boot partition", place.disk))?;
    let run = matte_ipc::run_dir();
    match board {
        "intel" | "amd" | "nvidia" => Ok(Box::new(efi::Efi::new(
            current,
            crate::slot::slot_words(cmdline),
            "/sys/firmware/efi/efivars".into(),
            BootFs::Device {
                dev: boot_dev,
                at: run.join("esp"),
            },
            efi::EspPlace::read(&place.disk)?,
        ))),
        "rpi3" | "rpi4" | "rpi5" => Ok(Box::new(pi::Pi::new(
            current,
            board != "rpi3",
            BootFs::Device {
                dev: boot_dev,
                at: run.join("boot"),
            },
            pi::mbr_signature(&place.disk),
        ))),
        other => Err(format!("{other}: no boot control for this board")),
    }
}

/// The block device of `slot` on the disk the system runs from, checked
/// against its GPT name where there is one.
pub fn slot_device(slot: Slot) -> Result<PathBuf, String> {
    let place = matte_disk::blockdev::root_place().ok_or("the system is not on a partition")?;
    let dev = matte_disk::blockdev::partition(&place.disk, slot.partition())
        .ok_or_else(|| format!("{}: no partition {}", place.disk, slot.partition()))?;
    let disk = matte_disk::blockdev::dev(&place.disk);
    let mut f = std::fs::File::open(&disk).map_err(|e| format!("{}: {e}", disk.display()))?;
    let sector = matte_disk::blockdev::sector_size(&f);
    let table = matte_disk::Table::read(&mut f, sector).map_err(|e| format!("{}: {e}", disk.display()))?;
    if let matte_disk::Table::Gpt(_) = table {
        let part = table
            .partitions()
            .into_iter()
            .find(|p| p.number == slot.partition())
            .ok_or("no such partition")?;
        if part.name != slot.label() {
            return Err(format!(
                "partition {} is {:?}, not {}: an older disk layout (reflash it)",
                slot.partition(),
                part.name,
                slot.label()
            ));
        }
    }
    Ok(dev)
}
