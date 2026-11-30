//! Languages of audio and subtitle tracks: files name them with ISO 639
//! codes, two letters ("fr") or three ("fre", "fra"). One key per language
//! to compare them, and a name to show.

/// (ISO 639-1, ISO 639-2 codes, English name), the languages films and
/// series commonly carry.
const LANGUAGES: &[(&str, &[&str], &str)] = &[
    ("en", &["eng"], "English"),
    ("fr", &["fre", "fra"], "French"),
    ("de", &["ger", "deu"], "German"),
    ("es", &["spa"], "Spanish"),
    ("it", &["ita"], "Italian"),
    ("pt", &["por"], "Portuguese"),
    ("nl", &["dut", "nld"], "Dutch"),
    ("sv", &["swe"], "Swedish"),
    ("no", &["nor", "nob", "nno"], "Norwegian"),
    ("da", &["dan"], "Danish"),
    ("fi", &["fin"], "Finnish"),
    ("pl", &["pol"], "Polish"),
    ("cs", &["cze", "ces"], "Czech"),
    ("hu", &["hun"], "Hungarian"),
    ("ro", &["rum", "ron"], "Romanian"),
    ("el", &["gre", "ell"], "Greek"),
    ("tr", &["tur"], "Turkish"),
    ("ru", &["rus"], "Russian"),
    ("uk", &["ukr"], "Ukrainian"),
    ("ar", &["ara"], "Arabic"),
    ("he", &["heb"], "Hebrew"),
    ("hi", &["hin"], "Hindi"),
    ("th", &["tha"], "Thai"),
    ("vi", &["vie"], "Vietnamese"),
    ("id", &["ind"], "Indonesian"),
    ("ja", &["jpn"], "Japanese"),
    ("ko", &["kor"], "Korean"),
    ("zh", &["chi", "zho"], "Chinese"),
];

fn find(code: &str) -> Option<&'static (&'static str, &'static [&'static str], &'static str)> {
    let c = code.trim().to_ascii_lowercase();
    // "en-US", "pt-BR": the language part.
    let c = c.split(['-', '_']).next().unwrap_or("");
    LANGUAGES.iter().find(|(two, three, _)| *two == c || three.contains(&c))
}

/// One key per language, whatever code the file used: "fre", "fra" and
/// "fr" are all "fr". Unknown codes are kept, lower-cased.
pub fn key(code: &str) -> String {
    match find(code) {
        Some((two, _, _)) => two.to_string(),
        None => code.trim().to_ascii_lowercase(),
    }
}

/// Whether two codes name the same language (neither empty or "und").
pub fn same(a: &str, b: &str) -> bool {
    let (a, b) = (key(a), key(b));
    !a.is_empty() && a != "und" && a == b
}

/// The language's name ("French"); unknown codes upper-cased, None for an
/// empty or undetermined one.
pub fn name(code: &str) -> Option<String> {
    let c = code.trim();
    if c.is_empty() || c.eq_ignore_ascii_case("und") {
        return None;
    }
    Some(find(c).map(|l| l.2.to_string()).unwrap_or_else(|| c.to_ascii_uppercase()))
}

/// Whether a code looks like a language code at all (two or three letters,
/// a region allowed): for names like "Movie.fr.srt".
pub fn is_code(s: &str) -> bool {
    let base = s.split(['-', '_']).next().unwrap_or("");
    (2..=3).contains(&base.len()) && base.chars().all(|c| c.is_ascii_alphabetic()) && find(s).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes() {
        assert!(same("fre", "fr") && same("fra", "FR") && same("en-US", "eng"));
        assert!(!same("und", "und") && !same("", "") && !same("eng", "fre"));
        assert_eq!(name("ger").as_deref(), Some("German"));
        assert_eq!(name("tlh").as_deref(), Some("TLH"));
        assert_eq!(name("und"), None);
        assert!(is_code("fr") && is_code("pt-BR") && !is_code("forced") && !is_code("final"));
    }
}
