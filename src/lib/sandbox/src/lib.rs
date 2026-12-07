//! The app sandbox (decision 0037): the OCI runtime spec generated from a
//! manifest ([`spec::generate`], a pure function, golden-tested), its
//! seccomp profile, Landlock scoping, and crun.

pub mod crun;
pub mod landlock;
pub mod seccomp;
pub mod spec;

#[cfg(test)]
mod tests;
