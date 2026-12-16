//! Which system version a box takes (decision 0054).
//!
//! Releases are tagged with semver versions in the registry. A box follows
//! one channel:
//!
//! | Channel | Accepts                                   | Example                  |
//! |---------|-------------------------------------------|--------------------------|
//! | stable  | `X.Y.Z`                                   | `0.2.0`                  |
//! | beta    | stable, `X.Y.Z-beta.N`, `X.Y.Z-rc.N`      | `0.2.0-rc.1`             |
//! | nightly | beta, `X.Y.Z-nightly.YYYYMMDD`            | `0.3.0-nightly.20261213` |
//!
//! It takes the highest version its channel accepts, by semver precedence,
//! and only if that is higher than the one it runs: never a downgrade, so
//! moving from beta to stable waits for a stable release newer than what
//! is installed. Versions that failed their trial boot are skipped.
//!
//! Prerelease identifiers compare as text: `beta < nightly < rc`. Nightlies
//! are numbered as the *next* release (`0.3.0-nightly.*` once `0.2.0` is
//! out, `0.3.1-nightly.*` once `0.3.1-beta.0` is) so they sort above the
//! stable and the betas they follow.
//!
//! Moving tags (`latest`, `beta`) are for people browsing the registry; a
//! box never reads them, it computes the version itself.

use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::fmt;

/// A semver version, without build metadata (`+` can't be in an OCI tag).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub pre: Vec<Ident>,
}

/// One prerelease identifier.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Ident {
    Num(u64),
    Text(String),
}

impl Version {
    /// A semver 2.0 version (`1.2.3`, `1.2.3-rc.1`); no leading `v`, no
    /// build metadata, no leading zeros.
    pub fn parse(s: &str) -> Option<Version> {
        if s.len() > 128 {
            return None;
        }
        let (core, pre) = match s.split_once('-') {
            Some((c, p)) => (c, Some(p)),
            None => (s, None),
        };
        let mut nums = core.split('.').map(number);
        let (major, minor, patch) = (nums.next()??, nums.next()??, nums.next()??);
        if nums.next().is_some() {
            return None;
        }
        let pre = match pre {
            None => vec![],
            Some(p) => p.split('.').map(ident).collect::<Option<Vec<_>>>()?,
        };
        Some(Version {
            major,
            minor,
            patch,
            pre,
        })
    }

    pub fn is_stable(&self) -> bool {
        self.pre.is_empty()
    }

    /// What kind of release this is, by its prerelease part.
    pub fn kind(&self) -> Option<Kind> {
        match self.pre.as_slice() {
            [] => Some(Kind::Stable),
            [Ident::Text(t), Ident::Num(_)] if t == "beta" => Some(Kind::Beta),
            [Ident::Text(t), Ident::Num(_)] if t == "rc" => Some(Kind::Rc),
            [Ident::Text(t), Ident::Num(d)] if t == "nightly" && is_date(*d) => {
                Some(Kind::Nightly)
            }
            _ => None,
        }
    }
}

fn number(s: &str) -> Option<u64> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) || (s.len() > 1 && s.starts_with('0'))
    {
        return None;
    }
    s.parse().ok()
}

fn ident(s: &str) -> Option<Ident> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
        return None;
    }
    if s.bytes().all(|b| b.is_ascii_digit()) {
        return number(s).map(Ident::Num);
    }
    Some(Ident::Text(s.to_string()))
}

/// `YYYYMMDD`, roughly checked.
fn is_date(d: u64) -> bool {
    let (y, m, day) = (d / 10000, d / 100 % 100, d % 100);
    (2000..=9999).contains(&y) && (1..=12).contains(&m) && (1..=31).contains(&day)
}

impl Ord for Version {
    /// Semver precedence (semver.org, item 11).
    fn cmp(&self, o: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(o.major, o.minor, o.patch))
            .then_with(|| match (self.pre.is_empty(), o.pre.is_empty()) {
                (true, true) => Ordering::Equal,
                // A prerelease comes before its release.
                (true, false) => Ordering::Greater,
                (false, true) => Ordering::Less,
                (false, false) => {
                    for (a, b) in self.pre.iter().zip(&o.pre) {
                        let c = match (a, b) {
                            (Ident::Num(x), Ident::Num(y)) => x.cmp(y),
                            (Ident::Num(_), Ident::Text(_)) => Ordering::Less,
                            (Ident::Text(_), Ident::Num(_)) => Ordering::Greater,
                            (Ident::Text(x), Ident::Text(y)) => x.as_bytes().cmp(y.as_bytes()),
                        };
                        if c != Ordering::Equal {
                            return c;
                        }
                    }
                    self.pre.len().cmp(&o.pre.len())
                }
            })
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)?;
        for (i, p) in self.pre.iter().enumerate() {
            f.write_str(if i == 0 { "-" } else { "." })?;
            match p {
                Ident::Num(n) => write!(f, "{n}")?,
                Ident::Text(t) => f.write_str(t)?,
            }
        }
        Ok(())
    }
}

impl std::str::FromStr for Version {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        Version::parse(s).ok_or_else(|| format!("{s:?} is not a version"))
    }
}

impl Serialize for Version {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Version {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Version::parse(&s).ok_or_else(|| serde::de::Error::custom(format!("{s:?} is not a version")))
    }
}

/// The kinds of release, by prerelease part.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Stable,
    Beta,
    Rc,
    Nightly,
}

/// What a box follows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Channel {
    #[default]
    Stable,
    Beta,
    Nightly,
}

impl Channel {
    pub const ALL: [Channel; 3] = [Channel::Stable, Channel::Beta, Channel::Nightly];

    pub fn name(self) -> &'static str {
        match self {
            Channel::Stable => "stable",
            Channel::Beta => "beta",
            Channel::Nightly => "nightly",
        }
    }

    /// Whether a box on this channel may take `v`.
    pub fn accepts(self, v: &Version) -> bool {
        match (self, v.kind()) {
            (_, None) => false,
            (_, Some(Kind::Stable)) => true,
            (Channel::Stable, _) => false,
            (Channel::Beta, Some(k)) => matches!(k, Kind::Beta | Kind::Rc),
            (Channel::Nightly, Some(_)) => true,
        }
    }
}

impl std::str::FromStr for Channel {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        Channel::ALL
            .into_iter()
            .find(|c| c.name() == s)
            .ok_or_else(|| format!("{s:?} is not a channel (stable, beta, nightly)"))
    }
}

impl fmt::Display for Channel {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// The version to update to from `current`, among the registry's `tags`:
/// the highest the channel accepts, higher than `current`, not one that
/// failed before. Tags that aren't versions are ignored.
pub fn pick<'a>(
    tags: impl IntoIterator<Item = &'a str>,
    channel: Channel,
    current: &Version,
    failed: &[Version],
) -> Option<Version> {
    tags.into_iter()
        .filter_map(Version::parse)
        .filter(|v| channel.accepts(v) && v > current && !failed.contains(v))
        .max()
}

#[cfg(test)]
mod tests;
