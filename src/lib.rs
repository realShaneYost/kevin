//! kevin: a terminal manager for background coding-agent sessions.
//!
//! The crate is a library plus two thin binaries (`kevin` and `fake-agent`),
//! so the tests in `tests/` can reach the internals.
#![forbid(unsafe_code)]

pub mod args;
pub mod cli;
pub mod config;
pub mod doctor;
pub mod error;
pub mod fake;
pub mod ipc;
pub mod logfile;
pub mod manager;
pub mod mcp;
pub mod paths;
pub mod report;
pub mod tui;
