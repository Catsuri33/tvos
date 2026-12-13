//! The install queue (decision 0060): every install, whoever asked for it,
//! is a job appd runs itself, one at a time, to the end, whether the app
//! that asked is still there or not. Jobs not ended are kept in
//! `<root>/jobs.json`: after a restart they start again from the beginning.
//! Ended ones are listed for an hour, so a store opened again learns how
//! its installs went.

use matte_api::appd::{Job, JobsReply};
use matte_api::apps::{self, State};
use matte_api::{rpc, Connection};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// The installer of what matte-appctl installs (the admin interface).
pub const SYSTEM: &str = "system";

/// How long an ended job stays listed.
const KEEP_ENDED: Duration = Duration::from_secs(3600);

/// A watcher that doesn't read its news within this is dropped: one slow
/// store doesn't hold up the others, or the installs.
const WRITE_TIMEOUT: Duration = Duration::from_secs(2);

/// What survives a restart: the request, not its progress.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    job: i64,
    installer: String,
    reference: String,
}

struct Entry {
    job: Job,
    ended: Option<Instant>,
    /// A failed job's error name (appd's interface), for the admin
    /// interface's Install to give it again.
    fault: Option<String>,
}

struct Watcher {
    conn: Connection,
    /// `None`: every job (the shell); else this installer's only.
    installer: Option<String>,
}

#[derive(Default)]
struct Inner {
    next: i64,
    entries: Vec<Entry>,
    watchers: Vec<Watcher>,
    /// Changes so far, for those waiting on one job.
    generation: u64,
}

pub struct Jobs {
    inner: Mutex<Inner>,
    changed: Condvar,
    path: PathBuf,
    /// Where banners fetched before the payload go (for Home).
    banners: PathBuf,
}

/// A job as its installer sees it.
pub fn for_app(j: &Job) -> apps::Job {
    apps::Job {
        job: j.job,
        reference: j.reference.clone(),
        id: j.id.clone(),
        name: j.name.clone(),
        version: j.version.clone(),
        state: j.state,
        downloaded: j.downloaded,
        total: j.total,
        error: j.error.clone(),
    }
}

fn new_job(job: i64, installer: &str, reference: &str) -> Job {
    Job {
        job,
        installer: installer.into(),
        reference: reference.into(),
        id: None,
        name: None,
        version: None,
        color: None,
        mono: None,
        banner: None,
        state: State::Queued,
        downloaded: 0,
        total: 0,
        error: None,
    }
}

impl Jobs {
    /// The queue as it was left: what hadn't ended is queued again.
    pub fn load(path: &Path, banners: &Path) -> Jobs {
        let saved: Vec<Saved> = std::fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let _ = std::fs::remove_dir_all(banners);
        let mut inner = Inner::default();
        for s in saved {
            log::info!("job {}: {} for {}, again", s.job, s.reference, s.installer);
            inner.next = inner.next.max(s.job);
            inner.entries.push(Entry {
                job: new_job(s.job, &s.installer, &s.reference),
                ended: None,
                fault: None,
            });
        }
        Jobs {
            inner: Mutex::new(inner),
            changed: Condvar::new(),
            path: path.to_path_buf(),
            banners: banners.to_path_buf(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn save(&self, inner: &Inner) {
        let saved: Vec<Saved> = inner
            .entries
            .iter()
            .filter(|e| e.ended.is_none())
            .map(|e| Saved {
                job: e.job.job,
                installer: e.job.installer.clone(),
                reference: e.job.reference.clone(),
            })
            .collect();
        let r = serde_json::to_vec_pretty(&saved)
            .map_err(|e| e.to_string())
            .and_then(|b| {
                matte_appstore::db::write_atomic(&self.path, &b).map_err(|e| e.to_string())
            });
        if let Err(e) = r {
            log::error!("{}: {e}", self.path.display());
        }
    }

    /// Where the banner of `job` goes.
    pub fn banner_path(&self, job: i64) -> PathBuf {
        self.banners.join(format!("{job}.png"))
    }

    /// Queue an install. The same request of the same installer, not
    /// ended yet, is the same job.
    pub fn add(&self, installer: &str, reference: &str) -> i64 {
        let mut inner = self.lock();
        if let Some(e) = inner.entries.iter().find(|e| {
            e.ended.is_none() && e.job.installer == installer && e.job.reference == reference
        }) {
            return e.job.job;
        }
        inner.next += 1;
        let job = new_job(inner.next, installer, reference);
        log::info!("job {}: {reference} for {installer}", job.job);
        inner.entries.push(Entry {
            job: job.clone(),
            ended: None,
            fault: None,
        });
        self.save(&inner);
        Self::announce(&mut inner, &job);
        inner.generation += 1;
        drop(inner);
        self.changed.notify_all();
        job.job
    }

    /// The next job to run, oldest first; waits for one.
    pub fn next_queued(&self) -> Job {
        let mut inner = self.lock();
        loop {
            if let Some(e) = inner.entries.iter().find(|e| e.job.state == State::Queued) {
                return e.job.clone();
            }
            inner = self.changed.wait(inner).unwrap_or_else(|e| e.into_inner());
        }
    }

    /// It failed: `fault` is the error's name, `reason` for the viewer.
    pub fn fail(&self, job: i64, fault: &str, reason: String) {
        self.change(job, Some(fault), |j| {
            j.state = State::Failed;
            j.error = Some(reason);
        });
    }

    /// Change a job, and tell those watching it.
    pub fn update(&self, job: i64, f: impl FnOnce(&mut Job)) {
        self.change(job, None, f)
    }

    fn change(&self, job: i64, fault: Option<&str>, f: impl FnOnce(&mut Job)) {
        let mut inner = self.lock();
        let Some(e) = inner.entries.iter_mut().find(|e| e.job.job == job) else {
            return;
        };
        f(&mut e.job);
        if let Some(name) = fault {
            e.fault = Some(name.to_string());
        }
        let ended = e.job.state.ended() && e.ended.is_none();
        if ended {
            e.ended = Some(Instant::now());
        }
        let j = e.job.clone();
        if ended {
            self.save(&inner);
        }
        Self::announce(&mut inner, &j);
        inner.generation += 1;
        drop(inner);
        self.changed.notify_all();
    }

    fn announce(inner: &mut Inner, j: &Job) {
        inner.watchers.retain_mut(|w| match &w.installer {
            None => rpc::reply(&mut w.conn, &JobsReply { jobs: vec![j.clone()] }, true, &[]).is_ok(),
            Some(i) if *i == j.installer => rpc::reply(
                &mut w.conn,
                &apps::JobsReply {
                    jobs: vec![for_app(j)],
                },
                true,
                &[],
            )
            .is_ok(),
            Some(_) => true,
        });
    }

    /// Ended jobs older than an hour go, with their banners.
    fn prune(&self, inner: &mut Inner) {
        let banners = &self.banners;
        inner.entries.retain(|e| match e.ended {
            Some(t) if t.elapsed() > KEEP_ENDED => {
                let _ = std::fs::remove_file(banners.join(format!("{}.png", e.job.job)));
                false
            }
            _ => true,
        });
    }

    /// Every job (`None`), or one installer's.
    pub fn list(&self, installer: Option<&str>) -> Vec<Job> {
        let mut inner = self.lock();
        self.prune(&mut inner);
        inner
            .entries
            .iter()
            .filter(|e| installer.is_none_or(|i| e.job.installer == i))
            .map(|e| e.job.clone())
            .collect()
    }

    /// `conn` asked for Jobs with "more": all of them now, then each
    /// change.
    pub fn watch(&self, mut conn: Connection, installer: Option<String>) {
        let _ = conn.stream().set_write_timeout(Some(WRITE_TIMEOUT));
        let mut inner = self.lock();
        self.prune(&mut inner);
        let all: Vec<Job> = inner
            .entries
            .iter()
            .filter(|e| installer.as_ref().is_none_or(|i| e.job.installer == *i))
            .map(|e| e.job.clone())
            .collect();
        let sent = match &installer {
            None => rpc::reply(&mut conn, &JobsReply { jobs: all }, true, &[]),
            Some(_) => rpc::reply(
                &mut conn,
                &apps::JobsReply {
                    jobs: all.iter().map(for_app).collect(),
                },
                true,
                &[],
            ),
        };
        if sent.is_ok() {
            inner.watchers.push(Watcher { conn, installer });
        }
    }

    /// Follow one job until it ends (the admin interface's Install):
    /// `on` hears each change. The end, with a failure's error name.
    pub fn follow(&self, job: i64, mut on: impl FnMut(&Job)) -> Option<(Job, Option<String>)> {
        let mut inner = self.lock();
        let mut seen = 0;
        loop {
            let e = inner.entries.iter().find(|e| e.job.job == job)?;
            let (j, fault) = (e.job.clone(), e.fault.clone());
            if inner.generation != seen {
                seen = inner.generation;
                if j.state.ended() {
                    return Some((j, fault));
                }
                drop(inner);
                on(&j);
                inner = self.lock();
                continue;
            }
            inner = self.changed.wait(inner).unwrap_or_else(|e| e.into_inner());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("matte-appd-jobs-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn jobs_not_ended_start_again_after_a_restart() {
        let d = tmp("restart");
        let jobs = Jobs::load(&d.join("jobs.json"), &d.join("banners"));
        let a = jobs.add("matte.store", "ghcr.io/o/a@sha256:aa");
        let b = jobs.add("matte.store", "ghcr.io/o/b@sha256:bb");
        assert_eq!(jobs.add("matte.store", "ghcr.io/o/a@sha256:aa"), a, "the same job");
        assert_ne!(jobs.add("com.other.store", "ghcr.io/o/a@sha256:aa"), a);
        jobs.update(a, |j| {
            j.state = State::Downloading;
            j.downloaded = 10;
        });
        jobs.update(b, |j| j.state = State::Done);
        assert_eq!(jobs.list(Some("matte.store")).len(), 2);
        assert_eq!(jobs.list(None).len(), 3);

        let again = Jobs::load(&d.join("jobs.json"), &d.join("banners"));
        let l = again.list(None);
        assert_eq!(l.len(), 2, "the ended one isn't kept: {l:?}");
        assert!(l.iter().all(|j| j.state == State::Queued && j.downloaded == 0));
        assert_eq!(again.next_queued().job, a, "oldest first");
        // Numbers aren't reused.
        assert!(again.add("matte.store", "ghcr.io/o/c@sha256:cc") > 3);
    }

    #[test]
    fn follow_ends_with_the_job() {
        let d = tmp("follow");
        let jobs = std::sync::Arc::new(Jobs::load(&d.join("jobs.json"), &d.join("banners")));
        let a = jobs.add(SYSTEM, "oci:/x:1.0.0");
        let j2 = jobs.clone();
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            j2.update(a, |j| j.state = State::Downloading);
            std::thread::sleep(Duration::from_millis(20));
            j2.fail(a, "org.matte.appd.v1.NotVerified", "no".into());
        });
        let mut states = Vec::new();
        let (end, fault) = jobs.follow(a, |j| states.push(j.state)).unwrap();
        t.join().unwrap();
        assert_eq!(end.state, State::Failed);
        assert_eq!(fault.as_deref(), Some("org.matte.appd.v1.NotVerified"));
        assert_eq!(end.error.as_deref(), Some("no"));
        assert!(states.contains(&State::Queued) || states.contains(&State::Downloading));
    }
}
