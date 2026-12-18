//! Core of monirust: process sampling and grouping by application.
//!
//! Everything here is independent of the user interface: the window
//! (`src/main.rs`) and the command line (`src/bin/monirust-cli.rs`) both
//! build on it.

pub mod abandoned;
pub mod bundle;
pub mod diff;
pub mod expansion;
pub mod format;
pub mod group;
pub mod monitor;
pub mod release_notes;
pub mod signature;
pub mod sys;

#[cfg(test)]
mod test_support;
