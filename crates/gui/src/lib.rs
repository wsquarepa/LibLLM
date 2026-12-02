//! Desktop views for Adamantine Chat.
//!
//! Views render state owned by `adamantine-app` and turn input into application calls; no domain
//! logic lives here.

pub mod app_view;
pub mod assets;
pub mod chain_passkey_dialog;
pub mod chat_view;
pub mod command_suggestions;
pub mod composer_chips;
pub mod confirm;
mod detail_panel;
mod dialog_controls;
pub mod form;
pub mod import_view;
pub mod keyboard;
pub mod launch;
pub mod library;
pub mod line_breaks;
pub mod links;
mod long_text;
mod markdown;
pub mod new_chat;
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "first used by v4-regex-rules, v4-world-books and v4-character-editor (CU-170)"
    )
)]
pub(crate) mod ordered_list;
pub mod panes;
pub mod panic_hook;
pub mod passkey_dialog;
pub mod portrait;
pub mod portrait_card;
pub mod restore_dialog;
pub mod row_menu;
pub mod screens;
pub mod settings;
pub mod settings_modal;
pub mod sidebar;
pub mod single_instance;
pub mod slash_commands;
pub mod startup;
pub mod theme;
pub mod tokio_bridge;
