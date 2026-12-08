//! Media core: the playback clock, frame pacing, and the video frame ring
//! shared by the player and the shell.
//!
//! The clock and pacing are where "how A/V behaves" is decided, so they are
//! plain, tested code here rather than buried in a player library.

pub mod cadence;
pub mod clock;
pub mod lang;
pub mod lyrics;
pub mod tags;
pub mod video;

pub use cadence::Cadence;
pub use clock::Clock;
