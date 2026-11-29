//! Media core: the playback clock, frame pacing, and probing.
//!
//! The clock and pacing are where "how A/V behaves" is decided, so they are
//! plain, tested code here rather than buried in a player library.

pub mod cadence;
pub mod clock;
pub mod probe;

pub use cadence::Cadence;
pub use clock::Clock;
