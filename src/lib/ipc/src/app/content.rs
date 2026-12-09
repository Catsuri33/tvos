//! What an app publishes to Home.

use super::*;

/// A row of titles an app publishes for Home.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Channel {
    /// Unique within the app.
    pub id: String,
    pub kind: ChannelKind,
    /// The row's heading on Home. Ignored for `Featured`.
    #[serde(default)]
    pub title: String,
    pub items: Vec<ContentItem>,
}

/// What a channel is: decides where Home shows it and in which order
/// (decision 0022).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ChannelKind {
    /// Full screen, in turn with the other featured titles.
    Featured,
    /// Titles the viewer started and didn't finish.
    ContinueWatching,
    /// The next episode of something being watched.
    UpNext,
    Trending,
    /// Anything else, under the app's own title.
    Other,
}

/// One title in a channel.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ContentItem {
    /// Unique within the channel.
    pub id: String,
    pub title: String,
    /// Under the title on its card ("S2 · E4", "MOVIES · Holidays").
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub subtitle: String,
    /// Opened when the viewer picks it (with the app that handles it).
    pub uri: String,
    /// Card picture, 16:9: an absolute path the shell can read (PNG, JPEG
    /// or WebP), in the app's data folder or its own files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    /// How much was watched, 0 to 1 (Continue watching).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<f32>,
    /// Featured only: what Home shows full screen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub featured: Option<FeaturedDetails>,
}

/// A featured title's details, as Home shows them (decision 0016).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct FeaturedDetails {
    /// "movie" or "series".
    pub kind: String,
    pub year: u32,
    #[serde(default)]
    pub genres: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_min: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seasons: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rating: Option<String>,
    pub overview: String,
    /// Full screen picture (absolute path, PNG, JPEG or WebP).
    pub backdrop: String,
    /// The title as a picture with a transparent background.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logo: Option<String>,
}
