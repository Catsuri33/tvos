//! Live TV channel providers: lineups, guides, tuning.

use super::*;

/// A live channel, as a channel provider publishes it (decision 0034).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct LiveChannel {
    /// Unique within the provider, and stable: favourites and the guide
    /// are kept by it.
    pub id: String,
    /// Its number on the provider's list ("1", "5.1"); the channels are
    /// listed by it. Empty: after the numbered ones, by name.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub number: String,
    pub name: String,
    /// The channel's logo: an absolute path the shell can read (PNG, JPEG
    /// or WebP), in the app's data folder or its own files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logo: Option<String>,
    /// What kind of channel it is ("News", "Sports"): the Live tab
    /// filters by them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<String>,
    pub source: ChannelSource,
}

/// Where a channel plays from.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum ChannelSource {
    /// Always this stream.
    Stream(LiveStream),
    /// Ask the provider each time it is tuned to (`ResolveChannel`): a
    /// token that expires, an address that changes. The provider is
    /// started without a screen for it if it isn't running.
    #[default]
    Resolve,
}

/// A live stream: an endless MPEG-TS over HTTP(S) for now.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct LiveStream {
    pub url: String,
    /// Sent with every request for it (credentials), as `PlayRequest`'s:
    /// never logged nor shown.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub headers: Vec<(String, String)>,
}

/// One programme on a channel.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Programme {
    /// When it starts and ends, in seconds since 1970 (UTC).
    pub start: i64,
    pub end: i64,
    pub title: String,
    /// The episode's own name.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub subtitle: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// "Film", "News", "Sports".
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub categories: Vec<String>,
    /// "S2 E4".
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub episode: String,
    /// Age rating ("12", "TV-PG").
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub rating: String,
    /// A picture of it, 16:9: an absolute path, as the channel's logo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
}

/// A channel of a provider, anywhere on the system.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ChannelRef {
    /// The provider's app id.
    pub provider: String,
    /// The channel's id within it.
    pub channel: String,
}
