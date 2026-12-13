//! The CLI integration suite, linked as one test binary so a change relinks one executable
//! instead of one per file. Each module is a former standalone test file.

mod common;

mod attachments;
mod business_logic;
mod characters;
mod cli;
mod configuration;
mod content;
mod danger_subprocess;
mod data_dir_migration;
mod db_subcommand;
#[cfg(unix)]
mod edit;
mod file_summary;
mod group_chats;
mod import_subcommand;
mod persistence;
mod preset_subcommand;
#[cfg(unix)]
mod recover_messages;
mod recover_subcommand;
mod same_turn;
mod tokenization;
mod world_books;
