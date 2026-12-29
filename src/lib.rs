//! kevin: a terminal manager for background coding-agent sessions.
//!
//! The crate is a library plus two thin binaries (`kevin` and `fake-agent`),
//! so the tests in `tests/` can reach the internals.
#![forbid(unsafe_code)]

pub mod args;
pub mod config;
pub mod error;
pub mod fake;
pub mod logfile;
pub mod manager;
pub mod paths;
