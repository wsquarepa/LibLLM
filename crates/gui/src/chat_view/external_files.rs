//! Files that reach the composer by a drop or a paste rather than the dialog: what a paste
//! offers to attach, the inline row that asks before a pasted path is attached, and the
//! "Drop files to attach" tint. Every file still goes through [`ChatView::attach_paths`].

use std::fs::Metadata;
use std::path::{Component, Path, PathBuf, Prefix};

use adamantine_core::text::{error_chain, format_size};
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
use crate::tokio_bridge;

const DROP_PROMPT: &str = "Drop files to attach";
const PASTE_AS_TEXT_LABEL: &str = "Paste as text";
const PASTE_ROW_ID: &str = "chat-paste-row";
const ATTACH_LABEL: &str = "Attach";
const FILE_URI_SCHEME_PREFIX: &str = "file://";
const LOCAL_HOST: &str = "localhost";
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

/// Whether `path` is absolute and on a local drive or filesystem. A UNC or device path names a
/// network location, which a program must not touch merely because it was pasted: opening it
/// sends the user's credentials to that host. Only Windows parses such prefixes, so elsewhere
/// every absolute path passes.
fn is_local_absolute(path: &Path) -> bool {
    let local_prefix = !matches!(
        path.components().next(),
        Some(Component::Prefix(prefix))
            if !matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
    );
    path.is_absolute() && local_prefix
}

/// The path that `text` is as a whole: one absolute local path or `file://` URI, trimmed and
/// with one pair of surrounding quotes removed. Anything else is `None`: a relative path that
/// prose could happen to match, text over several lines, and any network location, which
/// includes a `file://` URI naming a host other than `localhost`. Does not touch the disk.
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
    let path = if let Some(rest) = text.strip_prefix(FILE_URI_SCHEME_PREFIX) {
        // The authority is read here rather than from the parsed URL, which drops a host that
        // is followed by a drive letter.
        let host = rest.split('/').next().unwrap_or_default();
        if !host.is_empty() && !host.eq_ignore_ascii_case(LOCAL_HOST) {
            return None;
        }
        Url::parse(text).ok()?.to_file_path().ok()?
    } else {
        PathBuf::from(text)
    };
    is_local_absolute(&path).then_some(path)
}

/// The copied files a clipboard holds, which macOS and Windows put there as paths.
fn clipboard_files(item: &ClipboardItem) -> Option<Vec<PathBuf>> {
    item.entries().iter().find_map(|entry| match entry {
        ClipboardEntry::ExternalPaths(paths) => Some(paths.paths().to_vec()),
        _ => None,
    })
}

/// The size of the file at `path`, or `None` when nothing there is a file. Blocks on the
/// filesystem, so it runs off the UI thread.
fn file_size(path: &Path) -> Option<u64> {
    std::fs::metadata(path)
        .ok()
        .filter(Metadata::is_file)
        .map(|metadata| metadata.len())
}

impl ChatView {
    /// What the question of the paste row reads while a pasted path waits for an answer.
    pub fn paste_confirm(&self) -> Option<String> {
        self.pasted_file.as_ref().map(PastedFile::question)
    }

    /// Whether a pasted path is still being looked up, which holds its text back from the field.
    pub fn paste_lookup_busy(&self) -> bool {
        self.paste_lookups > 0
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
    /// field inserts nothing. Copied files attach. Text that is one local path takes the paste
    /// while the path is looked up off the UI thread: an existing file asks first, with Paste as
    /// text focused, so a reflexive Enter never attaches a file that was slipped into the
    /// clipboard, and anything else is pasted as the field would have pasted it. Any other
    /// paste is left to the field. With attachments turned off nothing is taken.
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
        let Some(text) = item.text() else {
            return false;
        };
        let Some(path) = pasted_file_path(&text) else {
            return false;
        };
        let lookup = {
            let path = path.clone();
            tokio_bridge::spawn_blocking(cx, move || file_size(&path))
        };
        self.paste_lookups += 1;
        cx.spawn_in(window, async move |this, cx| {
            let size = lookup.await.unwrap_or_else(|error| {
                tracing::warn!(error = %error_chain(&error), "chat_view.paste_lookup");
                None
            });
            this.update_in(cx, |view, window, cx| {
                view.paste_lookups -= 1;
                match size {
                    Some(size) => view.ask_about_pasted(
                        PastedFile {
                            name: basename(&path),
                            path,
                            text,
                            size,
                        },
                        window,
                        cx,
                    ),
                    None => view.insert_pasted_text(text, window, cx),
                }
            })
            .ok();
        })
        .detach();
        true
    }

    /// Shows the row that asks about `file`. A row still open is answered as Paste as text
    /// first, so no pasted text is lost.
    fn ask_about_pasted(&mut self, file: PastedFile, window: &mut Window, cx: &mut Context<Self>) {
        self.paste_as_text(window, cx);
        self.pasted_file = Some(file);
        window.focus(&self.paste_focus, cx);
        cx.notify();
    }

    /// Ends the question of the paste row, giving the keyboard back to the composer.
    fn answer_paste(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<PastedFile> {
        let file = self.pasted_file.take()?;
        window.focus(&self.composer_focus(cx), cx);
        cx.notify();
        Some(file)
    }

    /// Pastes `text` over the selection, or at the cursor, as the field's own paste does.
    fn insert_pasted_text(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.composer
            .update(cx, |composer, cx| composer.replace(text, window, cx));
        self.draft_changed(cx);
    }

    /// Pastes the text that was asked about and attaches nothing.
    fn paste_as_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(file) = self.answer_paste(window, cx) {
            self.insert_pasted_text(file.text, window, cx);
        }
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

    #[cfg(unix)]
    #[test]
    fn a_whole_paste_that_is_one_absolute_path_or_file_uri_is_a_path() {
        let notes = Some(PathBuf::from("/home/me/my notes.md"));
        for text in [
            "/home/me/my notes.md",
            "  /home/me/my notes.md \n",
            "\"/home/me/my notes.md\"",
            "'/home/me/my notes.md'",
            "file:///home/me/my%20notes.md",
            "file://localhost/home/me/my%20notes.md",
            "file://LOCALHOST/home/me/my%20notes.md",
        ] {
            assert_eq!(pasted_file_path(text), notes, "{text:?}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_whole_paste_that_is_one_drive_path_or_file_uri_is_a_path() {
        let notes = Some(PathBuf::from(r"C:\Users\me\my notes.md"));
        for text in [
            r"C:\Users\me\my notes.md",
            "  C:\\Users\\me\\my notes.md \n",
            "\"C:\\Users\\me\\my notes.md\"",
            "file:///C:/Users/me/my%20notes.md",
            "file://localhost/C:/Users/me/my%20notes.md",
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
            "~/notes.md",
            "read /home/me/notes.md",
            "\"/home/me/notes.md",
            "\"\"/home/me/notes.md\"\"",
            "/home/me/a.md\n/home/me/b.md",
            "https://example.com/a.md",
        ] {
            assert_eq!(pasted_file_path(text), None, "{text:?}");
        }
    }

    #[test]
    fn a_file_uri_naming_another_host_is_not_a_path() {
        for text in [
            "file://attacker.example/share/a.md",
            "file://attacker.example/C:/share/a.md",
            "file://192.0.2.1/share/a.md",
            "\"file://attacker.example/share/a.md\"",
        ] {
            assert_eq!(pasted_file_path(text), None, "{text:?}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_unc_or_device_path_is_not_a_path() {
        for text in [
            r"\\attacker.example\share\a.md",
            "//attacker.example/share/a.md",
            r"\\?\UNC\attacker.example\share\a.md",
            r"\\.\pipe\a",
            r"\\?\Volume{01234567-89ab-cdef-0123-456789abcdef}\a.md",
        ] {
            assert_eq!(pasted_file_path(text), None, "{text:?}");
        }
        assert!(pasted_file_path(r"\\?\C:\Users\me\a.md").is_some());
    }

    #[cfg(unix)]
    #[test]
    fn a_backslash_unc_path_is_not_a_path_where_it_is_not_absolute() {
        assert_eq!(pasted_file_path(r"\\attacker.example\share\a.md"), None);
    }
}
