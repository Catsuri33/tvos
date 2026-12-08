//! Comparing what the viewer looks for with titles, as the system's search
//! does (docs/apps/search.md): accents, case and punctuation don't count.
//!
//! An app that asks a server doesn't need it. One that looks through titles
//! of its own can: its answers then follow the system's.

/// How well a title answers a query, the best first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Match {
    /// The title itself.
    Exact,
    /// The title starts with it.
    Start,
    /// A word of the title starts with it ("ring" in "The Ring").
    Word,
    /// Each of its words starts one of the title's, in any order.
    Words,
    /// It is somewhere in the title.
    Inside,
}

/// Below this many characters, a query isn't looked for inside words: it
/// is nearly everywhere.
const INSIDE_MIN: usize = 3;

/// `c` without its accent, as ASCII letters; `None`: left as it is.
fn plain(c: char) -> Option<&'static str> {
    Some(match c {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' => "a",
        'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' => "c",
        'ď' | 'đ' | 'ð' => "d",
        'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => "e",
        'ĝ' | 'ğ' | 'ġ' | 'ģ' => "g",
        'ĥ' | 'ħ' => "h",
        'ì' | 'í' | 'î' | 'ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ı' => "i",
        'ĵ' => "j",
        'ķ' => "k",
        'ĺ' | 'ļ' | 'ľ' | 'ł' => "l",
        'ñ' | 'ń' | 'ņ' | 'ň' => "n",
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ŏ' | 'ő' => "o",
        'ŕ' | 'ŗ' | 'ř' => "r",
        'ś' | 'ŝ' | 'ş' | 'š' | 'ș' => "s",
        'ţ' | 'ť' | 'ŧ' | 'ț' => "t",
        'ù' | 'ú' | 'û' | 'ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => "u",
        'ŵ' => "w",
        'ý' | 'ÿ' | 'ŷ' => "y",
        'ź' | 'ż' | 'ž' => "z",
        'æ' => "ae",
        'œ' => "oe",
        'ß' => "ss",
        'þ' => "th",
        _ => return None,
    })
}

/// `s` as it is compared: lowercase, without accents, its words (letters
/// and digits) apart by one space. "L'Été : Spider-Man" is "l ete spider
/// man".
pub fn fold(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut gap = false;
    for c in s.chars().flat_map(char::to_lowercase) {
        // An accent written as a character of its own.
        if ('\u{300}'..='\u{36f}').contains(&c) {
            continue;
        }
        if !c.is_alphanumeric() {
            gap = true;
            continue;
        }
        if std::mem::take(&mut gap) && !out.is_empty() {
            out.push(' ');
        }
        match plain(c) {
            Some(p) => out.push_str(p),
            None => out.push(c),
        }
    }
    out
}

/// How `title` answers `query`, both folded ([`fold`]); `None`: it doesn't.
pub fn matches(query: &str, title: &str) -> Option<Match> {
    if query.is_empty() {
        return None;
    }
    if title == query {
        return Some(Match::Exact);
    }
    if title.starts_with(query) {
        return Some(Match::Start);
    }
    if title
        .match_indices(query)
        .any(|(i, _)| title[..i].ends_with(' '))
    {
        return Some(Match::Word);
    }
    if query
        .split(' ')
        .all(|q| title.split(' ').any(|t| t.starts_with(q)))
    {
        return Some(Match::Words);
    }
    (query.chars().count() >= INSIDE_MIN && title.contains(query)).then_some(Match::Inside)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(query: &str, title: &str) -> Option<Match> {
        matches(&fold(query), &fold(title))
    }

    #[test]
    fn accents_case_and_punctuation_dont_count() {
        assert_eq!(fold("  L'Été : Spider-Man… "), "l ete spider man");
        assert_eq!(fold("Cœur & Straße"), "coeur strasse");
        // The accent as a character of its own.
        assert_eq!(fold("E\u{301}te\u{301}"), "ete");
        assert_eq!(fold("İstanbul"), "istanbul");
        // Other alphabets are kept.
        assert_eq!(fold("Тест 東京"), "тест 東京");
        assert_eq!(fold("!?"), "");
    }

    #[test]
    fn better_answers_come_first() {
        assert_eq!(m("amelie", "Amélie"), Some(Match::Exact));
        assert_eq!(m("ring", "Ringo"), Some(Match::Start));
        assert_eq!(m("ring", "The Ring"), Some(Match::Word));
        assert_eq!(m("rings lord", "The Lord of the Rings"), Some(Match::Words));
        assert_eq!(m("ring", "Spring"), Some(Match::Inside));
        assert!(Match::Exact < Match::Start && Match::Words < Match::Inside);
    }

    #[test]
    fn what_doesnt_answer() {
        assert_eq!(m("", "Anything"), None);
        assert_eq!(m("!", "Anything"), None);
        assert_eq!(m("alien", "Amélie"), None);
        // Two letters inside a word say nothing.
        assert_eq!(m("in", "Spring"), None);
        assert_eq!(m("sp", "Spring"), Some(Match::Start));
    }
}
