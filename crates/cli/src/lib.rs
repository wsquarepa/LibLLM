//! Adamantine Chat client binary: headless chat and CLI subcommands.

pub mod app;
pub mod cli;
mod data_dir;
pub mod edit;
pub mod exit;
pub mod import;
pub mod interactive;
pub mod legacy_migration;
mod os_reauth;
pub mod paths;
pub mod recover;
mod sessionless;
pub mod time;
pub mod update;
mod validation;
pub mod version;

/// An `anyhow` error with its causes, for a log field.
fn anyhow_chain(error: &anyhow::Error) -> String {
    format!("{error:#}")
}
