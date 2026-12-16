//! The Xbox Wireless Adapter (decision 0063): its firmware, downloaded when
//! the viewer asks, and pairing.
//!
//! The kernel's driver (xonedo, built in) asks for
//! `xone_dongle_<product>.bin` when the adapter is plugged in, a few times
//! over some seconds, then gives up. The firmware may not be shipped, so
//! the image has none: devd downloads Microsoft's cabinet that holds it
//! (`policy/xbox-adapter.toml`), takes the file out, checks its SHA-256 and
//! writes it to `/data/firmware`, where the kernel looks
//! (`firmware_class.path`). Then it plugs the adapter in again in software
//! (`authorized` off and on), and the driver loads it.

use sha2::{Digest, Sha256};
use std::io::{self, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;
use matte_ipc::{AdapterFirmware, XboxAdapter};
use matte_policy::{xbox_adapter_firmware_name, XboxAdapterModel, XboxAdapterPolicy};

/// A cabinet is a few hundred kilobytes; never keep more than this.
const MAX_CABINET: u64 = 16 << 20;
/// The firmware inside, about 100 KB.
const MAX_FIRMWARE: u64 = 4 << 20;

const DOWNLOAD_FAILED: &str =
    "The adapter's software couldn't be downloaded. Check the network and try again.";
const UNEXPECTED: &str = "Microsoft's download isn't as expected. Try again later.";

/// Where devd keeps the firmware: the kernel's `firmware_class.path`.
pub fn firmware_dir() -> PathBuf {
    matte_settings::data_dir().join("firmware")
}

/// An adapter in sysfs: its USB device and the model it is.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    /// `/sys/bus/usb/devices/1-2`.
    pub device: PathBuf,
    pub model: XboxAdapterModel,
}

/// The adapter plugged in, if one is (the first, if several are).
pub fn find(sys_usb: &Path, policy: &XboxAdapterPolicy) -> Option<Found> {
    let mut entries: Vec<_> = std::fs::read_dir(sys_usb).ok()?.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    entries.into_iter().find_map(|e| {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with("usb") || name.contains(':') {
            return None;
        }
        let device = e.path();
        let vendor = read(&device, "idVendor")?;
        let product = read(&device, "idProduct")?;
        let model = policy.model(&vendor, &product)?.clone();
        Some(Found { device, model })
    })
}

fn read(dir: &Path, file: &str) -> Option<String> {
    std::fs::read_to_string(dir.join(file))
        .ok()
        .map(|s| s.trim().to_string())
}

/// The adapter's USB interface the driver is bound to (it has the
/// `pairing` attribute), once the firmware is loaded.
fn interface(found: &Found) -> Option<PathBuf> {
    let base = found.device.file_name()?.to_string_lossy().into_owned();
    let parent = found.device.parent()?;
    let mut entries: Vec<_> = std::fs::read_dir(&found.device).ok()?.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    entries.into_iter().find_map(|e| {
        let name = e.file_name().to_string_lossy().into_owned();
        (name.starts_with(&format!("{base}:")) && parent.join(&name).join("pairing").exists())
            .then(|| parent.join(name))
    })
}

/// "Active clients: 2\n[00]*\t[08]\n..." -> 2.
pub fn parse_active_clients(text: &str) -> u32 {
    text.lines()
        .next()
        .and_then(|l| l.strip_prefix("Active clients:"))
        .and_then(|n| n.trim().parse().ok())
        .unwrap_or(0)
}

/// The adapter as the viewer sees it. `download`: what devd is doing about
/// its firmware, when it is doing or has failed something.
pub fn status(
    found: &Found,
    firmware_dir: &Path,
    download: Option<&AdapterFirmware>,
    terms: &str,
) -> XboxAdapter {
    let on_disk = firmware_dir
        .join(xbox_adapter_firmware_name(&found.model.product))
        .exists();
    let firmware = match download {
        Some(d @ AdapterFirmware::Downloading { .. }) => d.clone(),
        _ if on_disk => AdapterFirmware::Ready,
        Some(d @ AdapterFirmware::Failed { .. }) => d.clone(),
        _ => AdapterFirmware::Missing,
    };
    let intf = interface(found);
    let pairing = intf
        .as_deref()
        .and_then(|i| read(i, "pairing"))
        .is_some_and(|p| p == "1");
    let controllers = intf
        .as_deref()
        .and_then(|i| std::fs::read_to_string(i.join("active_clients")).ok())
        .map(|t| parse_active_clients(&t))
        .unwrap_or(0);
    XboxAdapter {
        name: found.model.name.clone(),
        product: found.model.product.clone(),
        firmware,
        pairing,
        controllers,
        terms: terms.to_string(),
    }
}

/// Download the firmware, check it and put it in place. `progress` is told
/// the bytes come so far. The error is for the viewer; what went wrong is
/// logged.
pub fn download(
    model: &XboxAdapterModel,
    dir: &Path,
    mut progress: impl FnMut(u64),
) -> Result<(), String> {
    let http = matte_http::Client::new(Duration::from_secs(10), Duration::from_secs(300));
    let cabinet = http
        .get_progress(&model.url, &Vec::new(), MAX_CABINET, &mut progress)
        .map_err(|e| {
            log::warn!("xbox adapter: download: {e}");
            DOWNLOAD_FAILED.to_string()
        })?;
    let firmware = extract(&cabinet, &model.file, &model.sha256).map_err(|e| {
        log::error!("xbox adapter: {e}");
        UNEXPECTED.to_string()
    })?;
    install(&firmware, dir, &xbox_adapter_firmware_name(&model.product)).map_err(|e| {
        log::error!("xbox adapter: can't save the firmware: {e}");
        "The adapter's software couldn't be saved on the box".to_string()
    })?;
    log::info!(
        "xbox adapter: firmware for {} saved ({} bytes)",
        model.product,
        firmware.len()
    );
    Ok(())
}

/// `file` out of the cabinet, if its SHA-256 is `sha256`.
pub fn extract(cabinet: &[u8], file: &str, sha256: &str) -> Result<Vec<u8>, String> {
    let mut cab =
        cab::Cabinet::new(io::Cursor::new(cabinet)).map_err(|e| format!("not a cabinet: {e}"))?;
    // Names in a cabinet may carry a folder ("x64\FW_ACC_00U.bin").
    let name = cab
        .folder_entries()
        .flat_map(|f| f.file_entries())
        .map(|e| e.name().to_string())
        .find(|n| n.rsplit(['\\', '/']).next() == Some(file))
        .ok_or_else(|| format!("the cabinet has no {file}"))?;
    let mut data = Vec::new();
    cab.read_file(&name)
        .map_err(|e| format!("{file}: {e}"))?
        .take(MAX_FIRMWARE + 1)
        .read_to_end(&mut data)
        .map_err(|e| format!("{file}: {e}"))?;
    if data.len() as u64 > MAX_FIRMWARE {
        return Err(format!("{file} is too big"));
    }
    let sum = hex(&Sha256::digest(&data));
    if sum != sha256 {
        return Err(format!("{file}: SHA-256 {sum}, expected {sha256}"));
    }
    Ok(data)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Writes `data` as `dir/name` in one step: a firmware half written is
/// never there under that name.
pub fn install(data: &[u8], dir: &Path, name: &str) -> io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!("{name}.new"));
    let _ = std::fs::remove_file(&tmp);
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o644)
        .open(&tmp)?;
    f.write_all(data)?;
    f.sync_all()?;
    drop(f);
    std::fs::rename(&tmp, dir.join(name))?;
    std::fs::File::open(dir)?.sync_all()
}

/// Unplug and plug the adapter in software, so the driver starts again and
/// finds the firmware now there.
pub fn replug(found: &Found) -> io::Result<()> {
    let authorized = found.device.join("authorized");
    std::fs::write(&authorized, "0")?;
    std::thread::sleep(Duration::from_millis(500));
    std::fs::write(&authorized, "1")
}

/// Let controllers pair (the driver stops by itself after a minute), or
/// stop.
pub fn pair(found: &Found, on: bool) -> Result<(), String> {
    let intf = interface(found).ok_or("The adapter isn't ready yet")?;
    std::fs::write(intf.join("pairing"), if on { "1" } else { "0" }).map_err(|e| {
        log::warn!("xbox adapter: pairing {on}: {e}");
        "The adapter didn't answer. Unplug it and plug it in again.".to_string()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy() -> XboxAdapterPolicy {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../policy/xbox-adapter.toml");
        XboxAdapterPolicy::load_from(&path).unwrap()
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("devd-xbox-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// A USB device in a fake /sys/bus/usb/devices, with its interface
    /// when the driver is bound.
    fn device(sys: &Path, name: &str, vendor: &str, product: &str, bound: Option<(&str, &str)>) {
        let d = sys.join(name);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("idVendor"), format!("{vendor}\n")).unwrap();
        std::fs::write(d.join("idProduct"), format!("{product}\n")).unwrap();
        if let Some((pairing, clients)) = bound {
            let i = sys.join(format!("{name}:1.0"));
            std::fs::create_dir_all(&i).unwrap();
            std::fs::create_dir_all(d.join(format!("{name}:1.0"))).unwrap();
            std::fs::write(i.join("pairing"), pairing).unwrap();
            std::fs::write(i.join("active_clients"), clients).unwrap();
        }
    }

    #[test]
    fn finds_the_adapter_among_usb_devices() {
        let sys = tmp("find");
        device(&sys, "1-1", "046d", "c52b", None);
        device(&sys, "1-3", "045e", "0b13", None); // an Xbox controller on a cable
        assert_eq!(find(&sys, &policy()), None);
        device(&sys, "1-2", "045e", "02fe", None);
        let f = find(&sys, &policy()).unwrap();
        assert_eq!(f.device, sys.join("1-2"));
        assert_eq!(f.model.file, "FW_ACC_00U.bin");
    }

    #[test]
    fn its_state_from_the_firmware_and_the_driver() {
        let sys = tmp("state");
        let fw = tmp("state-fw");
        device(&sys, "1-2", "045e", "02fe", None);
        let f = find(&sys, &policy()).unwrap();
        let s = status(&f, &fw, None, "terms");
        assert_eq!(s.firmware, AdapterFirmware::Missing);
        assert!(!s.pairing);
        assert_eq!(s.controllers, 0);
        assert_eq!(s.terms, "terms");

        let failed = AdapterFirmware::Failed {
            message: "no".into(),
        };
        assert_eq!(status(&f, &fw, Some(&failed), "").firmware, failed);
        let going = AdapterFirmware::Downloading { bytes: 10 };
        assert_eq!(status(&f, &fw, Some(&going), "").firmware, going);

        // Downloaded, and the driver bound: pairing, two controllers.
        std::fs::write(fw.join("xone_dongle_02fe.bin"), b"fw").unwrap();
        device(
            &sys,
            "1-2",
            "045e",
            "02fe",
            Some(("1\n", "Active clients: 2\n[00]*\t[08]\n")),
        );
        let s = status(&f, &fw, Some(&failed), "");
        assert_eq!(
            s.firmware,
            AdapterFirmware::Ready,
            "on disk wins over an old failure"
        );
        assert!(s.pairing);
        assert_eq!(s.controllers, 2);
    }

    #[test]
    fn reads_the_active_clients() {
        assert_eq!(parse_active_clients("Active clients: 3\n[00]*\t[08]\n"), 3);
        assert_eq!(parse_active_clients("Active clients: 0\n"), 0);
        assert_eq!(parse_active_clients(""), 0);
    }

    #[test]
    fn installs_in_one_step() {
        let d = tmp("install").join("firmware");
        install(b"one", &d, "xone_dongle_02fe.bin").unwrap();
        install(b"two", &d, "xone_dongle_02fe.bin").unwrap();
        assert_eq!(
            std::fs::read(d.join("xone_dongle_02fe.bin")).unwrap(),
            b"two"
        );
        assert!(!d.join("xone_dongle_02fe.bin.new").exists());
    }

    /// A cabinet as Microsoft's are: MSZIP, the firmware in a folder.
    fn cabinet(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut b = cab::CabinetBuilder::new();
        let folder = b.add_folder(cab::CompressionType::MsZip);
        for (name, _) in files {
            folder.add_file(*name);
        }
        let mut w = b.build(io::Cursor::new(Vec::new())).unwrap();
        let mut i = 0;
        while let Some(mut f) = w.next_file().unwrap() {
            f.write_all(files[i].1).unwrap();
            i += 1;
        }
        w.finish().unwrap().into_inner()
    }

    #[test]
    fn takes_the_firmware_out_of_the_cabinet_if_its_sum_is_right() {
        let fw = vec![0x5a; 70_000];
        let sum = hex(&Sha256::digest(&fw));
        let cab = cabinet(&[("xow.inf", b"[Version]"), ("x64\\FW_ACC_00U.bin", &fw)]);
        assert_eq!(extract(&cab, "FW_ACC_00U.bin", &sum).unwrap(), fw);
        let e = extract(&cab, "FW_ACC_00U.bin", &"0".repeat(64)).unwrap_err();
        assert!(e.contains("SHA-256"), "{e}");
        let e = extract(&cab, "FW_ACC_CL.bin", &sum).unwrap_err();
        assert!(e.contains("has no FW_ACC_CL.bin"), "{e}");
    }

    /// Every model's firmware, downloaded from Microsoft, checked and
    /// saved, for real (internet): `tools/xbox-adapter-test.sh`.
    #[test]
    #[ignore]
    fn real_download() {
        let dir = tmp("real").join("firmware");
        for model in &policy().adapter {
            let mut got = 0;
            download(model, &dir, |n| got = n).unwrap_or_else(|e| panic!("{}: {e}", model.product));
            let fw = std::fs::read(dir.join(xbox_adapter_firmware_name(&model.product))).unwrap();
            assert_eq!(hex(&Sha256::digest(&fw)), model.sha256);
            println!("{}: {} KB cabinet, {} KB firmware", model.product, got / 1024, fw.len() / 1024);
        }
    }

    #[test]
    fn refuses_what_isnt_a_cabinet() {
        let e = extract(b"not a cabinet", "FW_ACC_00U.bin", &"0".repeat(64)).unwrap_err();
        assert!(e.starts_with("not a cabinet"), "{e}");
    }
}
