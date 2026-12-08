//! A registry, through `oci-client` (the distribution protocol and its
//! token auth), anonymous: apps are public. One current-thread runtime per
//! [`Registry`], so callers stay blocking.

use super::*;
use futures_util::StreamExt;
use oci_client::client::{ClientConfig, ClientProtocol};
use oci_client::secrets::RegistryAuth;
use oci_client::{Client, Reference};
use std::time::Duration;

/// Accept only OCI image manifests: an app is never an index, and Docker
/// schema 2 is not an artifact.
const ACCEPT: &[&str] = &[OCI_MANIFEST];

pub struct Registry {
    reference: Reference,
    client: Client,
    rt: tokio::runtime::Runtime,
}

impl Registry {
    pub fn new(reference: &str, insecure: &[String]) -> Result<Self, Error> {
        let reference: Reference = reference
            .parse()
            .map_err(|e: oci_client::ParseError| Error::Reference(e.to_string()))?;
        if let Some(d) = reference.digest() {
            if !valid_digest(d) {
                return Err(Error::Reference(format!("unsupported digest {d}")));
            }
        }
        let config = ClientConfig {
            protocol: ClientProtocol::HttpsExcept(insecure.to_vec()),
            connect_timeout: Some(Duration::from_secs(10)),
            read_timeout: Some(Duration::from_secs(30)),
            max_concurrent_download: 1,
            ..Default::default()
        };
        // Not Client::new: it falls back to a default client, which panics
        // when it can't be built either. (Roots: the system's CA bundle,
        // ca-certificates in the image.)
        let client =
            Client::try_from(config).map_err(|e| Error::Io(format!("registry client: {e}")))?;
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        Ok(Self {
            reference,
            client,
            rt,
        })
    }

    fn at_digest(&self, digest: &str) -> Reference {
        Reference::with_digest(
            self.reference.registry().to_string(),
            self.reference.repository().to_string(),
            digest.to_string(),
        )
    }

    fn at_tag(&self, tag: &str) -> Reference {
        Reference::with_tag(
            self.reference.registry().to_string(),
            self.reference.repository().to_string(),
            tag.to_string(),
        )
    }

    fn pull(&self, r: &Reference, expect: Option<&str>) -> Result<Fetched, Error> {
        let (bytes, _server_digest) = self
            .rt
            .block_on(
                self.client
                    .pull_manifest_raw(r, &RegistryAuth::Anonymous, ACCEPT),
            )
            .map_err(map_err)?;
        fetched(bytes.to_vec(), expect)
    }
}

fn map_err(e: oci_client::errors::OciDistributionError) -> Error {
    use oci_client::errors::OciDistributionError as E;
    match &e {
        E::ImageManifestNotFoundError(_) => Error::NotFound(e.to_string()),
        E::ServerError { code: 404, .. } => Error::NotFound(e.to_string()),
        E::RegistryError { envelope, .. }
            if envelope
                .errors
                .iter()
                .any(|x| format!("{:?}", x.code).contains("Unknown")) =>
        {
            Error::NotFound(e.to_string())
        }
        _ => Error::Io(e.to_string()),
    }
}

impl Source for Registry {
    fn manifest(&mut self) -> Result<Fetched, Error> {
        let r = self.reference.clone();
        self.pull(&r, r.digest())
    }

    fn manifest_by_digest(&mut self, digest: &str) -> Result<Fetched, Error> {
        if !valid_digest(digest) {
            return Err(Error::Digest(format!("unsupported digest {digest:?}")));
        }
        self.pull(&self.at_digest(digest), Some(digest))
    }

    fn manifest_by_tag(&mut self, tag: &str) -> Result<Option<Fetched>, Error> {
        match self.pull(&self.at_tag(tag), None) {
            Ok(f) => Ok(Some(f)),
            Err(Error::NotFound(_)) => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn referrers(
        &mut self,
        digest: &str,
        artifact_type: &str,
    ) -> Result<Option<Vec<String>>, Error> {
        let r = self.at_digest(digest);
        match self
            .rt
            .block_on(self.client.pull_referrers(&r, Some(artifact_type)))
        {
            // The filter is a hint to the registry; the caller checks the
            // artifact type of what it then fetches.
            Ok(index) => Ok(Some(
                index
                    .manifests
                    .into_iter()
                    .map(|m| m.digest)
                    .filter(|d| valid_digest(d))
                    .collect(),
            )),
            // No referrers API (404) or anything else: the tag fallback.
            Err(e) => {
                log::debug!("referrers of {digest}: {e}");
                Ok(None)
            }
        }
    }

    fn blob_to(&mut self, digest: &str, size: u64, out: &mut dyn Write) -> Result<(), Error> {
        let mut c = Checked::new(out, digest, size)?;
        let r = self.at_digest(digest);
        self.rt.block_on(async {
            let mut s = self
                .client
                .pull_blob_stream(&r, digest)
                .await
                .map_err(map_err)?;
            if s.content_length.is_some_and(|l| l != size) {
                return Err(Error::Digest(format!(
                    "{digest}: the registry sends another size"
                )));
            }
            while let Some(chunk) = s.stream.next().await {
                c.write(&chunk?)?;
            }
            Ok::<(), Error>(())
        })?;
        c.finish()
    }

    fn describe(&self) -> String {
        self.reference.whole()
    }
}
