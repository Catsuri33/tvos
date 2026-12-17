//! What bridged knows: whether it listens, who is being asked about, the
//! computers allowed always, the shells open.

use std::collections::HashMap;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use matte_ipc::{BridgeAsk, BridgeComputer, BridgeResponse, BridgeSession, BridgeStatus, Publisher};
use serde::{Deserialize, Serialize};

/// After a computer was refused (or nobody answered), its address can't
/// ask again for this long: nobody on the network can keep the TV asking.
pub const REFUSED_FOR: Duration = Duration::from_secs(30);

pub struct Shared {
    state: Mutex<State>,
    pub publisher: Publisher,
}

pub struct State {
    pub dir: PathBuf,
    /// The box's key's fingerprint.
    pub fingerprint: String,
    /// The setting, as last read.
    pub enabled: bool,
    pub port: u16,
    pub listening: bool,
    pub error: Option<String>,
    /// Bumped to stop the listener (the setting changed).
    pub listen_gen: u64,
    pub asking: Option<Asking>,
    next_id: u64,
    pub computers: Vec<BridgeComputer>,
    pub sessions: Vec<Session>,
    refused: HashMap<IpAddr, Instant>,
}

pub struct Asking {
    pub ask: BridgeAsk,
    /// The viewer's answer once given: (allow, remember).
    pub answer: Option<(bool, bool)>,
}

pub struct Session {
    pub id: u64,
    pub info: BridgeSession,
    /// Set to end it (the bridge turned off, its computer forgotten).
    pub stop: Arc<AtomicBool>,
}

#[derive(Default, Serialize, Deserialize)]
struct ComputersFile {
    #[serde(default)]
    computer: Vec<BridgeComputer>,
}

fn computers_path(dir: &Path) -> PathBuf {
    dir.join("computers.toml")
}

pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

impl Shared {
    pub fn new(dir: PathBuf, fingerprint: String) -> Arc<Self> {
        let computers = match std::fs::read_to_string(computers_path(&dir)) {
            Ok(text) => match toml::from_str::<ComputersFile>(&text) {
                Ok(f) => f.computer,
                Err(e) => {
                    log::warn!("computers.toml: {e}; no computer is allowed always");
                    vec![]
                }
            },
            Err(_) => vec![],
        };
        Arc::new(Self {
            state: Mutex::new(State {
                dir,
                fingerprint,
                enabled: false,
                port: matte_bridge::DEFAULT_PORT,
                listening: false,
                error: None,
                listen_gen: 0,
                asking: None,
                next_id: 1,
                computers,
                sessions: vec![],
                refused: HashMap::new(),
            }),
            publisher: Publisher::new(),
        })
    }

    pub fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Tell the subscribers (the shell, Settings).
    pub fn publish(&self, s: &State) {
        self.publisher.publish(&BridgeResponse::Status(s.status()));
    }
}

impl State {
    pub fn status(&self) -> BridgeStatus {
        BridgeStatus {
            listening: self.listening,
            port: self.port,
            error: self.error.clone(),
            fingerprint: matte_bridge::keys::short(&self.fingerprint),
            asking: self.asking.as_ref().map(|a| a.ask.clone()),
            computers: self.computers.clone(),
            sessions: self.sessions.iter().map(|s| s.info.clone()).collect(),
        }
    }

    pub fn next_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    pub fn remembered(&self, fingerprint: &str) -> bool {
        self.computers.iter().any(|c| c.fingerprint == fingerprint)
    }

    /// A remembered computer connected again: its name and time updated.
    pub fn seen(&mut self, fingerprint: &str, name: &str) {
        if let Some(c) = self
            .computers
            .iter_mut()
            .find(|c| c.fingerprint == fingerprint)
        {
            c.name = name.into();
            c.last_seen = now();
        }
        self.save();
    }

    pub fn remember(&mut self, fingerprint: &str, name: &str) {
        self.computers.retain(|c| c.fingerprint != fingerprint);
        self.computers.push(BridgeComputer {
            name: name.into(),
            fingerprint: fingerprint.into(),
            last_seen: now(),
        });
        self.save();
    }

    /// Forget a computer and end its shells; whether it was there.
    pub fn forget(&mut self, fingerprint: &str) -> bool {
        let before = self.computers.len();
        self.computers.retain(|c| c.fingerprint != fingerprint);
        for s in self
            .sessions
            .iter()
            .filter(|s| s.info.fingerprint == fingerprint)
        {
            s.stop.store(true, Ordering::Relaxed);
        }
        let found = self.computers.len() != before;
        if found {
            self.save();
        }
        found
    }

    /// Seconds before `ip` may ask again, if it was refused lately.
    pub fn refused_wait(&mut self, ip: IpAddr) -> Option<u64> {
        self.refused.retain(|_, t| t.elapsed() < REFUSED_FOR);
        self.refused
            .get(&ip)
            .map(|t| REFUSED_FOR.saturating_sub(t.elapsed()).as_secs().max(1))
    }

    pub fn refused(&mut self, ip: IpAddr) {
        self.refused.insert(ip, Instant::now());
    }

    /// The bridge turned off: every shell ends, nobody is asked anymore.
    pub fn stop_all(&mut self) {
        for s in &self.sessions {
            s.stop.store(true, Ordering::Relaxed);
        }
        if let Some(a) = self.asking.as_mut() {
            a.answer.get_or_insert((false, false));
        }
    }

    fn save(&self) {
        let file = ComputersFile {
            computer: self.computers.clone(),
        };
        let path = computers_path(&self.dir);
        let tmp = path.with_extension("new");
        let r = toml::to_string(&file)
            .map_err(|e| e.to_string())
            .and_then(|t| std::fs::write(&tmp, t).map_err(|e| e.to_string()))
            .and_then(|()| std::fs::rename(&tmp, &path).map_err(|e| e.to_string()));
        if let Err(e) = r {
            log::warn!("{}: can't save ({e})", path.display());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computers_are_kept_and_forgotten() {
        let dir = std::env::temp_dir().join(format!("matte-bridged-state-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let shared = Shared::new(dir.clone(), "box".into());
        {
            let mut s = shared.lock();
            s.remember("aa", "laptop");
            s.remember("bb", "desktop");
            s.remember("aa", "laptop 2");
            assert_eq!(s.computers.len(), 2);
        }
        let again = Shared::new(dir.clone(), "box".into());
        let mut s = again.lock();
        assert!(s.remembered("aa") && s.remembered("bb"));
        assert_eq!(s.computers[1].name, "laptop 2");
        let stop = Arc::new(AtomicBool::new(false));
        s.sessions.push(Session {
            id: 1,
            info: BridgeSession {
                name: "x".into(),
                address: "10.0.0.2".into(),
                fingerprint: "aa".into(),
                since: 0,
            },
            stop: stop.clone(),
        });
        assert!(s.forget("aa"));
        assert!(stop.load(Ordering::Relaxed));
        assert!(!s.forget("aa"));
        drop(s);
        assert!(!Shared::new(dir.clone(), "box".into()).lock().remembered("aa"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_refused_address_waits() {
        let shared = Shared::new(std::env::temp_dir(), "box".into());
        let mut s = shared.lock();
        let ip: IpAddr = "10.0.0.9".parse().unwrap();
        assert_eq!(s.refused_wait(ip), None);
        s.refused(ip);
        assert!(s.refused_wait(ip).is_some_and(|w| w <= 30));
        assert_eq!(s.refused_wait("10.0.0.8".parse().unwrap()), None);
    }
}
