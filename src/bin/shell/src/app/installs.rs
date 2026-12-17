//! Installs the system runs (decision 0060): from its manifest on, an app
//! being installed has a tile at the start of Home's row, ringed with its
//! progress (an app being updated, its own tile); a notification says how
//! it ended. And uninstalling, from Home and the Apps tab.

use super::*;
use matte_api::appd::Job;
use std::collections::{BTreeMap, HashMap, HashSet};

#[derive(Default)]
pub(super) struct Installs {
    /// Jobs not ended, by number, as appd last said.
    jobs: BTreeMap<i64, Job>,
    /// Tiles of apps not installed yet, by job: their banner decoded once.
    tiles: HashMap<i64, AppEntry>,
    /// Jobs of apps installed already (updates), for what to say at the
    /// end.
    updates: HashSet<i64>,
    /// Jobs whose app was put first on Home already.
    fronted: HashSet<i64>,
}

/// "#204060" → its colour; grey if it isn't one.
fn colour(hex: Option<&str>) -> u32 {
    hex.and_then(|h| u32::from_str_radix(h.trim_start_matches('#'), 16).ok())
        .filter(|_| hex.is_some_and(|h| h.len() == 7))
        .unwrap_or(0x3a3a3c)
}

fn name_of(j: &Job) -> String {
    j.name.clone().unwrap_or_else(|| "The app".into())
}

impl Shell {
    /// News of jobs: every one (`all`, after connecting), or those that
    /// changed.
    pub(super) fn jobs_changed(&mut self, jobs: Vec<Job>, all: bool) {
        if all {
            self.installs.jobs.clear();
        }
        for j in jobs {
            if j.id
                .as_ref()
                .is_some_and(|id| self.apps.registry.get(id).is_some())
                && !j.state.ended()
            {
                self.installs.updates.insert(j.job);
            }
            let before = self.installs.jobs.insert(j.job, j.clone());
            // Ended before the shell heard of it (it restarted): said
            // already, or long ago.
            let was_ended = before.map_or(all, |b| b.state.ended());
            if j.state.ended() && !was_ended {
                self.install_ended(&j);
            }
        }
        self.new_apps_first(all);
        let jobs = &mut self.installs.jobs;
        jobs.retain(|_, j| !j.state.ended());
        self.installs.fronted.retain(|n| jobs.contains_key(n));
        self.installs.tiles.retain(|n, _| jobs.contains_key(n));
        self.installs.updates.retain(|n| jobs.contains_key(n));
        // Tiles for the apps not installed yet, made once each.
        let scale = self.picture_scale();
        let new: Vec<Job> = self
            .installs
            .jobs
            .values()
            .filter(|j| j.id.as_ref().is_some_and(|id| self.apps.registry.get(id).is_none()))
            .filter(|j| !self.installs.tiles.contains_key(&j.job))
            .cloned()
            .collect();
        for j in new {
            self.installs.tiles.insert(j.job, pending_tile(&j, scale));
        }
        self.home_changed();
        self.home_tiles();
    }

    /// An app being installed for the first time goes first on Home, the
    /// others keep their places; the latest installed is first. The row is
    /// saved as it is, so apps already there are not "new" later.
    fn new_apps_first(&mut self, all: bool) {
        let mut fresh: Vec<(i64, String)> = Vec::new();
        for j in self.installs.jobs.values() {
            let Some(id) = &j.id else { continue };
            if j.state.ended()
                || self.apps.registry.get(id).is_some()
                || !self.installs.fronted.insert(j.job)
            {
                continue;
            }
            fresh.push((j.job, id.clone()));
        }
        let s = self.store.get();
        // After a restart, an app already on Home's saved row has been
        // placed.
        fresh.retain(|(_, id)| !(all && s.home_order.contains(id)));
        if fresh.is_empty() {
            return;
        }
        let ids: Vec<String> = fresh.into_iter().map(|(_, id)| id).collect();
        let all_ids: Vec<&str> = self
            .apps
            .registry
            .apps
            .iter()
            .map(|a| a.manifest.id.as_str())
            .chain(ids.iter().map(String::as_str))
            .collect();
        let hidden: Vec<String> = s
            .home_hidden
            .iter()
            .filter(|h| !ids.contains(h))
            .cloned()
            .collect();
        let mut row = crate::apps::home_list(&all_ids, &s.home_order, &hidden);
        for id in &ids {
            row = crate::apps::with_new_first(&row, id);
        }
        let saved = self.store.update(move |s| {
            s.home_hidden.retain(|h| !ids.contains(h));
            s.home_order = row.clone();
        });
        if let Err(e) = saved {
            self.save_failed(e);
        }
    }

    fn install_ended(&mut self, j: &Job) {
        let name = name_of(j);
        let icon = j.id.as_ref().and_then(|id| self.apps.icons.get(id).cloned());
        let update = self.installs.updates.contains(&j.job);
        match j.state {
            matte_api::apps::State::Done if update => {
                self.toast_with(format!("{name} is up to date"), 0, icon)
            }
            matte_api::apps::State::Done => self.toast_with(format!("{name} is installed"), 0, icon),
            _ => {
                let why = j.error.clone().unwrap_or_else(|| "it failed".into());
                let what = if update { "updated" } else { "installed" };
                log::warn!("apps: {name} couldn't be {what}: {why}");
                let text = if matte_settings::error_details() {
                    format!("{name} couldn't be {what}: {why}")
                } else {
                    format!("{name} couldn't be {what}. Try again later.")
                };
                self.toast_with(text, 2, icon)
            }
        }
    }

    /// The job installing `id` now, if one is.
    fn job_of(&self, id: &str) -> Option<&Job> {
        self.installs
            .jobs
            .values()
            .find(|j| j.id.as_deref() == Some(id))
    }

    /// Apps being installed that aren't yet: their ids, oldest first.
    pub(super) fn pending_ids(&self) -> Vec<String> {
        let mut v = Vec::new();
        for j in self.installs.jobs.values() {
            if let Some(id) = &j.id {
                if self.apps.registry.get(id).is_none() && !v.contains(id) {
                    v.push(id.clone());
                }
            }
        }
        v
    }

    /// `id` is on Home only while it installs: it opens nothing yet.
    pub(super) fn is_pending(&self, id: &str) -> bool {
        self.apps.registry.get(id).is_none() && self.job_of(id).is_some()
    }

    /// A tile for Home: the app's own, or one made from its job; with the
    /// job's progress if one is installing it.
    pub(super) fn home_tile(&self, id: &str) -> Option<AppEntry> {
        let job = self.job_of(id);
        let mut tile = match self.apps.tiles.iter().find(|(t, _)| t == id) {
            Some((_, e)) => e.clone(),
            None => self.installs.tiles.get(&job?.job)?.clone(),
        };
        if let Some(j) = job {
            tile.installing = true;
            tile.progress = match j.state {
                matte_api::apps::State::Downloading if j.total > 0 => {
                    (j.downloaded as f32 / j.total as f32).clamp(0.0, 1.0)
                }
                matte_api::apps::State::Downloading | matte_api::apps::State::Queued => 0.0,
                _ => -1.0,
            };
        }
        Some(tile)
    }

    /// OK on a tile still installing.
    pub(super) fn pending_pressed(&mut self, id: &str) {
        let name = self.job_of(id).map(name_of).unwrap_or_default();
        self.flash(format!("{name} is being installed"), 1);
    }

    /// Up on a tile being moved: a sandboxed app's question.
    pub(super) fn move_uninstall(&mut self) {
        let Some(id) = self.home_ids.get(self.nav.home_app).cloned() else {
            return;
        };
        if !self.apps.registry.get(&id).is_some_and(|a| a.sandboxed) {
            return;
        }
        self.move_done(false);
        self.nav.home_moving = false;
        self.ask_uninstall(id);
    }

    pub(super) fn ask_uninstall(&mut self, id: String) {
        self.app_menu = Some(id);
        self.nav.dialog = Some(Dialog {
            kind: DialogKind::Uninstall,
            focus: UNINSTALL_CANCEL,
        });
        self.last_input = Instant::now();
    }

    pub(super) fn uninstall_content(&self) -> (String, String, Vec<DialogOption>) {
        let name = self
            .app_menu
            .as_ref()
            .and_then(|id| self.apps.registry.get(id))
            .map(|a| a.manifest.name.clone())
            .unwrap_or_default();
        (
            format!("Uninstall {name}?"),
            "What it keeps on the box goes with it.".into(),
            vec![
                DialogOption {
                    label: "Uninstall".into(),
                    danger: true,
                    ..Default::default()
                },
                DialogOption {
                    label: "Cancel".into(),
                    danger: false,
                    ..Default::default()
                },
            ],
        )
    }

    /// Uninstall the app asked about, by appd (it may stop it first: not
    /// on this thread). Home follows appd's news of it.
    pub(super) fn uninstall(&mut self) {
        let Some(id) = self.app_menu.take() else {
            return;
        };
        let name = self
            .apps
            .registry
            .get(&id)
            .map(|a| a.manifest.name.clone())
            .unwrap_or_else(|| id.clone());
        std::thread::spawn(move || {
            use matte_api::appd;
            let r = appd::call::<_, matte_api::Empty>(appd::UNINSTALL, &appd::Id { id });
            on_ui(move |s| match r {
                Ok(_) => s.toast(format!("{name} is uninstalled"), 0),
                Err(e) => {
                    let why = appd::reason(&e);
                    log::warn!("apps: {name} couldn't be uninstalled: {why}");
                    let what = format!("{name} couldn't be uninstalled");
                    s.toast(matte_settings::failure(what, why), 2)
                }
            });
        });
    }
}

/// The tile of an app not installed yet: its banner if appd fetched it,
/// else its colour and letters.
fn pending_tile(j: &Job, scale: f32) -> AppEntry {
    let img = j
        .banner
        .as_ref()
        .and_then(|p| matte_picture::open(std::path::Path::new(p)).ok())
        .map(|i| i.into_rgba8());
    let at = |size| {
        img.as_ref()
            .map(|i| {
                let i = matte_picture::cover_rgba(i, matte_picture::px(size, scale));
                matte_picture::rgba_image(matte_picture::rgba_buffer(&i))
            })
            .unwrap_or_default()
    };
    let name = name_of(j);
    let mono = j
        .mono
        .clone()
        .unwrap_or_else(|| name.chars().take(2).collect());
    AppEntry {
        name: name.into(),
        color: data::rgb(colour(j.color.as_deref())),
        icon: Default::default(),
        mono: mono.into(),
        has_picture: img.is_some(),
        picture: at(super::apps_view::HOME_TILE),
        grid_picture: Default::default(),
        installing: true,
        progress: 0.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_of_manifests() {
        assert_eq!(colour(Some("#204060")), 0x204060);
        assert_eq!(colour(Some("204060")), 0x3a3a3c);
        assert_eq!(colour(Some("#zz")), 0x3a3a3c);
        assert_eq!(colour(None), 0x3a3a3c);
    }
}
