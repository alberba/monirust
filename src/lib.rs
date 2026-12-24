//! Core of monirust: process sampling and grouping by application.
//!
//! Everything here is independent of the user interface: the window
//! (`src/main.rs`) and the command line (`src/bin/monirust-cli/`) both
//! build on it.

#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        reason = "tests touch their own folders; tests/processes.rs checks the rest"
    )
)]

pub mod abandoned;
pub mod app_names;
pub mod background;
pub mod bundle;
pub mod busiest;
pub mod candidates;
pub mod cleanup;
pub mod containers;
pub mod diff;
pub mod disk;
pub mod extensions;
pub mod format;
pub mod gpu;
pub mod group;
pub mod history;
pub mod known;
pub mod lang;
pub mod launch_control;
pub mod launch_items;
pub mod manual;
pub mod monitor;
pub mod naming;
pub mod nstat;
pub mod peaks;
pub mod plist;
pub mod project;
pub mod release_notes;
pub mod reopen;
pub mod signature;
pub mod startup;
pub mod sys;
pub mod terminate;
pub mod texts;
pub mod unknown;
pub mod update;
pub mod views;

#[cfg(test)]
mod test_folder;
#[cfg(test)]
mod test_support;
