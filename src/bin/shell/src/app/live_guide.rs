//! The guide's grid (decision 0034): channels down, time across, half an
//! hour a step. What a row shows in the window, and where focus goes.
//!
//! Focus is a time on a row: the programme on at that time is focused.
//! Left and Right go to the programme before or after; Up and Down keep
//! the time, so focus stays in the same column. There is nothing before
//! now (no catch-up): Left from the programme on now goes to the channel.

use matte_live::Programme;

/// A step of the time line.
pub const SLOT: i64 = 1800;
/// The time line on screen: two and a half hours.
pub const WINDOW: i64 = 5 * SLOT;
/// The guide doesn't go further ahead than this (what the shell keeps).
pub const HORIZON: i64 = matte_live::GUIDE_DAYS * 86400;

/// The half hour `t` is in.
pub fn floor_slot(t: i64) -> i64 {
    t - t.rem_euclid(SLOT)
}

/// A piece of a row: a programme (its index in the guide), or a stretch
/// nothing is known of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Block {
    pub start: i64,
    pub end: i64,
    pub programme: Option<usize>,
}

/// The row from `now` to the horizon: its programmes, and the gaps
/// between them, in order. The first starts at or before `now`.
pub fn blocks(guide: &[Programme], now: i64) -> Vec<Block> {
    let end = now + HORIZON;
    let mut out = Vec::new();
    let mut at = now;
    for (i, p) in guide.iter().enumerate() {
        if p.end <= at {
            continue;
        }
        if p.start >= end {
            break;
        }
        if p.start > at {
            out.push(Block {
                start: at,
                end: p.start,
                programme: None,
            });
        }
        out.push(Block {
            start: p.start.min(at),
            end: p.end,
            programme: Some(i),
        });
        at = p.end;
    }
    if at < end {
        out.push(Block {
            start: at,
            end,
            programme: None,
        });
    }
    out
}

/// The block on at `t` (the last one past the end).
pub fn at(blocks: &[Block], t: i64) -> usize {
    blocks
        .iter()
        .position(|b| t < b.end)
        .unwrap_or(blocks.len().saturating_sub(1))
}

/// Where focus is: on a row's channel, or a time on its programmes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Channel,
    At(i64),
}

/// Left (-1) or Right (1) from `focus` on a row of `blocks`, at `now`.
/// `None`: nowhere to go.
pub fn step(blocks: &[Block], focus: Focus, d: i32, now: i64) -> Option<Focus> {
    match (focus, d) {
        (Focus::Channel, d) if d > 0 => Some(Focus::At(now)),
        (Focus::Channel, _) => None,
        (Focus::At(t), d) => {
            let i = at(blocks, t);
            if d < 0 {
                if i == 0 || blocks[i].start <= now {
                    Some(Focus::Channel)
                } else {
                    Some(Focus::At(blocks[i - 1].start.max(now)))
                }
            } else {
                blocks.get(i + 1).map(|b| Focus::At(b.start))
            }
        }
    }
}

/// The time a focused block stands for on another row: its start, but
/// not before what is on screen.
pub fn anchor(blocks: &[Block], focus: Focus, window: i64, now: i64) -> Focus {
    match focus {
        Focus::Channel => Focus::Channel,
        Focus::At(t) => {
            let b = blocks[at(blocks, t)];
            Focus::At(b.start.max(window).max(now))
        }
    }
}

/// The window's start once focus is at `t`: as it was if the focused
/// programme starts in it, else moved by half hours to show it (never
/// before the half hour of `now`).
pub fn follow(window: i64, start: i64, now: i64) -> i64 {
    let first = floor_slot(now);
    let w = if start < window {
        floor_slot(start)
    } else if start >= window + WINDOW - SLOT {
        floor_slot(start) - SLOT
    } else {
        window
    };
    w.max(first)
}

/// A block as drawn: from its start or the window's, to its end or the
/// window's, in fractions of the window (0 to 1). `None` if it isn't in.
pub fn span(b: &Block, window: i64) -> Option<(f32, f32)> {
    let (from, to) = (b.start.max(window), b.end.min(window + WINDOW));
    (to > from).then(|| {
        (
            (from - window) as f32 / WINDOW as f32,
            (to - window) as f32 / WINDOW as f32,
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_765_000_000; // 05:46:40 UTC

    fn p(start: i64, end: i64) -> Programme {
        Programme {
            start,
            end,
            title: format!("{start}"),
            ..Default::default()
        }
    }

    #[test]
    fn rows_are_programmes_and_gaps() {
        let g = [p(NOW - 600, NOW + 600), p(NOW + 1200, NOW + 3000)];
        let b = blocks(&g, NOW);
        assert_eq!(
            b.iter().map(|b| b.programme).collect::<Vec<_>>(),
            [Some(0), None, Some(1), None]
        );
        assert_eq!(b[0].start, NOW - 600, "what is on started before");
        assert_eq!((b[1].start, b[1].end), (NOW + 600, NOW + 1200));
        assert_eq!(b[3].end, NOW + HORIZON);
        // Nothing known: one gap.
        assert_eq!(blocks(&[], NOW).len(), 1);
        // Over already: left out.
        assert_eq!(blocks(&[p(NOW - 900, NOW - 1)], NOW).len(), 1);
    }

    #[test]
    fn left_and_right_go_through_the_row_and_to_the_channel() {
        let g = [p(NOW - 600, NOW + 600), p(NOW + 600, NOW + 3000)];
        let b = blocks(&g, NOW);
        let f = Focus::At(NOW);
        let right = step(&b, f, 1, NOW).unwrap();
        assert_eq!(right, Focus::At(NOW + 600));
        assert_eq!(step(&b, right, -1, NOW), Some(Focus::At(NOW)));
        assert_eq!(
            step(&b, f, -1, NOW),
            Some(Focus::Channel),
            "nothing before now"
        );
        assert_eq!(step(&b, Focus::Channel, 1, NOW), Some(f));
        assert_eq!(step(&b, Focus::Channel, -1, NOW), None);
        // The last block is the gap to the horizon: nothing after it.
        let last = Focus::At(NOW + 3000);
        assert_eq!(step(&b, last, 1, NOW), None);
    }

    #[test]
    fn the_window_follows_focus_by_half_hours() {
        let w = floor_slot(NOW);
        assert_eq!(follow(w, NOW, NOW), w, "in it already");
        let later = w + WINDOW - 600;
        assert_eq!(follow(w, later, NOW), floor_slot(later) - SLOT);
        assert_eq!(follow(w + 3 * SLOT, w + SLOT, NOW), w + SLOT, "back");
        assert_eq!(follow(w, NOW - 4000, NOW), w, "never before now's");
    }

    #[test]
    fn up_and_down_keep_the_column() {
        let g = [p(NOW - 600, NOW + 7200)];
        let b = blocks(&g, NOW);
        let w = floor_slot(NOW);
        // A long programme on now: its column is now, not its start.
        assert_eq!(anchor(&b, Focus::At(NOW + 3600), w, NOW), Focus::At(NOW));
    }

    #[test]
    fn blocks_are_cut_to_the_window() {
        let w = floor_slot(NOW);
        let b = Block {
            start: w - 600,
            end: w + SLOT,
            programme: Some(0),
        };
        assert_eq!(span(&b, w), Some((0.0, 0.2)));
        let after = Block {
            start: w + WINDOW,
            end: w + WINDOW + 60,
            programme: None,
        };
        assert_eq!(span(&after, w), None);
    }
}
