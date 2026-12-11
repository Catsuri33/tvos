//! System > Backup (decision 0056): saving the box's settings and networks
//! to a USB drive, encrypted unless the viewer says not to, and restoring
//! them from one.

use super::*;
use matte_backup::{Backup, Category};
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;

/// What the Backup pages remember.
pub struct BackupUi {
    /// What a backup made now holds.
    pub categories: Vec<Category>,
    pub encrypt: bool,
    /// Saving or opening one: other presses wait.
    pub busy: bool,
    /// The backup opened for restoring, and what to restore of it.
    pub open: Option<Opened>,
}

pub struct Opened {
    pub name: String,
    pub backup: Backup,
    pub restore: Vec<Category>,
}

impl Default for BackupUi {
    fn default() -> Self {
        Self {
            categories: Category::ALL.into(),
            encrypt: true,
            busy: false,
            open: None,
        }
    }
}

/// A backup file at the top of a drive.
struct Found {
    path: PathBuf,
    name: String,
    drive: String,
}

/// Drives a backup can be saved on: mounted, and not discs.
fn writable(volumes: &[Volume]) -> Vec<&Volume> {
    volumes
        .iter()
        .filter(|v| !v.optical && matches!(v.state, VolumeState::Mounted { .. }))
        .collect()
}

fn drive_name(v: &Volume) -> String {
    v.label.clone().unwrap_or_else(|| "USB drive".into())
}

/// The backups at the top of each drive, newest name first.
fn find(volumes: &[Volume]) -> Vec<Found> {
    let mut out = Vec::new();
    for v in volumes {
        let VolumeState::Mounted { path, .. } = &v.state else {
            continue;
        };
        for e in std::fs::read_dir(path).into_iter().flatten().flatten() {
            let p = e.path();
            let ours = p
                .extension()
                .is_some_and(|x| x.eq_ignore_ascii_case(matte_backup::EXTENSION));
            let name = e.file_name().to_string_lossy().into_owned();
            if ours && !name.starts_with('.') && e.file_type().is_ok_and(|t| t.is_file()) {
                out.push(Found {
                    path: p,
                    name,
                    drive: drive_name(v),
                });
            }
        }
    }
    out.sort_by(|a, b| (&b.name, &a.drive).cmp(&(&a.name, &b.drive)));
    out.truncate(50);
    out
}

/// A date and time, UTC, from seconds since 1970: "2026-12-11 14:05".
pub fn date(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rest = secs % 86_400;
    // Howard Hinnant's days-to-civil.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}",
        rest / 3600,
        rest / 60 % 60
    )
}

/// The file name of a backup made at `secs`.
pub fn file_name(secs: u64) -> String {
    let d = date(secs).replace([' ', ':'], "-");
    format!("matte-{d}.{}", matte_backup::EXTENSION)
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

impl Settings {
    /// System > Backup.
    pub(crate) fn backup_rows(&self) -> (Vec<SettingRow>, Vec<RowId>) {
        let mut rows = Rows::default();
        let b = &self.backup;
        for (i, c) in Category::ALL.into_iter().enumerate() {
            let r = rows.push(RowId::BackupCategory(c), c.label(), "");
            r.kind = kind::SWITCH;
            r.on = b.categories.contains(&c);
            if i == 0 {
                r.header = "SAVE A BACKUP".into();
            }
        }
        let secrets = b.categories.iter().any(|c| c.secret());
        let r = rows.push(RowId::BackupEncrypt, "Encrypt with a passphrase", "");
        r.kind = kind::SWITCH;
        r.on = b.encrypt;
        r.description = match (b.encrypt, secrets) {
            (true, _) => "Asked for to restore it. It can't be recovered if forgotten.".into(),
            (false, true) => {
                r.tone = tone::DANGER;
                "Wi-Fi passwords and VPN keys will be readable by whoever has the drive.".into()
            }
            (false, false) => "Anyone with the drive can read it.".into(),
        };
        let drives = writable(&self.vpn.volumes);
        if drives.is_empty() {
            rows.info("Save to a drive", "No USB drive").description =
                "Plug in a USB drive to save a backup on it.".into();
        }
        for v in drives {
            let r = rows.push(
                RowId::BackupSave(v.id.clone()),
                &format!("Save to {}", drive_name(v)),
                "",
            );
            r.kind = kind::ACTION;
            if b.categories.is_empty() {
                r.description = "Choose what to save first.".into();
            }
        }

        let found = find(&self.vpn.volumes);
        if found.is_empty() {
            let r = rows.info("Restore", "No backup found");
            r.header = "RESTORE".into();
            r.description = format!(
                "Backups are .{} files at the top of a USB drive.",
                matte_backup::EXTENSION
            )
            .into();
        }
        for (i, f) in found.into_iter().enumerate() {
            let r = rows.push(RowId::BackupFile(f.path), &f.name, &*f.drive);
            if i == 0 {
                r.header = "RESTORE".into();
            }
        }
        rows.finish()
    }

    /// System > Backup > a backup: what to restore of it.
    pub(crate) fn restore_rows(&self) -> (Vec<SettingRow>, Vec<RowId>) {
        let mut rows = Rows::default();
        let Some(o) = &self.backup.open else {
            return rows.finish();
        };
        let m = &o.backup.manifest;
        let r = rows.info("Made", date(m.created));
        r.header = "THIS BACKUP".into();
        r.description = format!("By Matte {}.", m.version).into();
        for (i, c) in m.categories.iter().enumerate() {
            let r = rows.push(RowId::RestoreCategory(*c), c.label(), "");
            r.kind = kind::SWITCH;
            r.on = o.restore.contains(c);
            if i == 0 {
                r.header = "RESTORE".into();
            }
        }
        let r = rows.push(RowId::RestoreNow, "Restore and restart", "");
        r.kind = kind::ACTION;
        r.description = "What is on the box now for these is replaced.".into();
        rows.finish()
    }

    pub(crate) fn backup_activate(&mut self, id: RowId) {
        if self.backup.busy {
            return self.flash("Wait a moment…", 1);
        }
        match id {
            RowId::BackupCategory(c) => {
                let cats = &mut self.backup.categories;
                match cats.iter().position(|x| *x == c) {
                    Some(i) => {
                        cats.remove(i);
                    }
                    None => {
                        cats.push(c);
                        cats.sort();
                    }
                }
            }
            RowId::BackupEncrypt => self.backup.encrypt = !self.backup.encrypt,
            RowId::BackupSave(volume) => {
                if self.backup.categories.is_empty() {
                    return self.flash("Choose what to save first", 1);
                }
                if self.backup.encrypt {
                    self.ask_passphrase(volume, None);
                } else {
                    self.save_backup(volume, None);
                }
            }
            RowId::BackupFile(path) => match matte_backup::encrypted(&path) {
                Ok(true) => {
                    let request = TextRequest {
                        title: "Passphrase".into(),
                        subtitle: "the one this backup was saved with".into(),
                        secret: true,
                        min_len: 1,
                        done_label: "Open".into(),
                        ..Default::default()
                    };
                    self.ask_text(request, TextFor::RestorePassphrase(path));
                }
                Ok(false) => self.open_backup(path, None),
                Err(e) => self.flash(format!("Can't read it: {e}"), 2),
            },
            RowId::RestoreCategory(c) => {
                if let Some(o) = &mut self.backup.open {
                    match o.restore.iter().position(|x| *x == c) {
                        Some(i) => {
                            o.restore.remove(i);
                        }
                        None => o.restore.push(c),
                    }
                }
            }
            RowId::RestoreNow => self.restore_now(),
            _ => {}
        }
    }

    /// The passphrase for a new backup, typed twice.
    fn ask_passphrase(&mut self, volume: String, first: Option<String>) {
        let request = TextRequest {
            title: if first.is_none() {
                "Passphrase".into()
            } else {
                "Passphrase again".into()
            },
            subtitle: "to open this backup; it can't be recovered if forgotten".into(),
            secret: true,
            min_len: MIN_BACKUP_PASSPHRASE,
            done_label: if first.is_none() { "Next" } else { "Save" }.into(),
            ..Default::default()
        };
        self.ask_text(request, TextFor::BackupPassphrase { volume, first });
    }

    pub(crate) fn backup_passphrase_typed(
        &mut self,
        volume: String,
        first: Option<String>,
        text: String,
    ) {
        match first {
            None => self.ask_passphrase(volume, Some(text)),
            Some(f) if f == text => self.save_backup(volume, Some(text)),
            Some(_) => self.flash("The passphrases differ. Try again.", 2),
        }
    }

    /// Writes the backup to the data partition's exports, then has devd
    /// copy it onto the drive (decision 0056: drives are read-only to
    /// everything else).
    fn save_backup(&mut self, volume: String, passphrase: Option<String>) {
        self.backup.busy = true;
        self.flash("Saving the backup…", 1);
        let categories = self.backup.categories.clone();
        std::thread::spawn(move || {
            let created = now();
            let name = file_name(created);
            let exports = matte_settings::data_dir().join(EXPORTS_DIR);
            let path = exports.join(&name);
            let made = (|| -> Result<(), String> {
                std::fs::create_dir_all(&exports).map_err(|e| e.to_string())?;
                let mut f = std::fs::File::options()
                    .write(true)
                    .create(true)
                    .truncate(true)
                    .mode(0o600)
                    .open(&path)
                    .map_err(|e| e.to_string())?;
                let data = matte_settings::data_dir();
                matte_backup::export(&data, &categories, passphrase.as_deref(), created, &mut f)
                    .map_err(|e| e.to_string())?;
                f.sync_all().map_err(|e| e.to_string())
            })();
            later(move |s| {
                s.backup.busy = false;
                if let Err(e) = made {
                    let _ = std::fs::remove_file(&path);
                    log::error!("backup: {e}");
                    return s.flash(format!("The backup couldn't be made: {e}"), 2);
                }
                log::info!("backup: {name} made, saving to {volume}");
                s.request(
                    "devd",
                    DevRequest::Save { id: volume, name },
                    move |r| match r {
                        Ok(DevEvent::Saved {
                            error: None, name, ..
                        }) => Some((format!("Backup saved on the drive: {name}"), 0)),
                        Ok(DevEvent::Saved { error: Some(e), .. }) => {
                            let _ = std::fs::remove_file(&path);
                            Some((format!("Not saved: {e}"), 2))
                        }
                        Ok(_) | Err(_) => {
                            let _ = std::fs::remove_file(&path);
                            Some(("Not saved: the drives can't be reached".into(), 2))
                        }
                    },
                );
            });
        });
    }

    pub(crate) fn open_backup(&mut self, path: PathBuf, passphrase: Option<String>) {
        self.backup.busy = true;
        self.flash("Opening the backup…", 1);
        std::thread::spawn(move || {
            let r = matte_backup::open(&path, passphrase.as_deref());
            later(move |s| {
                s.backup.busy = false;
                s.backup_opened(&path, r);
            });
        });
    }

    /// `open_backup` without a thread, an unencrypted one (headless
    /// screenshots).
    pub(crate) fn open_backup_now(&mut self, path: &std::path::Path) {
        let r = matte_backup::open(path, None);
        self.backup_opened(path, r);
    }

    fn backup_opened(&mut self, path: &std::path::Path, r: Result<Backup, matte_backup::Error>) {
        let backup = match r {
            Ok(b) => b,
            Err(e) => return self.flash(format!("Can't open it: {e}"), 2),
        };
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let restore = backup.manifest.categories.clone();
        log::info!("backup: {name} opened ({restore:?})");
        self.backup.open = Some(Opened {
            name,
            backup,
            restore,
        });
        self.open_system_page(SystemPage::Restore);
    }

    fn restore_now(&mut self) {
        let Some(o) = &self.backup.open else {
            return;
        };
        if o.restore.is_empty() {
            return self.flash("Choose what to restore first", 1);
        }
        let data = matte_settings::data_dir();
        match matte_backup::stage(&o.backup, &data, &o.restore) {
            Ok(()) => {
                log::info!("restore: {} staged", o.name);
                self.init_request(InitRequest::Reboot);
            }
            Err(e) => self.flash(format!("Can't restore it: {e}"), 2),
        }
    }

    pub(crate) fn backup_title(&self) -> String {
        match &self.backup.open {
            Some(o) if self.system_page() == Some(SystemPage::Restore) => o.name.clone(),
            _ => "Backup".into(),
        }
    }
}

/// Passphrases shorter than this aren't taken for a new backup.
pub const MIN_BACKUP_PASSPHRASE: u32 = 8;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_and_names() {
        assert_eq!(date(0), "1970-01-01 00:00");
        assert_eq!(date(1_796_997_900), "2026-12-11 14:05");
        assert_eq!(date(951_782_400), "2000-02-29 00:00");
        assert_eq!(
            file_name(1_796_997_900),
            "matte-2026-12-11-14-05.matte-backup"
        );
    }

    #[test]
    fn found_only_at_the_top_and_by_extension() {
        let d = std::env::temp_dir().join(format!("matte-settings-find-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("sub")).unwrap();
        for f in [
            "a.matte-backup",
            "B.MATTE-BACKUP",
            ".hidden.matte-backup",
            "x.conf",
            "sub/c.matte-backup",
        ] {
            std::fs::write(d.join(f), "").unwrap();
        }
        let v = Volume {
            id: "sda1".into(),
            label: Some("STICK".into()),
            fstype: "vfat".into(),
            format: "FAT32".into(),
            size_bytes: 0,
            state: VolumeState::Mounted {
                path: d.to_string_lossy().into_owned(),
                read_only: true,
                free_bytes: 0,
            },
            optical: false,
        };
        let names: Vec<String> = find(&[v]).into_iter().map(|f| f.name).collect();
        assert_eq!(names, ["a.matte-backup", "B.MATTE-BACKUP"]);
    }
}
