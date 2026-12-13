//! Backup and recovery library for Adamantine Chat database snapshots.

#![deny(clippy::print_stdout, clippy::print_stderr)]

pub mod crypto;
pub mod diff;
pub mod error;
pub mod export;
pub mod format;
pub mod hash;
pub mod index;
pub mod kill_point;
pub mod migrations;
pub mod rekey;
pub mod restore;
pub mod retention;
pub mod snapshot;
pub mod verify;

pub use adamantine_core::config::BackupConfig;
pub use error::BackupError;

#[cfg(test)]
mod test_support;
