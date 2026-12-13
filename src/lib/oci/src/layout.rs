//! An OCI image layout directory (`oci-layout`, `index.json`,
//! `blobs/sha256/<hex>`), read and written.
//!
//! Tags are the `org.opencontainers.image.ref.name` annotation of
//! `index.json`'s entries. Referrers are found by reading every manifest
//! the index lists and keeping those whose `subject` matches.

use super::*;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

const REF_NAME: &str = "org.opencontainers.image.ref.name";

pub struct Layout {
    dir: PathBuf,
    tag: String,
    /// Set: an index is resolved to this board's manifest, as a registry
    /// does (otherwise a layout's tag is the manifest itself).
    board: Option<String>,
}

impl Layout {
    pub fn open(dir: &Path, tag: &str) -> Result<Self, Error> {
        let layout = fs::read_to_string(dir.join("oci-layout"))
            .map_err(|e| Error::NotFound(format!("{}: not an OCI layout ({e})", dir.display())))?;
        let v: serde_json::Value =
            serde_json::from_str(&layout).map_err(|e| Error::Io(e.to_string()))?;
        if v["imageLayoutVersion"] != "1.0.0" {
            return Err(Error::Io("unknown imageLayoutVersion".into()));
        }
        Ok(Self {
            dir: dir.to_path_buf(),
            tag: tag.to_string(),
            board: None,
        })
    }

    /// A new, empty layout (or the one already there).
    pub fn create(dir: &Path, tag: &str) -> Result<Self, Error> {
        fs::create_dir_all(dir.join("blobs/sha256"))?;
        if !dir.join("oci-layout").exists() {
            fs::write(dir.join("oci-layout"), r#"{"imageLayoutVersion":"1.0.0"}"#)?;
        }
        if !dir.join("index.json").exists() {
            fs::write(
                dir.join("index.json"),
                serde_json::to_string(&serde_json::json!({
                    "schemaVersion": 2,
                    "mediaType": OCI_INDEX,
                    "manifests": [],
                }))
                .unwrap_or_default(),
            )?;
        }
        Self::open(dir, tag)
    }

    fn blob_path(&self, digest: &str) -> Result<PathBuf, Error> {
        if !valid_digest(digest) {
            return Err(Error::Digest(format!("unsupported digest {digest:?}")));
        }
        Ok(self.dir.join("blobs/sha256").join(&digest[7..]))
    }

    /// Store a blob; returns its digest.
    pub fn put_blob(&self, bytes: &[u8]) -> Result<String, Error> {
        let d = digest(bytes);
        fs::write(self.blob_path(&d)?, bytes)?;
        Ok(d)
    }

    /// Store a manifest and list it in the index, under `tag` if given.
    pub fn put_manifest(&self, bytes: &[u8], tag: Option<&str>) -> Result<String, Error> {
        let d = self.put_blob(bytes)?;
        let path = self.dir.join("index.json");
        let mut index: serde_json::Value =
            serde_json::from_slice(&fs::read(&path)?).map_err(|e| Error::Io(e.to_string()))?;
        let list = index["manifests"]
            .as_array_mut()
            .ok_or_else(|| Error::Io("index.json has no manifests".into()))?;
        if let Some(t) = tag {
            list.retain(|m| m["annotations"][REF_NAME] != t);
        }
        let mut entry = serde_json::json!({
            "mediaType": OCI_MANIFEST,
            "digest": d,
            "size": bytes.len(),
        });
        if let Some(t) = tag {
            entry["annotations"] = serde_json::json!({ REF_NAME: t });
        }
        list.push(entry);
        fs::write(
            &path,
            serde_json::to_vec(&index).map_err(|e| Error::Io(e.to_string()))?,
        )?;
        Ok(d)
    }

    fn index(&self) -> Result<Vec<serde_json::Value>, Error> {
        let bytes = fs::read(self.dir.join("index.json"))?;
        if bytes.len() > MAX_MANIFEST_BYTES * 16 {
            return Err(Error::TooLarge("index.json".into()));
        }
        let v: serde_json::Value =
            serde_json::from_slice(&bytes).map_err(|e| Error::Io(e.to_string()))?;
        Ok(v["manifests"].as_array().cloned().unwrap_or_default())
    }

    fn read_manifest(&self, digest: &str) -> Result<Fetched, Error> {
        let path = self.blob_path(digest)?;
        let len = fs::metadata(&path)
            .map_err(|_| Error::NotFound(digest.to_string()))?
            .len();
        if len > MAX_MANIFEST_BYTES as u64 {
            return Err(Error::TooLarge(digest.to_string()));
        }
        fetched(fs::read(path)?, Some(digest))
    }
}

impl Source for Layout {
    fn manifest(&mut self) -> Result<Fetched, Error> {
        let tag = self.tag.clone();
        self.manifest_by_tag(&tag)?
            .ok_or_else(|| Error::NotFound(format!("{}:{tag}", self.dir.display())))
    }

    fn manifest_by_digest(&mut self, digest: &str) -> Result<Fetched, Error> {
        self.read_manifest(digest)
    }

    fn manifest_by_tag(&mut self, tag: &str) -> Result<Option<Fetched>, Error> {
        let entry = self
            .index()?
            .into_iter()
            .find(|m| m["annotations"][REF_NAME] == tag);
        let Some(d) = entry.and_then(|e| e["digest"].as_str().map(str::to_string)) else {
            return Ok(None);
        };
        let f = self.read_manifest(&d)?;
        let Some(board) = self.board.as_deref() else {
            return Ok(Some(f));
        };
        match crate::for_this_box(&f.bytes, std::env::consts::ARCH, Some(board))? {
            Some(d) => self.read_manifest(&d).map(Some),
            None => Ok(Some(f)),
        }
    }

    fn set_board(&mut self, board: &str) {
        self.board = Some(board.to_string());
    }

    fn tags(&mut self) -> Result<Vec<String>, Error> {
        Ok(self
            .index()?
            .iter()
            .filter_map(|m| m["annotations"][REF_NAME].as_str().map(str::to_string))
            .collect())
    }

    fn referrers(
        &mut self,
        digest: &str,
        artifact_type: &str,
    ) -> Result<Option<Vec<String>>, Error> {
        let mut out = Vec::new();
        for e in self.index()? {
            let Some(d) = e["digest"].as_str() else {
                continue;
            };
            let Ok(m) = self.read_manifest(d) else {
                continue;
            };
            let Ok(v) = serde_json::from_slice::<serde_json::Value>(&m.bytes) else {
                continue;
            };
            if v["subject"]["digest"] == digest && v["artifactType"] == artifact_type {
                out.push(m.digest);
            }
        }
        Ok(Some(out))
    }

    fn blob_to(&mut self, digest: &str, size: u64, out: &mut dyn Write) -> Result<(), Error> {
        let mut f = fs::File::open(self.blob_path(digest)?)
            .map_err(|_| Error::NotFound(digest.to_string()))?;
        let mut c = Checked::new(out, digest, size)?;
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let n = f.read(&mut buf)?;
            if n == 0 {
                break;
            }
            c.write(&buf[..n])?;
        }
        c.finish()
    }

    fn describe(&self) -> String {
        format!("oci:{}:{}", self.dir.display(), self.tag)
    }
}
