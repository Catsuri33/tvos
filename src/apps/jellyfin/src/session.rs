//! The session in the app's data folder: readable by its owner only (it
//! holds the access token), written whole or not at all.

use crate::api::{Account, Server, Session};
use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

impl Session {
    /// The saved one, or a new one (a missing or damaged file).
    pub fn load(path: &Path) -> Self {
        match std::fs::read(path) {
            Ok(b) => match serde_json::from_slice(&b) {
                Ok(s) => return s,
                Err(e) => log::warn!("jellyfin: {}: {e}; sign in again", path.display()),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => log::warn!("jellyfin: {}: {e}", path.display()),
        }
        Self {
            device_id: device_id(),
            server: None,
            user: None,
            others: vec![],
        }
    }

    /// Use `server`, the one in use kept aside with its sign-in. A server
    /// already known comes back with its own.
    pub fn use_server(&mut self, server: Server) {
        if self.server.as_ref().is_some_and(|s| s.url == server.url) {
            self.server = Some(server);
            return;
        }
        let user = match self.others.iter().position(|a| a.server.url == server.url) {
            Some(i) => self.others.remove(i).user,
            None => None,
        };
        let user = std::mem::replace(&mut self.user, user);
        if let Some(server) = self.server.replace(server) {
            self.others.insert(0, Account { server, user });
        }
    }

    /// Forget the server in use; the one used before it, if any, is next.
    pub fn remove_server(&mut self) {
        (self.server, self.user) = match self.others.is_empty() {
            true => (None, None),
            false => {
                let a = self.others.remove(0);
                (Some(a.server), a.user)
            }
        };
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let data = serde_json::to_vec_pretty(self)?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        // Made afresh, so its mode is ours.
        let _ = std::fs::remove_file(&tmp);
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)?;
        f.write_all(&data)?;
        f.sync_all()?;
        std::fs::rename(&tmp, path)?;
        if let Some(d) = path.parent().and_then(|d| std::fs::File::open(d).ok()) {
            let _ = d.sync_all();
        }
        Ok(())
    }
}

/// 32 random hexadecimal digits.
pub fn device_id() -> String {
    let mut b = [0u8; 16];
    if let Err(e) = std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut b)) {
        log::warn!("jellyfin: /dev/urandom: {e}");
    }
    b.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::User;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn servers_keep_their_sign_in() {
        let server = |u: &str| Server {
            url: u.into(),
            name: u.into(),
        };
        let user = |n: &str| {
            Some(User {
                id: "ab".into(),
                name: n.into(),
                token: "t".into(),
            })
        };
        // A file from before there were several.
        let mut s: Session = serde_json::from_str(r#"{"device_id":"d","server":{"url":"a","name":"a"},"user":{"id":"ab","name":"ana","token":"t"}}"#).unwrap();
        s.use_server(server("b"));
        assert_eq!((s.user.clone(), s.others.len()), (None, 1));
        s.user = user("bob");
        s.use_server(server("a"));
        assert_eq!(
            (s.user.clone(), s.others.len()),
            (
                user("ana").map(|u| User {
                    id: "ab".into(),
                    ..u
                }),
                1
            )
        );
        s.use_server(server("a"));
        assert_eq!(s.others.len(), 1, "the same one again");
        s.remove_server();
        assert_eq!(
            (
                s.server.clone().unwrap().url.as_str(),
                s.user.clone().unwrap().name.as_str()
            ),
            ("b", "bob")
        );
        s.remove_server();
        assert!(s.server.is_none() && s.user.is_none());
    }

    #[test]
    fn saved_privately_and_read_back() {
        let dir = std::env::temp_dir().join(format!("tvos-jellyfin-{}", std::process::id()));
        let path = dir.join("jellyfin.json");
        let mut s = Session::load(&path);
        assert_eq!((s.device_id.len(), &s.server), (32, &None));
        s.server = Some(Server {
            url: "http://nas:8096".into(),
            name: "Den".into(),
        });
        s.user = Some(User {
            id: "ab".into(),
            name: "Ana".into(),
            token: "t".into(),
        });
        s.save(&path).unwrap();
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert!(Session::load(&path) == s);
        std::fs::write(&path, "{").unwrap();
        assert_eq!(
            Session::load(&path).user,
            None,
            "a damaged file: signed out"
        );
        let _ = std::fs::remove_dir_all(dir);
    }
}
