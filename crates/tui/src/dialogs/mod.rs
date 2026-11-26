//! Modal dialog rendering and key handling for all TUI overlay panels.

pub mod api_error;
pub mod auth;
pub mod branch;
pub mod character;
pub mod chat_settings;
pub mod danger_confirm;
pub mod danger_tab;
pub mod danger_typed_confirm;
pub mod delete_confirm;
pub mod edit;
pub mod file_picker;
pub mod file_reference_confirm;
pub mod injection_warning;
pub mod passkey;
pub mod persona;
pub mod preset;
pub mod regex;
pub mod scenario;
pub(crate) mod search;
pub mod set_passkey;
pub mod system_prompt;
pub mod template_prompt;
pub mod unsaved_warning;
pub mod worldbook;

mod builders;
mod crypto;
mod mouse;
mod paged_list;
mod tabbed_field;
mod validation;

pub(crate) use builders::{
    DIALOG_HEIGHT_RATIO, DIALOG_WIDTH_RATIO, FIELD_DIALOG_DEFAULT_WIDTH, LIST_DIALOG_TALL_PADDING,
    LIST_DIALOG_WIDTH, THEME_COLOR_TAB_LAYOUT,
};
pub use builders::{
    open_author_note_editor, open_character_editor, open_config_editor, open_entry_editor,
    open_entry_editor_non_selective, open_instruct_editor, open_persona_editor,
    open_reasoning_editor, open_system_prompt_editor, open_template_editor, open_theme_editor,
};
pub(crate) use crypto::derive_key_blocking;
use crypto::log_phase_with_path;
pub(crate) use mouse::handle_dialog_mouse_click;
pub(crate) use paged_list::{
    PagedListAction, PagedListContent, SearchState, filter_indices, filtered_selection_position,
    handle_paged_list_key, list_dialog_rect, map_list_click, page_size, paged_list_height,
    render_paged_list, render_paged_list_inline, search_title_line, search_title_width,
    visible_selection,
};
pub use tabbed_field::{TabSection, TabbedFieldAction, TabbedFieldDialog};
pub use validation::FieldValidation;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::Paragraph;
use tui_textarea::TextArea;

use super::render::{clear_centered, dialog_block, render_hints_below_dialog};
use crate::types::{App, StatusLevel};

const MAX_TXT_IMPORT_BYTES: u64 = 1_024_000;
pub(crate) const MAX_NAME_LENGTH: usize = 32;
const MAX_PASSKEY_LENGTH: usize = 128;

pub(crate) fn generate_unique_name(
    base: &str,
    existing: &std::collections::HashSet<String>,
) -> String {
    let lower_existing: std::collections::HashSet<String> =
        existing.iter().map(|s| s.to_lowercase()).collect();
    if !lower_existing.contains(&base.to_lowercase()) {
        return base.to_owned();
    }
    let mut i = 1u32;
    loop {
        let candidate = format!("{base}-{i}");
        if !lower_existing.contains(&candidate.to_lowercase()) {
            return candidate;
        }
        i += 1;
    }
}

fn sanitize_import_name(raw: &str) -> Option<String> {
    let cleaned: String = raw
        .chars()
        .filter(|c| c.is_alphanumeric() || *c == '-' || *c == '_' || *c == ' ')
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() || trimmed.chars().count() > MAX_NAME_LENGTH {
        return None;
    }
    Some(trimmed.to_owned())
}

/// Returns the sanitized import name and the file body, or `None` after setting a
/// status message when the extension is not txt, the file exceeds the import cap,
/// the filename yields no name, or the file cannot be read.
fn import_txt_file(
    path: &std::path::Path,
    ext: &str,
    kind: &str,
    app: &mut App,
) -> Option<(String, String)> {
    if ext != "txt" {
        app.set_status(
            format!("{kind} import supports .txt files only."),
            StatusLevel::Warning,
        );
        return None;
    }
    match path.metadata() {
        Ok(meta) if meta.len() > MAX_TXT_IMPORT_BYTES => {
            app.set_status("File too large (max 1 MB).".to_owned(), StatusLevel::Error);
            return None;
        }
        Err(e) => {
            app.set_status(format!("Cannot read file: {e}"), StatusLevel::Error);
            return None;
        }
        _ => {}
    }
    let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
        app.set_status("Invalid filename.".to_owned(), StatusLevel::Error);
        return None;
    };
    let Some(name) = sanitize_import_name(stem) else {
        app.set_status(
            "Filename produces an empty name after sanitization.".to_owned(),
            StatusLevel::Error,
        );
        return None;
    };
    match std::fs::read_to_string(path) {
        Ok(content) => Some((name, content)),
        Err(e) => {
            app.set_status(format!("Read error: {e}"), StatusLevel::Error);
            None
        }
    }
}

const REJECT_FLASH_DURATION: std::time::Duration = std::time::Duration::from_millis(150);

fn is_save_shortcut(key: &KeyEvent) -> bool {
    key.modifiers.contains(KeyModifiers::CONTROL)
        && matches!(key.code, KeyCode::Char('s') | KeyCode::Char('S'))
}

pub(crate) fn is_flash_active(flash: Option<std::time::Instant>) -> bool {
    flash.is_some_and(|t| t.elapsed() < REJECT_FLASH_DURATION)
}

fn masked_and_truncated(len: usize, max_visible: usize) -> String {
    "*".repeat(len.min(max_visible))
}

const MULTILINE_WIDTH_PERCENT: u16 = 70;
const MULTILINE_HEIGHT_PERCENT: u16 = 60;

pub(crate) fn byte_pos_at_char(s: &str, char_idx: usize) -> usize {
    s.char_indices()
        .nth(char_idx)
        .map(|(i, _)| i)
        .unwrap_or(s.len())
}

/// Content rect of the multiline editor region inside a dialog rendered by
/// `render_multiline_editor`. Must stay in sync with the `editor_area`
/// computation in that function.
pub(crate) fn multiline_editor_content_rect(dialog: ratatui::layout::Rect) -> Rect {
    Rect {
        x: dialog.x.saturating_add(2),
        y: dialog.y.saturating_add(3),
        width: dialog.width.saturating_sub(4),
        height: dialog.height.saturating_sub(5),
    }
}

pub(crate) fn render_multiline_editor(
    f: &mut ratatui::Frame,
    dialog: ratatui::layout::Rect,
    area: ratatui::layout::Rect,
    editor: &tui_textarea::TextArea<'_>,
    label: &str,
    title: &'static str,
) {
    let inner = ratatui::layout::Rect {
        x: dialog.x + 1,
        y: dialog.y + 1,
        width: dialog.width.saturating_sub(2),
        height: dialog.height.saturating_sub(2),
    };
    let title_line = ratatui::text::Line::from(ratatui::text::Span::styled(
        format!("  Editing: {label}"),
        ratatui::style::Style::default()
            .fg(ratatui::style::Color::Yellow)
            .add_modifier(ratatui::style::Modifier::BOLD),
    ));
    let header = ratatui::widgets::Paragraph::new(ratatui::text::Text::from(vec![
        ratatui::text::Line::from(""),
        title_line,
    ]));
    let header_area = ratatui::layout::Rect { height: 2, ..inner };
    f.render_widget(header, header_area);
    let editor_area = multiline_editor_content_rect(dialog);
    f.render_widget(editor, editor_area);
    f.render_widget(
        crate::render::dialog_block(title, ratatui::style::Color::Yellow),
        dialog,
    );
    crate::render::render_hints_below_dialog(
        f,
        dialog,
        area,
        &[ratatui::text::Line::from("Esc: done editing  Ctrl+S: save")],
    );
}

pub(crate) const FIELD_DIALOG_PADDING_ROWS: u16 = 3;
const FIELD_DIALOG_EDITOR_EXTRA: u16 = 8;
const API_ERROR_DIALOG_WIDTH: u16 = 60;
const API_ERROR_DIALOG_HEIGHT: u16 = 6;
const LOADING_DIALOG_WIDTH: u16 = 40;
const LOADING_DIALOG_HEIGHT: u16 = 5;

pub enum FieldDialogAction {
    Continue,
    Close,
    SaveAndClose,
    RequestUnsavedWarning,
    OpenSelector(usize),
}

pub struct FieldDialog<'a> {
    title: &'static str,
    labels: &'static [&'static str],
    pub values: Vec<String>,
    pub original_values: Vec<String>,
    selected: usize,
    editing: bool,
    cursor_pos: usize,
    multiline_fields: &'static [usize],
    editor: Option<TextArea<'a>>,
    width: Option<u16>,
    height: Option<u16>,
    placeholder: Option<(&'static str, &'static [usize])>,
    boolean_fields: &'static [usize],
    pub hidden_fields: Vec<usize>,
    locked_fields: Vec<usize>,
    validated_fields: Vec<(usize, FieldValidation)>,
    separator_fields: &'static [usize],
    selector_fields: &'static [usize],
    editor_scroll_top: std::cell::Cell<u16>,
    pub reject_flash: Option<std::time::Instant>,
    pub clipboard_warning: Option<String>,
}

impl<'a> FieldDialog<'a> {
    fn new(
        title: &'static str,
        labels: &'static [&'static str],
        values: Vec<String>,
        multiline_fields: &'static [usize],
    ) -> Self {
        let (width, height) = if multiline_fields.is_empty() {
            (None, None)
        } else {
            (
                Some(MULTILINE_WIDTH_PERCENT),
                Some(MULTILINE_HEIGHT_PERCENT),
            )
        };
        let original_values = values.clone();
        Self {
            title,
            labels,
            values,
            original_values,
            selected: 0,
            editing: false,
            cursor_pos: 0,
            multiline_fields,
            editor: None,
            width,
            height,
            placeholder: None,
            boolean_fields: &[],
            hidden_fields: Vec::new(),
            locked_fields: Vec::new(),
            validated_fields: Vec::new(),
            separator_fields: &[],
            selector_fields: &[],
            editor_scroll_top: std::cell::Cell::new(0),
            reject_flash: None,
            clipboard_warning: None,
        }
    }

    fn with_placeholder(mut self, text: &'static str, fields: &'static [usize]) -> Self {
        self.placeholder = Some((text, fields));
        self
    }

    fn with_boolean_fields(mut self, fields: &'static [usize]) -> Self {
        self.boolean_fields = fields;
        self
    }

    pub(crate) fn with_locked_fields(mut self, fields: Vec<usize>) -> Self {
        self.locked_fields = fields;
        self
    }

    fn with_validated_fields(mut self, fields: Vec<(usize, FieldValidation)>) -> Self {
        self.validated_fields = fields;
        self
    }

    pub fn has_changes(&self) -> bool {
        self.values != self.original_values
    }

    fn save_shortcut(key: KeyEvent) -> bool {
        key.modifiers.contains(KeyModifiers::CONTROL)
            && matches!(key.code, KeyCode::Char('s') | KeyCode::Char('S'))
    }

    fn text_input_key(key: KeyEvent) -> Option<char> {
        match key.code {
            KeyCode::Char(c)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                Some(c)
            }
            _ => None,
        }
    }

    fn is_locked(&self, index: usize) -> bool {
        self.locked_fields.contains(&index)
    }

    fn is_boolean(&self, index: usize) -> bool {
        self.boolean_fields.contains(&index)
    }

    fn toggle_boolean(&mut self) {
        let val = &self.values[self.selected];
        self.values[self.selected] = if val == "true" {
            "false".to_owned()
        } else {
            "true".to_owned()
        };
    }

    fn is_multiline(&self, index: usize) -> bool {
        self.multiline_fields.contains(&index)
    }

    fn is_separator(&self, index: usize) -> bool {
        self.separator_fields.contains(&index)
    }

    pub fn is_selector(&self, index: usize) -> bool {
        self.selector_fields.contains(&index)
    }

    fn validation_for(&self, index: usize) -> Option<FieldValidation> {
        self.validated_fields
            .iter()
            .find(|(i, _)| *i == index)
            .map(|(_, v)| *v)
    }

    pub fn insert_into_active_editor(&mut self, text: &str) {
        if let Some(ref mut editor) = self.editor {
            editor.insert_str(text);
        }
    }

    fn commit_editor(&mut self) {
        let Some(editor) = self.editor.take() else {
            return;
        };
        self.values[self.selected] = editor.lines().join("\n");
    }

    fn open_multiline_editor(&mut self) {
        let content = &self.values[self.selected];
        let lines: Vec<String> = content.lines().map(String::from).collect();
        let mut editor = TextArea::from(if lines.is_empty() {
            vec![String::new()]
        } else {
            lines
        });
        super::dialog_handler::configure_textarea_at_start(&mut editor);
        self.editor = Some(editor);
        self.editor_scroll_top.set(0);
    }

    pub fn render(&self, f: &mut ratatui::Frame, area: Rect) {
        let (w, h) = self.dialog_dimensions(area);
        let dialog = clear_centered(f, w, h, area);

        if self.editor.is_some() {
            self.render_with_editor(f, dialog, area);
        } else {
            self.render_fields(f, dialog, area);
        }
    }

    const LABEL_PREFIX_WIDTH: usize = 24;

    #[expect(
        clippy::expect_used,
        reason = "placeholder is Some whenever show_placeholder is true"
    )]
    fn render_fields(&self, f: &mut ratatui::Frame, dialog: Rect, area: Rect) {
        let mut lines: Vec<Line> = vec![Line::from("")];

        for (i, &label) in self.labels.iter().enumerate() {
            if self.hidden_fields.contains(&i) {
                continue;
            }
            if self.is_separator(i) {
                lines.push(Line::from(""));
                continue;
            }
            let value = &self.values[i];
            let is_selected = i == self.selected;
            let show_cursor = is_selected && self.editing;

            let is_locked = self.is_locked(i);

            let label_style = if is_locked {
                Style::default().fg(Color::Red)
            } else if is_selected {
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(Color::DarkGray)
            };

            let flashing = is_selected && self.editing && is_flash_active(self.reject_flash);
            let value_style = if is_locked {
                Style::default().fg(Color::Red)
            } else if flashing {
                Style::default().fg(Color::Yellow)
            } else if is_selected {
                Style::default().fg(Color::Cyan)
            } else {
                Style::default()
            };

            let is_empty = value.is_empty();
            let display_value = if self.is_boolean(i) {
                if value == "true" {
                    "[x]".to_owned()
                } else {
                    "[ ]".to_owned()
                }
            } else if self.is_multiline(i) && value.contains('\n') {
                format!("({} lines)", value.lines().count())
            } else {
                value.clone()
            };

            let has_placeholder = self
                .placeholder
                .is_some_and(|(_, fields)| fields.contains(&i));
            let show_placeholder = is_empty && !self.editing && has_placeholder;

            let max_value_width = (dialog.width as usize)
                .saturating_sub(2)
                .saturating_sub(Self::LABEL_PREFIX_WIDTH);
            let mut spans = vec![Span::styled(format!("  {label:<22}"), label_style)];

            if show_placeholder {
                let ph_text = self
                    .placeholder
                    .expect("show_placeholder is only true when self.placeholder.is_some()")
                    .0;
                spans.push(Span::styled(ph_text, Style::default().fg(Color::DarkGray)));
            } else if show_cursor {
                let chars: Vec<char> = display_value.chars().collect();
                let char_count = chars.len();
                let visible_width = max_value_width.saturating_sub(1);
                let scroll = self.cursor_pos.saturating_sub(visible_width);
                let visible_end = (scroll + max_value_width).min(char_count);

                let before: String = chars[scroll..self.cursor_pos].iter().collect();
                let cursor_ch = if self.cursor_pos < char_count {
                    chars[self.cursor_pos].to_string()
                } else {
                    " ".to_string()
                };
                let after_start = (self.cursor_pos + 1).min(char_count).min(visible_end);
                let after: String = chars[after_start..visible_end].iter().collect();

                let cursor_style = value_style.add_modifier(Modifier::REVERSED);
                spans.push(Span::styled(before, value_style));
                spans.push(Span::styled(cursor_ch, cursor_style));
                spans.push(Span::styled(after, value_style));
            } else {
                let full = &display_value;
                let visible: String = if full.chars().count() > max_value_width {
                    let skip = full.chars().count() - max_value_width;
                    full.chars().skip(skip).collect()
                } else {
                    full.clone()
                };
                spans.push(Span::styled(visible, value_style));
            };

            lines.push(Line::from(spans));
        }

        let paragraph =
            Paragraph::new(Text::from(lines)).block(dialog_block(self.title, Color::Yellow));

        f.render_widget(paragraph, dialog);

        let hint = if self.is_boolean(self.selected) {
            "Up/Down: navigate  Space/Enter: toggle  Ctrl+S: save  Esc: close"
        } else if self.is_selector(self.selected) {
            "Up/Down: navigate  Enter: select  Ctrl+S: save  Esc: close"
        } else {
            "Up/Down: navigate  Enter: edit  Ctrl+S: save  Esc: close"
        };
        render_hints_below_dialog(f, dialog, area, &[Line::from(hint)]);
    }

    #[expect(
        clippy::expect_used,
        reason = "called only while editing, which requires editor to be Some"
    )]
    fn render_with_editor(&self, f: &mut ratatui::Frame, dialog: Rect, area: Rect) {
        let editor = self.editor.as_ref().expect("render_with_editor is only called when self.editing is true, which requires editor to be Some");
        let label = self.labels[self.selected];
        let editor_area = multiline_editor_content_rect(dialog);
        let new_top =
            crate::events::update_scroll_top(self.editor_scroll_top.get(), editor, editor_area);
        self.editor_scroll_top.set(new_top);
        render_multiline_editor(f, dialog, area, editor, label, self.title);
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> FieldDialogAction {
        if Self::save_shortcut(key) {
            self.commit_editor();
            self.editing = false;
            return FieldDialogAction::SaveAndClose;
        }

        if self.editor.is_some() {
            if key.code == KeyCode::Esc {
                self.commit_editor();
                return FieldDialogAction::Continue;
            }
            if let Some(ref mut editor) = self.editor {
                let (consumed, warning) = crate::clipboard::handle_clipboard_key(&key, editor);
                self.clipboard_warning = warning;
                if !consumed {
                    super::dialog_handler::input_with_eof_jump(editor, key);
                }
            }
            return FieldDialogAction::Continue;
        }

        if self.editing {
            if let Some(c) = Self::text_input_key(key) {
                let accept = self
                    .validation_for(self.selected)
                    .map(|v| v.accepts_char(&self.values[self.selected], c))
                    .unwrap_or(true);
                if accept {
                    let byte_pos = byte_pos_at_char(&self.values[self.selected], self.cursor_pos);
                    self.values[self.selected].insert(byte_pos, c);
                    self.cursor_pos += 1;
                } else {
                    self.reject_flash = Some(std::time::Instant::now());
                }
                return FieldDialogAction::Continue;
            }

            match key.code {
                KeyCode::Enter | KeyCode::Esc => {
                    self.editing = false;
                }
                KeyCode::Char(_) => {}
                KeyCode::Backspace if self.cursor_pos > 0 => {
                    self.cursor_pos -= 1;
                    let byte_pos = byte_pos_at_char(&self.values[self.selected], self.cursor_pos);
                    self.values[self.selected].remove(byte_pos);
                }
                KeyCode::Delete => {
                    let char_count = self.values[self.selected].chars().count();
                    if self.cursor_pos < char_count {
                        let byte_pos =
                            byte_pos_at_char(&self.values[self.selected], self.cursor_pos);
                        self.values[self.selected].remove(byte_pos);
                    }
                }
                KeyCode::Left if self.cursor_pos > 0 => {
                    self.cursor_pos -= 1;
                }
                KeyCode::Right => {
                    let char_count = self.values[self.selected].chars().count();
                    if self.cursor_pos < char_count {
                        self.cursor_pos += 1;
                    }
                }
                KeyCode::Home | KeyCode::Up => {
                    self.cursor_pos = 0;
                }
                KeyCode::End | KeyCode::Down => {
                    self.cursor_pos = self.values[self.selected].chars().count();
                }
                _ => {}
            }
            return FieldDialogAction::Continue;
        }

        match key.code {
            KeyCode::Up => loop {
                if self.selected == 0 {
                    break;
                }
                self.selected -= 1;
                if !self.hidden_fields.contains(&self.selected) && !self.is_separator(self.selected)
                {
                    break;
                }
            },
            KeyCode::Down => loop {
                if self.selected >= self.labels.len() - 1 {
                    break;
                }
                self.selected += 1;
                if !self.hidden_fields.contains(&self.selected) && !self.is_separator(self.selected)
                {
                    break;
                }
            },
            KeyCode::Enter => {
                if self.is_locked(self.selected) {
                } else if self.is_selector(self.selected) {
                    return FieldDialogAction::OpenSelector(self.selected);
                } else if self.is_boolean(self.selected) {
                    self.toggle_boolean();
                } else if self.is_multiline(self.selected) {
                    self.open_multiline_editor();
                } else {
                    self.cursor_pos = self.values[self.selected].chars().count();
                    self.editing = true;
                }
            }
            KeyCode::Char(' ')
                if !self.is_locked(self.selected) && self.is_boolean(self.selected) =>
            {
                self.toggle_boolean();
            }
            KeyCode::Esc => {
                if self.has_changes() {
                    return FieldDialogAction::RequestUnsavedWarning;
                }
                return FieldDialogAction::Close;
            }
            _ => {}
        }

        FieldDialogAction::Continue
    }

    pub fn handle_mouse_click(
        &mut self,
        terminal_area: Rect,
        screen_col: u16,
        screen_row: u16,
    ) -> bool {
        let (w, h) = self.dialog_dimensions(terminal_area);
        let dialog = super::render::centered_rect(w, h, terminal_area);
        let pos = Position::new(screen_col, screen_row);
        if !dialog.contains(pos) {
            return false;
        }

        if let Some(ref mut editor) = self.editor {
            let editor_area = multiline_editor_content_rect(dialog);
            let scroll_top = self.editor_scroll_top.get();
            editor.cancel_selection();
            crate::events::move_textarea_cursor_to_mouse(
                editor,
                editor_area,
                scroll_top,
                screen_col,
                screen_row,
            );
            return true;
        }

        self.handle_non_editor_click(dialog, screen_row)
    }

    /// Extend or start a text selection in the active multiline editor.
    /// Returns true if a drag was consumed.
    #[expect(
        clippy::expect_used,
        reason = "drag events reach the editor only while it is open"
    )]
    pub fn handle_mouse_drag(
        &mut self,
        terminal_area: Rect,
        screen_col: u16,
        screen_row: u16,
    ) -> bool {
        if self.editor.is_none() {
            return false;
        }
        let (w, h) = self.dialog_dimensions(terminal_area);
        let dialog = super::render::centered_rect(w, h, terminal_area);
        let editor_area = multiline_editor_content_rect(dialog);
        let scroll_top = self.editor_scroll_top.get();
        let editor = self
            .editor
            .as_mut()
            .expect("editor is Some, guarded by the is_none() early return above");
        if editor.selection_range().is_none() {
            editor.start_selection();
        }
        crate::events::move_textarea_cursor_to_mouse(
            editor,
            editor_area,
            scroll_top,
            screen_col,
            screen_row,
        );
        true
    }

    /// Scroll the active multiline editor by the given row delta. Returns
    /// true if the wheel was consumed.
    pub fn scroll_editor_by(&mut self, rows: i16) -> bool {
        let Some(ref mut editor) = self.editor else {
            return false;
        };
        editor.scroll((rows, 0));
        true
    }

    fn handle_non_editor_click(&mut self, dialog: Rect, screen_row: u16) -> bool {
        if self.editing {
            return true;
        }

        let inner_row = screen_row.saturating_sub(dialog.y + 2);
        let mut visible_idx: u16 = 0;
        for (i, _label) in self.labels.iter().enumerate() {
            if self.hidden_fields.contains(&i) {
                continue;
            }
            if self.is_separator(i) {
                visible_idx += 1;
                continue;
            }
            if visible_idx == inner_row {
                self.selected = i;
                return true;
            }
            visible_idx += 1;
        }
        true
    }

    fn dialog_dimensions(&self, terminal_area: Rect) -> (u16, u16) {
        let default_height = self.labels.len() as u16 + FIELD_DIALOG_PADDING_ROWS;
        match (self.width, self.height) {
            (Some(wp), Some(hp)) => {
                let w = (terminal_area.width as f32 * wp as f32 / 100.0) as u16;
                let h = (terminal_area.height as f32 * hp as f32 / 100.0) as u16;
                (w, h)
            }
            _ => {
                let editor_extra = if self.editor.is_some() {
                    FIELD_DIALOG_EDITOR_EXTRA
                } else {
                    0
                };
                (FIELD_DIALOG_DEFAULT_WIDTH, default_height + editor_extra)
            }
        }
    }
}

pub fn build_theme_color_overrides(
    sections: &[Vec<String>],
) -> libllm_core::config::ThemeColorOverrides {
    let mut overrides = libllm_core::config::ThemeColorOverrides::default();
    for (tab_offset, labels) in crate::dialogs::THEME_COLOR_TAB_LAYOUT.iter().enumerate() {
        let section_idx = tab_offset + 1;
        for (field_idx, label) in labels.iter().enumerate() {
            overrides.set(
                *label,
                libllm_app::business::non_empty(&sections[section_idx][field_idx]),
            );
        }
    }
    overrides
}

pub fn apply_theme_color_sections(
    sections: &[Vec<String>],
    existing: libllm_core::config::Config,
) -> anyhow::Result<()> {
    let base_theme = sections[0][0].clone();
    let overrides = build_theme_color_overrides(sections);

    let cfg = libllm_core::config::Config {
        theme: Some(base_theme),
        theme_colors: if overrides.any_set() {
            Some(overrides)
        } else {
            None
        },
        ..existing
    };

    Ok(libllm_config::save(&cfg)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn ctrl_s_is_save_shortcut() {
        assert!(is_save_shortcut(&KeyEvent::new(
            KeyCode::Char('s'),
            KeyModifiers::CONTROL
        )));
    }

    #[test]
    fn ctrl_shift_s_is_save_shortcut() {
        assert!(is_save_shortcut(&KeyEvent::new(
            KeyCode::Char('S'),
            KeyModifiers::CONTROL
        )));
    }

    #[test]
    fn plain_s_is_not_save_shortcut() {
        assert!(!is_save_shortcut(&KeyEvent::new(
            KeyCode::Char('s'),
            KeyModifiers::NONE
        )));
    }

    #[test]
    fn ctrl_other_char_is_not_save_shortcut() {
        assert!(!is_save_shortcut(&KeyEvent::new(
            KeyCode::Char('a'),
            KeyModifiers::CONTROL
        )));
    }

    #[test]
    fn masked_and_truncated_keeps_short_input_whole() {
        assert_eq!(masked_and_truncated(3, 10), "***");
    }

    #[test]
    fn masked_and_truncated_caps_at_max_visible() {
        assert_eq!(masked_and_truncated(12, 5), "*****");
    }

    #[test]
    fn masked_and_truncated_empty_input_is_empty() {
        assert_eq!(masked_and_truncated(0, 5), "");
    }

    #[test]
    fn ctrl_s_returns_save_and_close() {
        let mut dialog = FieldDialog::new(" test ", &["Name"], vec!["value".to_owned()], &[]);

        let action = dialog.handle_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL));

        assert!(matches!(action, FieldDialogAction::SaveAndClose));
    }

    #[test]
    fn dirty_esc_requests_unsaved_warning() {
        let mut dialog = FieldDialog::new(" test ", &["Name"], vec!["old".to_owned()], &[]);
        dialog.values[0] = "new".to_owned();

        let action = dialog.handle_key(key(KeyCode::Esc));

        assert!(matches!(action, FieldDialogAction::RequestUnsavedWarning));
    }

    #[test]
    fn clean_esc_closes_without_save_action() {
        let mut dialog = FieldDialog::new(" test ", &["Name"], vec!["old".to_owned()], &[]);

        let action = dialog.handle_key(key(KeyCode::Esc));

        assert!(matches!(action, FieldDialogAction::Close));
    }

    #[test]
    fn space_toggles_boolean_outside_edit_mode() {
        let mut dialog = FieldDialog::new(" test ", &["Enabled"], vec!["false".to_owned()], &[])
            .with_boolean_fields(&[0]);

        let action = dialog.handle_key(key(KeyCode::Char(' ')));

        assert!(matches!(action, FieldDialogAction::Continue));
        assert_eq!(dialog.values[0], "true");
    }

    #[test]
    fn control_char_is_not_inserted_in_single_line_edit_mode() {
        let mut dialog = FieldDialog::new(" test ", &["Name"], vec!["old".to_owned()], &[]);
        dialog.handle_key(key(KeyCode::Enter));

        dialog.handle_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL));

        assert_eq!(dialog.values[0], "old");
    }

    #[test]
    fn ctrl_s_commits_multiline_editor_before_save() {
        let mut dialog = FieldDialog::new(" test ", &["Body"], vec![String::new()], &[0]);
        dialog.handle_key(key(KeyCode::Enter));
        dialog.insert_into_active_editor("edited");

        let action = dialog.handle_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL));

        assert!(matches!(action, FieldDialogAction::SaveAndClose));
        assert!(dialog.editor.is_none());
        assert_eq!(dialog.values[0], "edited");
    }
}

#[cfg(test)]
mod theme_tests {
    use super::*;
    use libllm_core::config::{ColorLabel, Config};

    #[test]
    fn build_theme_color_overrides_preserves_group_character_overrides() {
        let overrides = libllm_core::config::ThemeColorOverrides {
            group_character_fg_1: Some("#112233".to_owned()),
            group_character_bg_8: Some("#445566".to_owned()),
            ..Default::default()
        };
        let config = Config {
            theme_colors: Some(overrides),
            ..Config::default()
        };
        let dialog = open_theme_editor(&config);
        let sections: Vec<Vec<String>> =
            dialog.sections().iter().map(|s| s.values.clone()).collect();
        let rebuilt = build_theme_color_overrides(&sections);
        assert_eq!(
            rebuilt.get(ColorLabel::GroupCharacterFg1),
            Some("#112233"),
            "build_theme_color_overrides must preserve group_character_fg_1"
        );
        assert_eq!(
            rebuilt.get(ColorLabel::GroupCharacterBg8),
            Some("#445566"),
            "build_theme_color_overrides must preserve group_character_bg_8"
        );
    }
}
