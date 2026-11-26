//! Confirmation dialog for destructive delete operations on sessions and content.

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::Paragraph;

use super::{clear_centered, dialog_block, render_hints_below_dialog};
use crate::{Action, App, DeleteContext, Focus, maintenance};

pub(crate) enum ConfirmResult {
    Confirmed,
    Cancelled,
    Pending,
}

pub(crate) fn render_confirm_dialog(
    f: &mut ratatui::Frame,
    area: Rect,
    prompt: &str,
    selected: usize,
) -> Rect {
    let dialog = clear_centered(f, super::LIST_DIALOG_WIDTH, 6, area);

    let cancel_style = if selected == 0 {
        Style::default()
            .fg(Color::Black)
            .bg(Color::Cyan)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default()
    };

    let delete_style = if selected == 1 {
        Style::default()
            .fg(Color::Black)
            .bg(Color::Red)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(Color::Red)
    };

    let lines = vec![
        Line::from(""),
        Line::from(format!("  {prompt}")),
        Line::from(""),
        Line::from(vec![
            Span::raw("    "),
            Span::styled(" Cancel ", cancel_style),
            Span::raw("   "),
            Span::styled(" Delete ", delete_style),
        ]),
        Line::from(""),
    ];

    let paragraph =
        Paragraph::new(Text::from(lines)).block(dialog_block(" Confirm Delete ", Color::Yellow));

    f.render_widget(paragraph, dialog);
    dialog
}

pub(crate) fn handle_confirm_key(key: KeyEvent, selected: &mut usize) -> ConfirmResult {
    match key.code {
        KeyCode::Left | KeyCode::Right => {
            *selected = 1 - *selected;
            ConfirmResult::Pending
        }
        KeyCode::Enter => {
            if *selected == 1 {
                ConfirmResult::Confirmed
            } else {
                ConfirmResult::Cancelled
            }
        }
        KeyCode::Esc => ConfirmResult::Cancelled,
        _ => ConfirmResult::Pending,
    }
}

pub(crate) fn render_delete_confirm_dialog(f: &mut ratatui::Frame, app: &App, area: Rect) {
    let dialog = render_confirm_dialog(
        f,
        area,
        &format!("Delete \"{}\"?", app.delete_confirm.filename),
        app.delete_confirm.selected,
    );
    render_hints_below_dialog(
        f,
        dialog,
        area,
        &[Line::from(
            "Left/Right: navigate  Enter: confirm  Esc: cancel",
        )],
    );
}

pub(crate) fn handle_delete_confirm_key(key: KeyEvent, app: &mut App) -> Option<Action> {
    match handle_confirm_key(key, &mut app.delete_confirm.selected) {
        ConfirmResult::Confirmed => {
            let context =
                std::mem::replace(&mut app.delete_confirm.context, DeleteContext::Session);
            match context {
                DeleteContext::Session => {
                    delete_selected_session(app);
                    app.focus = Focus::Sidebar;
                }
                DeleteContext::Character { slug } => {
                    delete_character(app, &slug);
                    app.focus = Focus::CharacterDialog;
                }
                DeleteContext::Persona { slug } => {
                    delete_persona(app, &slug);
                    app.focus = Focus::PersonaDialog;
                }
                DeleteContext::SystemPrompt { name } => {
                    delete_system_prompt(app, &name);
                    app.focus = Focus::SystemPromptDialog;
                }
                DeleteContext::Worldbook { name } => {
                    delete_worldbook(app, &name);
                    app.focus = Focus::WorldbookDialog;
                }
                DeleteContext::Preset { kind } => {
                    super::preset::delete_preset(kind, &app.delete_confirm.filename);
                    super::preset::refresh_preset_list(app);
                    app.focus = Focus::PresetPickerDialog;
                }
                DeleteContext::ThemeResetColors => {
                    if let Some(dialog) = app.theme_ui.dialog.as_mut() {
                        let count = dialog.sections().len();
                        for section_idx in 1..count {
                            let labels_len = dialog.sections()[section_idx].labels.len();
                            for field_idx in 0..labels_len {
                                dialog.set_value(section_idx, field_idx, String::new());
                            }
                        }
                    }
                    crate::dialog_handler::live_apply_theme_dialog(app);
                    app.focus = Focus::ThemeDialog;
                }
                DeleteContext::ChatMessage { node_id } => {
                    delete_chat_message(app, node_id);
                    app.focus = Focus::Chat;
                }
                DeleteContext::Regex => {
                    super::regex::perform_delete_selected(app);
                    app.focus = Focus::RegexDialog;
                }
            }
        }
        ConfirmResult::Cancelled => {
            let context =
                std::mem::replace(&mut app.delete_confirm.context, DeleteContext::Session);
            app.focus = match context {
                DeleteContext::Session => Focus::Sidebar,
                DeleteContext::Character { .. } => Focus::CharacterDialog,
                DeleteContext::Persona { .. } => Focus::PersonaDialog,
                DeleteContext::SystemPrompt { .. } => Focus::SystemPromptDialog,
                DeleteContext::Worldbook { .. } => Focus::WorldbookDialog,
                DeleteContext::Preset { .. } => Focus::PresetPickerDialog,
                DeleteContext::ThemeResetColors => Focus::ThemeDialog,
                DeleteContext::ChatMessage { .. } => Focus::Chat,
                DeleteContext::Regex => Focus::RegexDialog,
            };
        }
        ConfirmResult::Pending => {}
    }
    None
}

fn delete_selected_session(app: &mut App) {
    let Some(selected) = app.sidebar.list_state.selected() else {
        return;
    };
    let entry = &app.sidebar.sessions[selected];
    if entry.is_new_chat {
        return;
    }

    let session_id = entry.id.clone();
    let is_current = app.save_mode.id() == Some(session_id.as_str());

    if let Some(ref db) = app.db
        && let Err(e) = db.delete_session(&session_id)
    {
        app.set_status(
            format!("Error deleting: {e}"),
            super::super::StatusLevel::Error,
        );
        return;
    }

    if is_current {
        app.discard_pending_session_save();
        *app.session = libllm_core::session::Session {
            persona: app.config.default_persona.clone(),
            ..libllm_core::session::Session::default()
        };
        crate::application::load_active_persona(app);
        crate::application::load_active_card_author_note(app);
        app.invalidate_chat_caches();
        app.invalidate_worldbook_cache();
        app.chat_scroll = 0;
        app.auto_scroll = true;
        let new_id = libllm_core::session::generate_session_id();
        app.save_mode.set_id(new_id);
    }

    crate::application::refresh_sidebar(app);
    app.set_status(
        format!("Deleted: {session_id}"),
        super::super::StatusLevel::Info,
    );
}

fn delete_character(app: &mut App, slug: &str) {
    if let Some(ref db) = app.db
        && let Err(e) = db.delete_character(slug)
    {
        app.set_status(
            format!("Error deleting character: {e}"),
            super::super::StatusLevel::Error,
        );
        return;
    }

    maintenance::reload_character_picker(app);
    app.set_status(
        format!("Deleted character: {slug}"),
        super::super::StatusLevel::Info,
    );
}

fn delete_persona(app: &mut App, slug: &str) {
    if let Some(ref db) = app.db
        && let Err(e) = db.delete_persona(slug)
    {
        app.set_status(
            format!("Error deleting persona: {e}"),
            super::super::StatusLevel::Error,
        );
        return;
    }

    if app.session.persona.as_deref() == Some(slug) {
        app.persona.active_name = None;
        app.persona.active_desc = None;
        app.session.persona = None;
        app.invalidate_chat_caches();
    }

    maintenance::reload_persona_picker(app);
    app.set_status(
        format!("Deleted persona: {slug}"),
        super::super::StatusLevel::Info,
    );
}

fn delete_system_prompt(app: &mut App, name: &str) {
    let slug = libllm_core::character::slugify(name);
    if let Some(ref db) = app.db
        && let Err(e) = db.delete_prompt(&slug)
    {
        app.set_status(
            format!("Error deleting prompt: {e}"),
            super::super::StatusLevel::Error,
        );
        return;
    }

    maintenance::reload_system_prompt_picker(app);
    app.set_status(
        format!("Deleted prompt: {name}"),
        super::super::StatusLevel::Info,
    );
}

fn delete_chat_message(app: &mut App, node_id: libllm_core::session::NodeId) {
    let prev_head = app.session.tree.head();
    let existed = app.session.tree.remove_node(node_id);
    if !existed {
        debug_assert!(false, "delete_chat_message called with unknown node_id");
        return;
    }

    app.nav_cursor = None;
    app.hover_node = None;
    app.edit.raw_node = None;
    app.invalidate_chat_caches();
    app.mark_session_dirty(super::super::SaveTrigger::Debounced, false);

    if prev_head != app.session.tree.head() {
        app.auto_scroll = true;
    }

    app.set_status(
        "Deleted message".to_owned(),
        super::super::StatusLevel::Info,
    );
}

fn delete_worldbook(app: &mut App, name: &str) {
    let slug = libllm_core::character::slugify(name);
    if let Some(ref db) = app.db
        && let Err(e) = db.delete_worldbook(&slug)
    {
        app.set_status(
            format!("Error deleting worldbook: {e}"),
            super::super::StatusLevel::Error,
        );
        return;
    }

    app.config.worldbooks.retain(|n| n != name);
    app.session.worldbooks.retain(|n| n != name);
    if let Err(e) = libllm_config::save(&app.config) {
        app.set_status(
            format!("Failed to save config: {e}"),
            super::super::StatusLevel::Error,
        );
    }
    app.invalidate_worldbook_cache();

    maintenance::reload_worldbook_picker(app);
    app.set_status(
        format!("Deleted worldbook: {name}"),
        super::super::StatusLevel::Info,
    );
}

#[cfg(test)]
mod tests {
    use super::{ConfirmResult, handle_confirm_key};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    #[test]
    fn arrow_toggles_selection() {
        let mut s = 0;
        let _ = handle_confirm_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE), &mut s);
        assert_eq!(s, 1);
        let _ = handle_confirm_key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE), &mut s);
        assert_eq!(s, 0);
    }

    #[test]
    fn enter_on_cancel_returns_cancelled() {
        let mut s = 0;
        let r = handle_confirm_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), &mut s);
        assert!(matches!(r, ConfirmResult::Cancelled));
    }

    #[test]
    fn enter_on_confirm_returns_confirmed() {
        let mut s = 1;
        let r = handle_confirm_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), &mut s);
        assert!(matches!(r, ConfirmResult::Confirmed));
    }

    #[test]
    fn esc_returns_cancelled_without_moving_selection() {
        let mut s = 1;
        let r = handle_confirm_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &mut s);
        assert!(matches!(r, ConfirmResult::Cancelled));
        assert_eq!(s, 1);
    }
}
