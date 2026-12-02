//! Files that reach the composer by a drop or a paste rather than the dialog: what a paste
//! offers to attach, the inline row that asks before a pasted path is attached, and the
//! "Drop files to attach" tint. Every file still goes through [`ChatView::attach_paths`].

use std::path::PathBuf;

use adamantine_core::text::format_size;
use gpui::{
    AnyElement, App, ClipboardEntry, ClipboardItem, Context, Div, InteractiveElement as _,
    IntoElement as _, ParentElement as _, Pixels, Role, StatefulInteractiveElement as _,
    Styled as _, Window, div, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Escape;
use gpui_component::{ActiveTheme as _, Sizable as _, h_flex};
use url::Url;

use super::attach::basename;
use super::{ChatView, DROP_TO_ATTACH_SELECTOR, PASTE_AS_TEXT_SELECTOR, PASTE_ATTACH_SELECTOR};
use crate::theme::type_scale::{HEADING_SIZE, SECONDARY_SIZE};

const DROP_PROMPT: &str = "Drop files to attach";
const PASTE_AS_TEXT_LABEL: &str = "Paste as text";
const PASTE_ROW_ID: &str = "chat-paste-row";
const ATTACH_LABEL: &str = "Attach";
const FILE_URI_SCHEME_PREFIX: &str = "file://";
/// The share of the theme's primary colour that tints the composer card during a drag.
const DROP_TINT_ALPHA: f32 = 0.1;
const ROW_PADDING_X: Pixels = px(12.);
const ROW_PADDING_BOTTOM: Pixels = px(6.);
const ROW_GAP: Pixels = px(8.);

/// A file whose path was pasted as text, while the composer asks whether to attach it.
pub(super) struct PastedFile {
    path: PathBuf,
    text: String,
    name: String,
    size: u64,
}

impl PastedFile {
    fn question(&self) -> String {
        format!("Attach {} ({})?", self.name, format_size(self.size))
    }
}

/// The path that `text` is as a whole: one absolute path or `file://` URI, trimmed and with one
/// pair of surrounding quotes removed. Anything else, including a relative path that prose
/// could happen to match and text over several lines, is `None`. Does not look at the disk.
fn pasted_file_path(text: &str) -> Option<PathBuf> {
    let text = text.trim();
    let text = ['"', '\'']
        .iter()
        .find_map(|quote| {
            text.strip_prefix(*quote)
                .and_then(|inner| inner.strip_suffix(*quote))
        })
        .unwrap_or(text);
    if text.is_empty() || text.contains(['\n', '\r']) {
        return None;
    }
    let path = if text.starts_with(FILE_URI_SCHEME_PREFIX) {
        Url::parse(text).ok()?.to_file_path().ok()?
    } else {
        PathBuf::from(text)
    };
    path.is_absolute().then_some(path)
}

/// The copied files a clipboard holds, which macOS and Windows put there as paths.
fn clipboard_files(item: &ClipboardItem) -> Option<Vec<PathBuf>> {
    item.entries().iter().find_map(|entry| match entry {
        ClipboardEntry::ExternalPaths(paths) => Some(paths.paths().to_vec()),
        _ => None,
    })
}

/// The existing file whose path `text` is, which the composer then offers to attach.
fn pasted_file(text: &str) -> Option<PastedFile> {
    let path = pasted_file_path(text)?;
    let metadata = std::fs::metadata(&path).ok().filter(|m| m.is_file())?;
    Some(PastedFile {
        name: basename(&path),
        size: metadata.len(),
        text: text.to_owned(),
        path,
    })
}

impl ChatView {
    /// What the question of the paste row reads while a pasted path waits for an answer.
    pub fn paste_confirm(&self) -> Option<String> {
        self.pasted_file.as_ref().map(PastedFile::question)
    }

    /// Whether the row's Paste as text has the keyboard focus.
    pub fn paste_as_text_focused(&self, window: &Window) -> bool {
        self.paste_focus.is_focused(window)
    }

    /// Whether files dragged over the composer are shown as dropping on it: the composer's tint
    /// and prompt, while attaching is on.
    fn shows_drop_prompt(&self) -> bool {
        self.file_drag_over_composer && self.files.enabled
    }

    /// Takes a paste into the composer's text field, and returns whether it did, so that the
    /// field inserts nothing. Copied files attach. Text that is one path to an existing file
    /// asks first, with Paste as text focused, so a reflexive Enter never attaches a file that
    /// was slipped into the clipboard. Any other paste is left to the field. With attachments
    /// turned off nothing is taken.
    pub(super) fn paste_into_composer(
        &mut self,
        item: &ClipboardItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.files.enabled {
            return false;
        }
        if let Some(paths) = clipboard_files(item) {
            self.attach_paths(paths, cx);
            return true;
        }
        let Some(file) = item.text().and_then(|text| pasted_file(&text)) else {
            return false;
        };
        self.pasted_file = Some(file);
        window.focus(&self.paste_focus, cx);
        cx.notify();
        true
    }

    /// Ends the question of the paste row, giving the keyboard back to the composer.
    fn answer_paste(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<PastedFile> {
        let file = self.pasted_file.take()?;
        window.focus(&self.composer_focus(cx), cx);
        cx.notify();
        Some(file)
    }

    /// Pastes the text that was asked about, at the cursor, and attaches nothing.
    fn paste_as_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(file) = self.answer_paste(window, cx) else {
            return;
        };
        self.composer
            .update(cx, |composer, cx| composer.insert(file.text, window, cx));
        self.draft_changed(cx);
    }

    fn attach_pasted(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(file) = self.answer_paste(window, cx) {
            self.attach_paths(vec![file.path], cx);
        }
    }

    /// The row that asks whether to attach a pasted path, while one waits for an answer. Enter
    /// on a focused button and Esc anywhere in the row paste the text.
    pub(super) fn paste_row(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let question = self.paste_confirm()?;
        let theme = cx.theme();
        let paste_as_text = Button::new(PASTE_AS_TEXT_SELECTOR)
            .small()
            .primary()
            .track_focus(&self.paste_focus)
            .label(PASTE_AS_TEXT_LABEL)
            .on_click(cx.listener(|view, _, window, cx| view.paste_as_text(window, cx)));
        let attach = Button::new(PASTE_ATTACH_SELECTOR)
            .small()
            .outline()
            .label(ATTACH_LABEL)
            .on_click(cx.listener(|view, _, window, cx| view.attach_pasted(window, cx)));
        Some(
            h_flex()
                .id(PASTE_ROW_ID)
                .role(Role::Group)
                .aria_label(question.clone())
                .px(ROW_PADDING_X)
                .pb(ROW_PADDING_BOTTOM)
                .gap(ROW_GAP)
                .items_center()
                .text_size(SECONDARY_SIZE)
                .text_color(theme.foreground)
                .on_action(cx.listener(|view, _: &Escape, window, cx| {
                    view.paste_as_text(window, cx);
                }))
                .child(div().min_w_0().truncate().child(question))
                .child(
                    div()
                        .flex_shrink_0()
                        .debug_selector(|| PASTE_AS_TEXT_SELECTOR.to_owned())
                        .child(paste_as_text),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .debug_selector(|| PASTE_ATTACH_SELECTOR.to_owned())
                        .child(attach),
                )
                .into_any_element(),
        )
    }

    /// `card` tinted, with the prompt over it, while files are dragged over the composer.
    pub(super) fn with_drop_prompt(&self, card: Div, cx: &App) -> Div {
        if !self.shows_drop_prompt() {
            return card;
        }
        let theme = cx.theme();
        card.bg(theme.primary.opacity(DROP_TINT_ALPHA))
            .border_color(theme.ring)
            .relative()
            .child(
                div()
                    .id(DROP_TO_ATTACH_SELECTOR)
                    .debug_selector(|| DROP_TO_ATTACH_SELECTOR.to_owned())
                    .role(Role::Status)
                    .aria_label(DROP_PROMPT)
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(HEADING_SIZE)
                    .text_color(theme.primary)
                    .child(DROP_PROMPT),
            )
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::pasted_file_path;

    #[test]
    fn a_whole_paste_that_is_one_absolute_path_or_file_uri_is_a_path() {
        let notes = Some(PathBuf::from("/home/me/my notes.md"));
        for text in [
            "/home/me/my notes.md",
            "  /home/me/my notes.md \n",
            "\"/home/me/my notes.md\"",
            "'/home/me/my notes.md'",
            "file:///home/me/my%20notes.md",
        ] {
            assert_eq!(pasted_file_path(text), notes, "{text:?}");
        }
    }

    #[test]
    fn anything_else_is_not_a_path() {
        for text in [
            "",
            "   ",
            "notes.md",
            "./notes.md",
            "read /home/me/notes.md",
            "\"/home/me/notes.md",
            "\"\"/home/me/notes.md\"\"",
            "/home/me/a.md\n/home/me/b.md",
            "https://example.com/a.md",
            "file://elsewhere/home/me/a.md",
        ] {
            assert_eq!(pasted_file_path(text), None, "{text:?}");
        }
    }
}
