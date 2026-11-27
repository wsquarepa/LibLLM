//! Desktop views for Adamantine Chat.
//!
//! Views render state owned by `adamantine-app` and turn input into application calls; no domain
//! logic lives here.

pub mod app_view;
pub mod chat_view;
pub mod command_suggestions;
pub mod composer_chips;
pub mod form;
pub mod inspector;
pub mod keyboard;
pub mod launch;
pub mod library;
pub mod line_breaks;
pub mod links;
pub mod palette;
pub mod panes;
pub mod passkey_dialog;
pub mod portrait;
pub mod screens;
pub mod settings;
pub mod settings_modal;
pub mod sidebar;
pub mod single_instance;
pub mod slash_commands;
pub mod startup;
pub mod theme;
pub mod tokio_bridge;
