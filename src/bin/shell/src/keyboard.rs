//! On-screen keyboard for text fields (the Wi-Fi password), driven by the
//! remote's D-pad. Layout and focus movement are pure and tested here; the
//! shell keeps the text and the Slint view draws `caps`.
//!
//! Five rows, ten units wide. Up/Down move to the key whose centre is
//! closest to the current one's; Left/Right stay in the row (no wrap).

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Char(char),
    /// Next letter in capitals (one-shot).
    Shift,
    /// Letters <-> symbols.
    Page,
    Space,
    Erase,
    /// Show or hide the text (passwords are hidden by default).
    Reveal,
    Done,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Letters,
    Symbols,
}

/// One key: what it does and its width in units.
pub type Cap = (Key, u8);

fn chars(s: &str) -> Vec<Cap> {
    s.chars().map(|c| (Key::Char(c), 1)).collect()
}

/// The rows for a page; letters in capitals while `shift` is on.
pub fn rows(page: Page, shift: bool) -> Vec<Vec<Cap>> {
    let letters = |s: &str| {
        if shift {
            chars(&s.to_uppercase())
        } else {
            chars(s)
        }
    };
    let mut out = match page {
        Page::Letters => vec![
            chars("1234567890"),
            letters("qwertyuiop"),
            {
                let mut r = letters("asdfghjkl");
                r.push((Key::Char('-'), 1));
                r
            },
            {
                let mut r = vec![(Key::Shift, 2)];
                r.extend(letters("zxcvbnm"));
                r.push((Key::Erase, 1));
                r
            },
        ],
        Page::Symbols => vec![
            chars("!@#$%^&*()"),
            chars("`~_=+[]{}|"),
            chars("\\:;\"'<>,/?"),
            {
                let mut r = vec![(Key::Char('.'), 1), (Key::Char(','), 1)];
                r.extend(chars("-@#!&?"));
                r.push((Key::Char('*'), 1));
                r.push((Key::Erase, 1));
                r
            },
        ],
    };
    out.push(vec![
        (Key::Page, 2),
        (Key::Space, 4),
        (Key::Reveal, 2),
        (Key::Done, 2),
    ]);
    out
}

/// The rows for an address: the characters it needs without leaving the
/// letters and digits, instead of a space.
pub fn address_rows(page: Page, shift: bool) -> Vec<Vec<Cap>> {
    let mut out = rows(page, shift);
    if let Some(last) = out.last_mut() {
        *last = vec![(Key::Page, 2)];
        last.extend(chars(".:/_"));
        last.extend([(Key::Reveal, 2), (Key::Done, 2)]);
    }
    out
}

/// Centre of key `col` in its row, in half units.
fn centre(row: &[Cap], col: usize) -> u32 {
    let start: u32 = row[..col].iter().map(|c| c.1 as u32).sum();
    start * 2 + row[col].1 as u32
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dir {
    Up,
    Down,
    Left,
    Right,
}

/// Move focus (row, col). Left and Right wrap round to the row's other
/// end; `None` above the top row, below the bottom one, or across a row
/// of one key.
pub fn step(rows: &[Vec<Cap>], (r, c): (usize, usize), dir: Dir) -> Option<(usize, usize)> {
    let len = rows[r].len();
    match dir {
        Dir::Left | Dir::Right if len < 2 => None,
        Dir::Left => Some((r, (c + len - 1) % len)),
        Dir::Right => Some((r, (c + 1) % len)),
        Dir::Up | Dir::Down => {
            let to = if dir == Dir::Up {
                r.checked_sub(1)?
            } else {
                r + 1
            };
            let target = rows.get(to)?;
            let x = centre(&rows[r], c);
            let col = (0..target.len()).min_by_key(|&i| centre(target, i).abs_diff(x))?;
            Some((to, col))
        }
    }
}

/// Keep focus on a key after the layout changed (page switch).
pub fn clamp(rows: &[Vec<Cap>], (r, c): (usize, usize)) -> (usize, usize) {
    let r = r.min(rows.len() - 1);
    (r, c.min(rows[r].len() - 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_row_is_ten_units() {
        for page in [Page::Letters, Page::Symbols] {
            for shift in [false, true] {
                for row in rows(page, shift)
                    .into_iter()
                    .chain(address_rows(page, shift))
                {
                    assert_eq!(
                        row.iter().map(|c| c.1 as u32).sum::<u32>(),
                        10,
                        "{page:?} {row:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn vertical_moves_keep_the_column() {
        let r = rows(Page::Letters, false);
        // 'e' (row 1, col 2) down -> 'd' (row 2, col 2).
        assert_eq!(step(&r, (1, 2), Dir::Down), Some((2, 2)));
        // 'n' (row 3, col 6) down -> Show under it; 'm' -> Join.
        assert_eq!(r[4][step(&r, (3, 6), Dir::Down).unwrap().1].0, Key::Reveal);
        assert_eq!(r[4][step(&r, (3, 7), Dir::Down).unwrap().1].0, Key::Done);
        // From the Space bar up -> a letter above its middle.
        let up = step(&r, (4, 1), Dir::Up).unwrap();
        assert!(
            matches!(r[up.0][up.1].0, Key::Char('x' | 'c')),
            "{:?}",
            r[up.0][up.1]
        );
        assert_eq!(step(&r, (0, 0), Dir::Up), None);
    }

    #[test]
    fn left_and_right_wrap_round_the_row() {
        let r = rows(Page::Letters, false);
        let last = r[1].len() - 1;
        // 'q' left -> the row's last key; that key right -> 'q'.
        assert_eq!(step(&r, (1, 0), Dir::Left), Some((1, last)));
        assert_eq!(step(&r, (1, last), Dir::Right), Some((1, 0)));
        // The bottom row too, Done right -> its first key.
        let end = r[4].len() - 1;
        assert_eq!(step(&r, (4, end), Dir::Right), Some((4, 0)));
        assert_eq!(step(&r, (1, 3), Dir::Right), Some((1, 4)));
    }

    #[test]
    fn shift_capitalises_letters_only() {
        let r = rows(Page::Letters, true);
        assert_eq!(r[1][0].0, Key::Char('Q'));
        assert_eq!(r[0][0].0, Key::Char('1'));
    }
}
