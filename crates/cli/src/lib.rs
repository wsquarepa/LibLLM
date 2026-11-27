//! Adamantine Chat client binary: headless chat and CLI subcommands.

pub mod app;
pub mod cli;
pub mod edit;
pub mod import;
pub mod interactive;
pub mod legacy_migration;
pub mod paths;
pub mod recover;
mod sessionless_sampling;
pub mod time;
pub mod update;
pub mod validation;
pub mod version;
