//! An app's release (decision 0029, docs/apps/package.md): the
//! `matte-package.toml` it publishes, and the package for this box in it.
//!
//! The stable channel finds the latest release without GitHub's API,
//! through `releases/latest/download/<file>`; that redirect follows the
//! latest release, so the package is fetched the same way, and its size
//! and SHA-256 tell if a newer release came in between. The prerelease
//! channel needs the API (`releases/latest` skips prereleases): one call.

use crate::install::Package;
use serde::Deserialize;
use std::time::Duration;

/// The `format` this store reads.
pub const FORMAT: u32 = 1;

/// The release file this store looks for.
pub const MANIFEST: &str = "matte-package.toml";

/// The largest package the store downloads, in bytes.
pub const MAX_SIZE: u64 = 256 << 20;

/// A release that can be installed.
#[derive(Debug, Clone, PartialEq)]
pub struct Release {
    pub version: String,
    /// The package for this box: its id and version are checked against
    /// the app's app.toml.
    pub package: Package,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawManifest {
    format: u32,
    id: String,
    version: String,
    #[serde(default)]
    packages: Vec<RawPackage>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPackage {
    arch: String,
    file: String,
    size: u64,
    sha256: String,
}

/// Read a release's `matte-package.toml`: the package for `arch`, its file
/// at `url_of(file)`. `id` is the app's, as its repository lists it.
pub fn parse(
    text: &str,
    id: &str,
    arch: &str,
    url_of: impl Fn(&str) -> String,
) -> Result<Release, String> {
    let format = toml::from_str::<toml::Table>(text)
        .map_err(|e| format!("its {MANIFEST} isn't valid ({})", e.message()))?
        .get("format")
        .and_then(|f| f.as_integer());
    if format.is_some_and(|f| f > FORMAT as i64) {
        return Err(format!("its package is a newer format: update Matte"));
    }
    let m: RawManifest = toml::from_str(text)
        .map_err(|e| format!("its {MANIFEST} isn't valid ({})", e.message()))?;
    if m.format != FORMAT {
        return Err(format!("its {MANIFEST} is format {}", m.format));
    }
    if m.id != id {
        return Err(format!("its release is {}, not {id}", m.id));
    }
    if crate::repo::version(&m.version).is_none() {
        return Err(format!("its version {} isn't a version", m.version));
    }
    let Some(p) = m.packages.iter().find(|p| p.arch == arch) else {
        return Err(format!("it has no package for this box ({arch})"));
    };
    if p.file.is_empty() || p.file.contains(['/', '\\']) || p.file.starts_with('.') {
        return Err(format!(
            "its package's file {} isn't a file of the release",
            p.file
        ));
    }
    if p.size == 0 || p.size > MAX_SIZE {
        return Err(format!("its package is larger than {} MiB", MAX_SIZE >> 20));
    }
    let sha256 = p.sha256.to_ascii_lowercase();
    if sha256.len() != 64 || !sha256.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err("its package's sha256 isn't a SHA-256".into());
    }
    Ok(Release {
        package: Package {
            id: Some(m.id),
            version: Some(m.version.clone()),
            url: url_of(&p.file),
            sha256,
            size: p.size,
        },
        version: m.version,
    })
}

fn client() -> matte_http::Client {
    matte_http::Client::new(Duration::from_secs(10), Duration::from_secs(30))
}

/// The latest release of `owner/repo`, for the app `id`.
pub fn latest(
    (owner, repo): &(String, String),
    id: &str,
    prerelease: bool,
) -> Result<Release, String> {
    let arch = std::env::consts::ARCH;
    let not_found = |e: matte_http::Error| match e {
        matte_http::Error::Status(404) => format!("{owner}/{repo} has no release with a {MANIFEST}"),
        e => format!("couldn't reach GitHub ({e})"),
    };
    if !prerelease {
        let base = format!("https://github.com/{owner}/{repo}/releases/latest/download/");
        let text = client()
            .get(&format!("{base}{MANIFEST}"), &Vec::new(), 64 << 10)
            .map_err(not_found)?;
        return parse(&String::from_utf8_lossy(&text), id, arch, |f| {
            format!("{base}{f}")
        });
    }
    #[derive(Deserialize)]
    struct ApiRelease {
        #[serde(default)]
        draft: bool,
        assets: Vec<ApiAsset>,
    }
    #[derive(Deserialize)]
    struct ApiAsset {
        name: String,
        browser_download_url: String,
    }
    let headers = vec![("Accept".into(), "application/vnd.github+json".into())];
    let json = client()
        .get(
            &format!("https://api.github.com/repos/{owner}/{repo}/releases?per_page=10"),
            &headers,
            2 << 20,
        )
        .map_err(|e| match e {
            matte_http::Error::Status(403 | 429) => {
                "GitHub refuses for now (too many requests): try again in an hour".into()
            }
            e => not_found(e),
        })?;
    let releases: Vec<ApiRelease> = serde_json::from_slice(&json)
        .map_err(|e| format!("GitHub's answer isn't a list of releases ({e})"))?;
    let release = releases
        .iter()
        .filter(|r| !r.draft)
        .find(|r| r.assets.iter().any(|a| a.name == MANIFEST))
        .ok_or_else(|| format!("{owner}/{repo} has no release with a {MANIFEST}"))?;
    let url = |name: &str| {
        release
            .assets
            .iter()
            .find(|a| a.name == name)
            .map(|a| a.browser_download_url.clone())
    };
    let text = client()
        .get(&url(MANIFEST).unwrap_or_default(), &Vec::new(), 64 << 10)
        .map_err(not_found)?;
    let r = parse(&String::from_utf8_lossy(&text), id, arch, |f| {
        url(f).unwrap_or_default()
    })?;
    if !r.package.url.starts_with("https://github.com/") {
        return Err(format!("its release has no file {}", r.package.url));
    }
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHA: &str = "e0d3f92a4b47daada88cb2e84ce4845184ef4d4226890645a53b0a71d14a9fe7";

    fn manifest(extra: &str) -> String {
        format!(
            "format = 1\nid = \"dev.dimmarr.jellyfin\"\nversion = \"0.1.0\"\n{extra}\n[[packages]]\narch = \"aarch64\"\nfile = \"a.tar.gz\"\nsize = 1\nsha256 = \"{SHA}\"\n\n[[packages]]\narch = \"x86_64\"\nfile = \"tvos-jellyfin-0.1.0-x86_64-linux-gnu.tar.gz\"\nsize = 6356095\nsha256 = \"{}\"\n",
            SHA.to_uppercase()
        )
    }

    #[test]
    fn picks_this_boxs_package() {
        let base = "https://github.com/DimMarr/tvos-jellyfin/releases/latest/download/";
        let r = parse(&manifest(""), "dev.dimmarr.jellyfin", "x86_64", |f| {
            format!("{base}{f}")
        })
        .unwrap();
        assert_eq!(r.version, "0.1.0");
        assert_eq!(
            r.package.url,
            format!("{base}tvos-jellyfin-0.1.0-x86_64-linux-gnu.tar.gz")
        );
        assert_eq!((r.package.size, r.package.sha256.as_str()), (6356095, SHA));
        assert_eq!(
            (r.package.id.as_deref(), r.package.version.as_deref()),
            (Some("dev.dimmarr.jellyfin"), Some("0.1.0"))
        );
    }

    #[test]
    fn refuses_what_doesnt_fit() {
        let url = |f: &str| f.to_string();
        let err = |text: &str, id: &str, arch: &str| parse(text, id, arch, url).unwrap_err();
        assert!(err(&manifest(""), "matte.other", "x86_64").contains("not matte.other"));
        assert!(err(&manifest(""), "dev.dimmarr.jellyfin", "riscv64")
            .contains("no package for this box"));
        assert!(
            err(&manifest("extra = 1"), "dev.dimmarr.jellyfin", "x86_64").contains("isn't valid")
        );
        assert!(err(
            &manifest("").replace("format = 1", "format = 2"),
            "dev.dimmarr.jellyfin",
            "x86_64"
        )
        .contains("update Matte"));
        let path = manifest("").replace("file = \"tvos-jellyfin", "file = \"../tvos-jellyfin");
        assert!(err(&path, "dev.dimmarr.jellyfin", "x86_64").contains("isn't a file"));
        let big = manifest("").replace("6356095", &(MAX_SIZE + 1).to_string());
        assert!(err(&big, "dev.dimmarr.jellyfin", "x86_64").contains("larger"));
        let sha = manifest("").replace(&SHA.to_uppercase(), "abc");
        assert!(err(&sha, "dev.dimmarr.jellyfin", "x86_64").contains("SHA-256"));
    }
}
