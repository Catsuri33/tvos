//! Lyrics, as files have them: plain lines, or LRC, where each starts with
//! the time it is sung at ("[00:43.13] In this farewell").

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    /// When it is sung, ms from the start; None: not known.
    pub at_ms: Option<u64>,
    pub text: String,
}

/// "mm:ss", "mm:ss.xx", "mm:ss:xx" in ms.
fn time(s: &str) -> Option<u64> {
    let (min, rest) = s.split_once(':')?;
    let (sec, frac) = rest.split_once(['.', ':']).unwrap_or((rest, ""));
    let digits = |s: &str| !s.is_empty() && s.len() <= 4 && s.bytes().all(|b| b.is_ascii_digit());
    if !digits(min) || !digits(sec) || !(frac.is_empty() || digits(frac)) {
        return None;
    }
    let ms: u64 = format!("{frac:0<3}").get(..3)?.parse().ok()?;
    Some((min.parse::<u64>().ok()? * 60 + sec.parse::<u64>().ok()?) * 1000 + ms)
}

/// Take the times within a line off ("<00:12.34>", one a word).
fn without_word_times(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find('<') {
        let end = rest[i..].find('>').map(|e| i + e);
        match end.filter(|e| time(&rest[i + 1..*e]).is_some()) {
            Some(e) => {
                out.push_str(&rest[..i]);
                rest = &rest[e + 1..];
            }
            None => {
                out.push_str(&rest[..=i]);
                rest = &rest[i + 1..];
            }
        }
    }
    out.push_str(rest);
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The lines of `text`, in the order they are sung when that is known.
pub fn parse(text: &str) -> Vec<Line> {
    let mut lines = Vec::new();
    let mut offset = 0i64;
    for raw in text.lines() {
        let mut rest = raw.trim();
        let mut times = Vec::new();
        let mut about = false;
        // "[00:10.00][01:20.00] a chorus": sung at each.
        while let Some((tag, after)) = rest.strip_prefix('[').and_then(|r| r.split_once(']')) {
            if let Some(t) = time(tag) {
                times.push(t);
            } else if let Some((k, v)) = tag.split_once(':').filter(|(k, _)| {
                [
                    "ar", "ti", "al", "au", "by", "re", "ve", "length", "offset", "la",
                ]
                .contains(&k.trim().to_ascii_lowercase().as_str())
            }) {
                // What the file is, not a line.
                about = true;
                if k.trim().eq_ignore_ascii_case("offset") {
                    offset = v.trim().parse().unwrap_or(0);
                }
            } else {
                break; // "[Chorus]"
            }
            rest = after.trim_start();
        }
        if about && rest.is_empty() {
            continue;
        }
        let text = without_word_times(rest);
        if times.is_empty() {
            lines.push(Line { at_ms: None, text });
            continue;
        }
        for t in times {
            lines.push(Line {
                at_ms: Some(t),
                text: text.clone(),
            });
        }
    }
    if lines.iter().any(|l| l.at_ms.is_some()) {
        // Lines without a time aren't sung.
        lines.retain(|l| l.at_ms.is_some());
        for l in &mut lines {
            // A positive offset shows them earlier.
            l.at_ms = l
                .at_ms
                .map(|t| (t as i64).saturating_sub(offset).max(0) as u64);
        }
        lines.sort_by_key(|l| l.at_ms);
    } else {
        let first = lines.iter().position(|l| !l.text.is_empty());
        let last = lines.iter().rposition(|l| !l.text.is_empty());
        match (first, last) {
            (Some(f), Some(l)) => lines = lines[f..=l].to_vec(),
            _ => lines.clear(),
        }
    }
    if lines.iter().all(|l| l.text.is_empty()) {
        lines.clear();
    }
    lines
}

/// The line sung at `ms`.
pub fn at(lines: &[Line], ms: u64) -> Option<usize> {
    lines.iter().rposition(|l| l.at_ms.is_some_and(|t| t <= ms))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(s: &str) -> Vec<(Option<u64>, String)> {
        parse(s).into_iter().map(|l| (l.at_ms, l.text)).collect()
    }

    #[test]
    fn timed_lyrics() {
        let s = "[ar:Linkin Park]\n[00:43.13] In this farewell\n[00:45.87] There's no blood\n[02:12.91]";
        let l = parse(s);
        assert_eq!(
            lines(s),
            [
                (Some(43_130), "In this farewell".into()),
                (Some(45_870), "There's no blood".into()),
                (Some(132_910), String::new()),
            ]
        );
        assert_eq!(at(&l, 0), None);
        assert_eq!(at(&l, 44_000), Some(0));
        assert_eq!(at(&l, 999_000), Some(2));
    }

    #[test]
    fn repeated_lines_offsets_and_word_times() {
        assert_eq!(
            lines("[offset:500]\n[01:00][00:10.5] <00:10.50>Oh <00:11.00>yes\n[00:20:25] Two <3"),
            [
                (Some(10_000), "Oh yes".into()),
                (Some(19_750), "Two <3".into()),
                (Some(59_500), "Oh yes".into()),
            ]
        );
    }

    #[test]
    fn plain_lyrics_keep_their_shape() {
        assert_eq!(
            lines("\n[Chorus]\nOne\n\nTwo\n\n"),
            [
                (None, "[Chorus]".into()),
                (None, "One".into()),
                (None, String::new()),
                (None, "Two".into()),
            ]
        );
        assert!(parse("").is_empty());
        assert!(parse("[00:01.00]\n[00:02.00] ").is_empty());
        // Odd ones don't trip it.
        parse("[[::]] <<>é> [99999:99] [1:é]");
    }
}
