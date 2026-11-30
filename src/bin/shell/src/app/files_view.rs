use super::*;

/// Files list geometry, matching ui/files.slint: rows are 88px tall with
/// 8px between them, in a viewport below the folder header.
pub(super) const FILES_PITCH: f32 = 96.0;
pub(super) const FILES_VIEWPORT: f32 = 1080.0 - 54.0 - 34.0 - 150.0;
/// Rows given to the UI beyond what fits, so scrolling never shows a gap.
pub(super) const FILES_SPARE_ROWS: usize = 3;

#[derive(Debug, Default)]
pub(super) struct FilesView {
    pub(super) volumes: Vec<Volume>,
    /// The first volume list from devd has arrived (no toasts for drives
    /// that were already plugged in at boot).
    pub(super) seen: bool,
    /// Volume whose folder is loaded, path below its root, and entries.
    pub(super) volume_id: Option<String>,
    pub(super) path: Vec<String>,
    pub(super) entries: Vec<files::Entry>,
    pub(super) error: Option<String>,
    /// Folder load in flight: generation and start time.
    pub(super) loading: Option<(u64, Instant)>,
    pub(super) generation: u64,
    /// Entry to focus once the folder has loaded (the folder we came out of).
    pub(super) restore: Option<String>,
    pub(super) scroll: f32,
}

impl Shell {
    pub(super) fn sync_files(&mut self, ui: &AppWindow) {
        let drives: Vec<NavEntry> = self
            .files
            .volumes
            .iter()
            .map(|v| NavEntry { label: files::volume_name(v).into(), icon: ui.global::<crate::Icons>().get_drive() })
            .collect();
        update_model(&self.m_drives, drives);
        ui.set_files_drive(self.nav.files_volume as i32);
        ui.set_files_in_list(self.nav.files_in_list);
        ui.set_files_row(self.nav.files_row as i32);

        let (title, info, empty) = match self.files_volume() {
            None => (
                "No drives".to_string(),
                String::new(),
                "Plug in a USB drive to see its files here. Files only shows drives you add, never the box's own storage."
                    .to_string(),
            ),
            Some(v) => {
                let empty = if let Some(reason) = files::unavailable_reason(v, &self.supported_formats) {
                    reason
                } else if let Some(e) = &self.files.error {
                    format!("This folder couldn't be read: {e}.")
                } else if let Some((_, since)) = self.files.loading {
                    // Most folders load in a few ms: only say so if it takes a while.
                    if since.elapsed() > Duration::from_millis(200) { "Loading…".into() } else { String::new() }
                } else if self.files.path.is_empty() {
                    "This drive is empty.".into()
                } else {
                    "This folder is empty.".into()
                };
                (files::volume_name(v), files::volume_info(v), empty)
            }
        };
        let n = self.files.entries.len();
        let count = match n {
            0 => String::new(),
            1 => "1 item".into(),
            n => format!("{n} items"),
        };
        let path = if self.files.path.is_empty() {
            count
        } else if count.is_empty() {
            self.files.path.join("  ›  ")
        } else {
            format!("{}  ·  {count}", self.files.path.join("  ›  "))
        };
        ui.set_files_title(title.into());
        ui.set_files_info(info.into());
        ui.set_files_path(path.into());
        ui.set_files_empty(empty.into());

        // Only the rows near the viewport go to the UI: folders can hold
        // thousands of entries.
        let scroll = self.files_scroll();
        let first = ((scroll / FILES_PITCH) as usize).saturating_sub(1);
        let count = (FILES_VIEWPORT / FILES_PITCH).ceil() as usize + FILES_SPARE_ROWS;
        let icons = ui.global::<crate::Icons>();
        let rows: Vec<SettingRow> = self
            .files
            .entries
            .iter()
            .skip(first)
            .take(count)
            .map(|e| {
                let (icon, kind, value) = match e.kind {
                    files::Kind::Folder => (icons.get_folder(), 0, String::new()),
                    files::Kind::Video => (icons.get_film(), 2, files::fmt_size(e.size)),
                    files::Kind::Audio => (icons.get_music(), 2, files::fmt_size(e.size)),
                    files::Kind::Image => (icons.get_photos(), 2, files::fmt_size(e.size)),
                    files::Kind::Subtitle | files::Kind::Other => (icons.get_file(), 2, files::fmt_size(e.size)),
                };
                SettingRow { label: e.name.as_str().into(), value: value.into(), icon, kind, ..Default::default() }
            })
            .collect();
        update_model(&self.m_files, rows);
        ui.set_files_first(first as i32);
        ui.set_files_scroll(scroll);
    }
}

impl Shell {
    // ----------------------------------------------------------- files ----

    pub(super) fn files_open(&mut self, i: usize) {
        let Some(e) = self.files.entries.get(i).cloned() else { return };
        match e.kind {
            files::Kind::Folder => {
                self.files.path.push(e.name);
                self.files.restore = None;
                self.nav.files_row = 0;
                self.files_load();
            }
            files::Kind::Video | files::Kind::Audio => {
                let Some(Volume { state: VolumeState::Mounted { path, .. }, .. }) = self.files_volume().cloned() else { return };
                let mut file = std::path::PathBuf::from(path);
                file.extend(&self.files.path);
                file.push(&e.name);
                let drive = self.files_volume().map(files::volume_name).unwrap_or_default();
                let folder = self.files.path.last().cloned();
                let now = NowPlaying {
                    title: std::path::Path::new(&e.name).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or(e.name.clone()),
                    subtitle: match folder {
                        Some(f) => format!("{drive} · {f}"),
                        None => drive,
                    },
                };
                self.start_playback(format!("file://{}", file.display()), now);
            }
            files::Kind::Image => self.toast("Viewing photos isn't in this build", 1),
            files::Kind::Subtitle | files::Kind::Other => self.toast("TV OS can't open this kind of file", 1),
        }
    }

    pub(super) fn files_volume(&self) -> Option<&Volume> {
        self.files.volumes.get(self.nav.files_volume)
    }

    /// Keep the loaded folder in step with the focused drive. Called after
    /// every input and update; loads only while Files is on screen.
    pub(super) fn files_reconcile(&mut self) {
        if self.nav.screen != Screen::Files {
            return;
        }
        let want = self.files_volume().map(|v| v.id.clone());
        if want != self.files.volume_id {
            self.files.volume_id = want;
            self.files.path.clear();
            self.files.restore = None;
            self.nav.files_row = 0;
            self.files_load();
        }
    }

    /// (Re)load the current folder of the current drive.
    pub(super) fn files_load(&mut self) {
        self.files.generation += 1;
        let generation = self.files.generation;
        self.files.entries.clear();
        self.files.error = None;
        self.files.scroll = 0.0;
        let dir = match self.files_volume().map(|v| &v.state) {
            Some(VolumeState::Mounted { path, .. }) => {
                let mut p = std::path::PathBuf::from(path);
                p.extend(&self.files.path);
                p
            }
            _ => {
                self.files.loading = None;
                return;
            }
        };
        self.files.loading = Some((generation, Instant::now()));
        if self.files_sync {
            let r = files::list_dir(&dir).map_err(|e| e.to_string());
            self.files_loaded(generation, r);
            return;
        }
        std::thread::Builder::new()
            .name("files".into())
            .spawn(move || {
                let r = files::list_dir(&dir).map_err(|e| e.to_string());
                on_ui(move |s| s.files_loaded(generation, r));
            })
            .expect("spawn");
    }

    pub(super) fn files_loaded(&mut self, generation: u64, r: Result<Vec<files::Entry>, String>) {
        if generation != self.files.generation {
            return; // a newer folder was opened meanwhile
        }
        self.files.loading = None;
        match r {
            Ok(entries) => self.files.entries = entries,
            Err(e) => {
                log::warn!("files: {e}");
                self.files.error = Some(e);
            }
        }
        if let Some(name) = self.files.restore.take() {
            if let Some(i) = self.files.entries.iter().position(|e| e.name == name) {
                self.nav.files_row = i;
            }
        }
        let c = self.counts();
        self.nav.clamp(&c);
    }

    pub(super) fn volumes_changed(&mut self, volumes: Vec<Volume>) {
        if self.files.seen {
            // One stick can carry several partitions: one toast for all.
            let names = |v: Vec<String>| match v.len() {
                1 => v[0].clone(),
                _ => format!("{} and {}", v[..v.len() - 1].join(", "), v[v.len() - 1]),
            };
            let added: Vec<&Volume> = volumes.iter().filter(|v| !self.files.volumes.iter().any(|o| o.id == v.id)).collect();
            let removed: Vec<String> = self
                .files
                .volumes
                .iter()
                .filter(|o| !volumes.iter().any(|v| v.id == o.id))
                .map(files::volume_name)
                .collect();
            let (ok, bad): (Vec<&Volume>, Vec<&Volume>) =
                added.into_iter().partition(|v| v.state != VolumeState::Unsupported);
            if !removed.is_empty() {
                let verb = if removed.len() == 1 { "was" } else { "were" };
                self.toast(format!("{} {verb} removed", names(removed)), 1);
            }
            if let Some(v) = bad.first() {
                self.toast(format!("{}: {} drives aren't supported", files::volume_name(v), v.format), 2);
            }
            if !ok.is_empty() {
                self.toast(format!("{} connected", names(ok.iter().map(|v| files::volume_name(v)).collect())), 0);
            }
        }
        self.files.seen = true;
        // Keep focus on the same drive when others come and go.
        let focused = self.files_volume().map(|v| v.id.clone());
        self.files.volumes = volumes;
        if let Some(id) = focused {
            match self.files.volumes.iter().position(|v| v.id == id) {
                Some(i) => self.nav.files_volume = i,
                None => {
                    self.nav.files_in_list = false;
                    self.nav.files_volume = 0;
                }
            }
        }
        self.files_reconcile();
    }

    /// Scroll the listing so the focused row keeps one row of context.
    pub(super) fn files_scroll(&mut self) -> f32 {
        let n = self.files.entries.len();
        let content = n as f32 * FILES_PITCH - 8.0 + 32.0;
        let max = (content - FILES_VIEWPORT).max(0.0);
        let top = self.nav.files_row as f32 * FILES_PITCH;
        let mut s = self.files.scroll;
        if top + 88.0 + FILES_PITCH > s + FILES_VIEWPORT {
            s = top + 88.0 + FILES_PITCH - FILES_VIEWPORT;
        }
        if top - FILES_PITCH < s {
            s = top - FILES_PITCH;
        }
        self.files.scroll = s.clamp(0.0, max);
        self.files.scroll
    }
}
