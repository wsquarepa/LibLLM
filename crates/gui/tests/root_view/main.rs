//! Seam 3: the GUI root view under GPUI's headless test context, against a mocked completions
//! server. Proves a tokio-based future from the application crate runs under the GUI's runtime
//! integration and that the view state reflects its result.
#![expect(
    clippy::expect_used,
    reason = "test helpers: a failed setup step should panic at its call site"
)]

mod attachment_edits;
mod attachments;
mod background_work;
mod backups;
mod branching;
mod characters;
mod chat;
mod closing;
mod code_blocks;
mod command_drawer;
mod composer;
mod composer_chips;
mod condensing;
mod conversation_export;
mod database_export;
mod dialog_layout;
mod enter;
mod fake_servers;
mod group_branches;
mod group_chat;
mod held_message;
mod import;
mod late_answers;
mod library;
mod library_editors;
mod long_chat;
mod message_edits;
mod message_search;
mod messages;
mod modals;
mod new_chat;
mod new_group;
mod os_sign_in;
mod passkey;
mod personas;
mod presets;
mod prompt_rail;
mod questions;
mod rebuild;
mod regex_rules;
mod remembered_device;
mod rendering;
mod reply_failures;
mod restore;
mod settings;
mod settings_store;
mod sidebar;
mod slash_commands;
mod startup;
mod steady_layout;
mod steering;
mod support;
mod template_match;
mod themes;
mod unsent_messages;
mod update_notice;
mod verify;
mod window;
mod world_books;
