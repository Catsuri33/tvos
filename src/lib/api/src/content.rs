//! `org.matte.content.v1` (api/org.matte.content.v1.varlink, decision 0040).

use serde::{Deserialize, Serialize};

pub const INTERFACE: &str = "org.matte.content.v1";
pub const PUBLISH: &str = "org.matte.content.v1.Publish";
pub const UNPUBLISH: &str = "org.matte.content.v1.Unpublish";

pub const ERROR_REFUSED: &str = "org.matte.content.v1.Refused";
pub const ERROR_BAD_PICTURE: &str = "org.matte.content.v1.BadPicture";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FeaturedKind {
    Movie,
    Series,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Featured {
    pub kind: FeaturedKind,
    pub year: i64,
    #[serde(default)]
    pub genres: Option<Vec<String>>,
    #[serde(default)]
    pub runtime_min: Option<i64>,
    #[serde(default)]
    pub seasons: Option<i64>,
    #[serde(default)]
    pub rating: Option<String>,
    pub overview: String,
    pub backdrop: String,
    #[serde(default)]
    pub logo: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Item {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub subtitle: Option<String>,
    pub uri: String,
    #[serde(default)]
    pub picture: Option<String>,
    #[serde(default)]
    pub progress: Option<f64>,
    #[serde(default)]
    pub featured: Option<Featured>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Featured,
    ContinueWatching,
    UpNext,
    Trending,
    Other,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Publish {
    pub id: String,
    pub kind: Kind,
    #[serde(default)]
    pub title: Option<String>,
    pub items: Vec<Item>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Unpublish {
    pub id: String,
}
