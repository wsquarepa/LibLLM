//! Adamantine Chat client binary: headless chat and CLI subcommands.

pub mod app;
pub mod cli;
mod data_dir;
pub mod edit;
pub mod import;
pub mod exit;
pub mod interactive;
pub mod legacy_migration;
pub mod paths;
pub mod recover;
mod sessionless;
pub mod time;
pub mod update;
pub mod validation;
pub mod version;
