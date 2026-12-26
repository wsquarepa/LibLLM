//! Desktop views for Adamantine Chat.
//!
//! Views render state owned by `adamantine-app` and turn input into application calls; no domain
//! logic lives here.

pub mod app_view;
pub mod assets;
mod cast;
pub mod chat_view;
mod chip_field;
mod code_block_header;
mod code_highlighter;
pub mod composer_chips;
pub mod confirm;
pub mod copy_feedback;
mod cut_text;
pub mod detail_panel;
mod dialog_controls;
pub mod feedback_line;
mod field_menu;
mod file_dialog;
pub mod group_settings;
pub mod import_view;
pub mod keyboard;
pub mod launch;
pub mod library;
pub mod line_breaks;
mod link_reveal;
pub mod links;
mod long_text;
mod markdown;
pub mod new_chat;
mod open_dialogs;
pub mod ordered_list;
pub mod panes;
pub mod panic_hook;
pub mod passkey_dialog;
pub mod portrait;
pub mod portrait_card;
mod radio_group;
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
mod tooltip;
