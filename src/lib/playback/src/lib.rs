//! The Video Playback API: plays whatever it is told, with no user
//! interface (decision 0027).
//!
//! [`Playback`] takes `PlayerCommand`s (open a URI, play, pause, seek,
//! choose a track...) and says what happens with `PlayerEvent`s (opened,
//! frames ready in a ring, state, position, progress, errors, what the
//! display should do for the video). It understands the protocol of the
//! title (files, `http(s)` servers with headers), finds the pipeline
//! (GPU or software decoding, passthrough or PCM), keeps the clock, the
//! sound and its volume, and draws subtitles into the frames.
//!
//! What it doesn't do: show anything, own the display, or have an opinion
//! about controls. The Video Player API (the shell's player screen) is the
//! first user: it adds the controls, the panels and the app-facing `play`.

mod display;
mod engine;

pub use engine::{remove_stale_covers, summary, Playback};
