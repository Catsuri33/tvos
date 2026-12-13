//! A registry for tests: serves an OCI layout over plain HTTP on
//! 127.0.0.1, read-only, anonymous, enough of the distribution API for
//! [`Registry`](crate::Registry): manifests by tag or digest, blobs, and
//! the referrers API when `referrers` is on. Not for anything else.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

pub struct TestRegistry {
    pub host: String,
    /// Blob requests served, to check what was (not) downloaded.
    pub blob_requests: Arc<std::sync::Mutex<Vec<String>>>,
    pub requests: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
}

impl TestRegistry {
    /// Serve the layout at `dir` as every repository.
    pub fn start(dir: &Path, referrers: bool) -> TestRegistry {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let host = format!("127.0.0.1:{}", listener.local_addr().unwrap().port());
        let stop = Arc::new(AtomicBool::new(false));
        let blob_requests = Arc::new(std::sync::Mutex::new(Vec::new()));
        let requests = Arc::new(AtomicUsize::new(0));
        let (d, s, b, r) = (
            dir.to_path_buf(),
            stop.clone(),
            blob_requests.clone(),
            requests.clone(),
        );
        std::thread::spawn(move || {
            for conn in listener.incoming() {
                if s.load(Ordering::Relaxed) {
                    break;
                }
                if let Ok(c) = conn {
                    r.fetch_add(1, Ordering::Relaxed);
                    let _ = serve(c, &d, referrers, &b);
                }
            }
        });
        TestRegistry {
            host,
            blob_requests,
            requests,
            stop,
        }
    }
}

impl Drop for TestRegistry {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = TcpStream::connect(&self.host);
    }
}

fn index(dir: &Path) -> serde_json::Value {
    fs::read(dir.join("index.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn blob(dir: &Path, digest: &str) -> Option<(PathBuf, Vec<u8>)> {
    if !crate::valid_digest(digest) {
        return None;
    }
    let p = dir.join("blobs/sha256").join(&digest[7..]);
    fs::read(&p).ok().map(|b| (p, b))
}

fn serve(
    mut c: TcpStream,
    dir: &Path,
    referrers: bool,
    blobs: &std::sync::Mutex<Vec<String>>,
) -> std::io::Result<()> {
    let mut r = BufReader::new(c.try_clone()?);
    let mut line = String::new();
    r.read_line(&mut line)?;
    loop {
        let mut h = String::new();
        if r.read_line(&mut h)? == 0 || h == "\r\n" {
            break;
        }
    }
    let mut parts = line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let path = parts.next().unwrap_or("").split('?').next().unwrap_or("");
    let head = method == "HEAD";
    let reply = |c: &mut TcpStream, status: &str, ctype: &str, body: &[u8], extra: &str| {
        let hdr = format!(
            "HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\n{extra}Connection: close\r\n\r\n",
            body.len()
        );
        c.write_all(hdr.as_bytes())?;
        if !head {
            c.write_all(body)?;
        }
        Ok::<(), std::io::Error>(())
    };
    let not_found = br#"{"errors":[{"code":"MANIFEST_UNKNOWN","message":"not found"}]}"#;
    if path == "/v2/" || path == "/v2" {
        return reply(&mut c, "200 OK", "application/json", b"{}", "");
    }
    let Some(rest) = path.strip_prefix("/v2/") else {
        return reply(&mut c, "404 Not Found", "application/json", not_found, "");
    };
    if let Some((_, reference)) = rest.rsplit_once("/manifests/") {
        let digest = if reference.starts_with("sha256:") {
            Some(reference.to_string())
        } else {
            index(dir)["manifests"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|m| m["annotations"]["org.opencontainers.image.ref.name"] == reference)
                .and_then(|m| m["digest"].as_str().map(str::to_string))
        };
        return match digest.and_then(|d| blob(dir, &d).map(|b| (d, b.1))) {
            Some((d, body)) => {
                // Served as what it says it is: a manifest or an index.
                let v: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
                let media_type = v["mediaType"]
                    .as_str()
                    .unwrap_or(crate::OCI_MANIFEST)
                    .to_string();
                reply(
                    &mut c,
                    "200 OK",
                    &media_type,
                    &body,
                    &format!("Docker-Content-Digest: {d}\r\n"),
                )
            }
            None => reply(&mut c, "404 Not Found", "application/json", not_found, ""),
        };
    }
    if rest.ends_with("/tags/list") {
        let tags: Vec<String> = index(dir)["manifests"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|m| m["annotations"]["org.opencontainers.image.ref.name"].as_str())
            .map(str::to_string)
            .collect();
        let body = serde_json::to_vec(&serde_json::json!({ "name": "repo", "tags": tags }))
            .unwrap_or_default();
        return reply(&mut c, "200 OK", "application/json", &body, "");
    }
    if let Some((_, digest)) = rest.rsplit_once("/blobs/") {
        blobs.lock().unwrap().push(digest.to_string());
        return match blob(dir, digest) {
            Some((_, body)) => reply(&mut c, "200 OK", "application/octet-stream", &body, ""),
            None => reply(&mut c, "404 Not Found", "application/json", not_found, ""),
        };
    }
    if let Some((_, digest)) = rest.rsplit_once("/referrers/") {
        if !referrers {
            return reply(&mut c, "404 Not Found", "application/json", not_found, "");
        }
        let mut list = Vec::new();
        for m in index(dir)["manifests"].as_array().into_iter().flatten() {
            let Some(d) = m["digest"].as_str() else {
                continue;
            };
            let Some((_, b)) = blob(dir, d) else { continue };
            let v: serde_json::Value = serde_json::from_slice(&b).unwrap_or_default();
            if v["subject"]["digest"] == digest {
                list.push(serde_json::json!({
                    "mediaType": crate::OCI_MANIFEST,
                    "digest": d,
                    "size": b.len(),
                    "artifactType": v["artifactType"],
                }));
            }
        }
        let body = serde_json::to_vec(&serde_json::json!({
            "schemaVersion": 2,
            "mediaType": crate::OCI_INDEX,
            "manifests": list,
        }))
        .unwrap_or_default();
        return reply(&mut c, "200 OK", crate::OCI_INDEX, &body, "");
    }
    reply(&mut c, "404 Not Found", "application/json", not_found, "")
}
