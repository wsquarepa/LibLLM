//! Headless application operations shared by the CLI and user interfaces.
//!
//! Depends on domain and infrastructure crates; UI and terminal dependencies belong in callers.

#![deny(clippy::print_stdout, clippy::print_stderr)]

pub mod askpass;
pub mod attachments;
pub mod backup_points;
pub mod backup_rebuild;
pub mod backup_restore;
pub mod backup_schedule;
pub mod backup_verify;
pub mod branches;
pub mod build_info;
pub mod characters;
pub mod chat;
pub mod condensing;
pub mod conversation_export;
pub mod data_dir;
pub mod data_dir_migration;
pub mod data_dir_validation;
pub mod data_operation;
pub mod database_replace;
pub mod display;
pub mod export_file;
pub mod file_summarizer;
pub mod group_cast;
pub mod import;
pub mod macro_migration;
pub mod macros;
pub mod message_header;
pub mod message_search;
pub mod operation_progress;
pub mod os_reauth;
pub mod passkey_change;
pub mod passkey_sources;
mod pictures;
pub mod preset_store;
pub mod presets;
pub mod probes;
pub mod prompt;
pub mod regex_rules;
pub mod remembered_device;
pub mod sampling_parameters;
pub mod sampling_presets;
pub mod server_template;
pub mod session_backup;
pub mod session_prompt;
pub mod sessions;
pub mod sessions_store;
pub mod settings;
pub mod stored;
pub mod system_prompts;
pub mod theme_store;
pub mod turn_prompt_preview;
pub mod unimported_regex;
pub mod update_check;
pub mod worldbooks;
pub mod writer_lock;
