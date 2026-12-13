//! Searching the apps of every repository: what the viewer typed against
//! an app's name, summary, description, categories, id and repository.

use crate::repo::StoreApp;

/// The words searched for, lowercase; none when `query` is blank.
pub fn terms(query: &str) -> Vec<String> {
    query.split_whitespace().map(str::to_lowercase).collect()
}

/// How well `a`, listed by `repository`, matches `terms`: `None` when one
/// of them is nowhere, else lower is better (0: its name starts with the
/// query, 1: a word of its name starts with each term, 2: its name holds
/// them all, 3: found elsewhere).
pub fn rank(a: &StoreApp, repository: &str, terms: &[String]) -> Option<u8> {
    let name = a.name.to_lowercase();
    let words: Vec<&str> = name
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let rest = [
        a.summary.as_str(),
        a.description.as_str(),
        a.id.as_str(),
        repository,
    ]
    .into_iter()
    .chain(a.categories.iter().map(String::as_str))
    .collect::<Vec<_>>()
    .join("\n")
    .to_lowercase();
    if !terms
        .iter()
        .all(|t| name.contains(t.as_str()) || rest.contains(t.as_str()))
    {
        return None;
    }
    Some(if name.starts_with(&terms.join(" ")) {
        0
    } else if terms
        .iter()
        .all(|t| words.iter().any(|w| w.starts_with(t.as_str())))
    {
        1
    } else if terms.iter().all(|t| name.contains(t.as_str())) {
        2
    } else {
        3
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repo::Source;

    fn app(id: &str, name: &str, summary: &str, categories: &[&str]) -> StoreApp {
        StoreApp {
            id: id.into(),
            source: Source::Oci(format!("ghcr.io/o/{id}")),
            name: name.into(),
            summary: summary.into(),
            description: String::new(),
            color: "#000000".into(),
            mono: String::new(),
            icon: None,
            screenshots: Vec::new(),
            categories: categories.iter().map(|c| c.to_string()).collect(),
            prerelease: false,
            min_os: None,
        }
    }

    #[test]
    fn blank_is_no_terms() {
        assert!(terms("  \t ").is_empty());
        assert_eq!(terms(" Jelly  FIN "), ["jelly", "fin"]);
    }

    #[test]
    fn ranks_the_name_first() {
        let jellyfin = app("dev.dimmarr.jellyfin", "Jellyfin", "Your media server", &[]);
        let player = app(
            "org.example.player",
            "Open Player",
            "Plays Jellyfin too",
            &["video"],
        );
        let t = terms("jelly");
        assert_eq!(rank(&jellyfin, "Matte", &t), Some(0));
        assert_eq!(rank(&player, "Matte", &t), Some(3));
        assert_eq!(rank(&player, "Matte", &terms("play")), Some(1));
        assert_eq!(rank(&player, "Matte", &terms("layer")), Some(2));
    }

    #[test]
    fn every_term_is_found_somewhere() {
        let player = app(
            "org.example.player",
            "Open Player",
            "Plays things",
            &["video"],
        );
        assert_eq!(rank(&player, "Matte", &terms("VIDEO player")), Some(3));
        assert_eq!(rank(&player, "Example repo", &terms("example")), Some(3));
        assert_eq!(rank(&player, "Matte", &terms("player music")), None);
    }
}
