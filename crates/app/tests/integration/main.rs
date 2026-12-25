//! The app crate's integration suite, linked as one test binary so a change relinks one
//! executable instead of one per file. A test that spawns a process belongs in its own file
//! beside this directory: under `cargo test`, a fork inherits the writer locks and open files of
//! the tests running at that moment.

mod conversation_export;
mod import;
mod preset_store;
mod server_template;
mod sessions_store;
mod turn_prompt_preview;
mod turn_prompts;
