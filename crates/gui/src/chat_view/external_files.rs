//! Files that reach the composer by a drop or a paste rather than the dialog: what a paste
//! offers to attach, the inline row that asks before a pasted path is attached, and the
//! "Drop files to attach" tint. Every file still goes through [`ChatView::attach_paths`].

use std::fs::Metadata;
use std::ops::Range;
use std::path::{Component, Path, PathBuf, Prefix};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use adamantine_core::text::{error_chain, format_size};
use gpui::{
    AnyElement, App, ClipboardEntry, ClipboardItem, Context, Div, InteractiveElement as _,
    IntoElement as _, ParentElement as _, Pixels, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Task, Window, div, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Escape;
use gpui_component::{ActiveTheme as _, Sizable as _, h_flex};
use tokio::sync::oneshot;
use url::Url;

use super::attach::basename;
use super::{ChatView, DROP_TO_ATTACH_SELECTOR, PASTE_AS_TEXT_SELECTOR, PASTE_ATTACH_SELECTOR};
use crate::theme::type_scale::{HEADING_SIZE, SECONDARY_SIZE};
use crate::tokio_bridge::{self, TokioBridgeError};

const DROP_PROMPT: &str = "Drop files to attach";
const PASTE_AS_TEXT_LABEL: &str = "Paste as text";
const PASTE_ROW_ID: &str = "chat-paste-row";
const ATTACH_LABEL: &str = "Attach";
const FILE_URI_SCHEME_PREFIX: &str = "file://";
const LOCAL_HOST: &str = "localhost";
/// How long a pasted path may take to look up before its offer is dropped. A local lookup takes
/// microseconds; one this slow is on an unanswering mount, and the text is already pasted.
const LOOKUP_LIMIT: Duration = Duration::from_secs(1);
/// How many lookups may hold a thread at once. A lookup stuck in the filesystem keeps its thread
/// past its limit, until the filesystem answers, so without a bound every paste of a path on a
/// hung mount would park one more; beyond it a pasted path is not offered.
const MAX_RUNNING_LOOKUPS: usize = 4;
const LOOKUP_THREAD_NAME: &str = "adamantine-paste-lookup";
/// The share of the theme's primary colour that tints the composer card during a drag.
const DROP_TINT_ALPHA: f32 = 0.1;
const PROMPT_PADDING_X: Pixels = px(12.);
const PROMPT_PADDING_Y: Pixels = px(6.);
const ROW_PADDING_X: Pixels = px(12.);
const ROW_PADDING_BOTTOM: Pixels = px(6.);
const ROW_GAP: Pixels = px(8.);

/// A path to a file pasted into the draft as text, which the composer offers to attach in its
/// place for as long as the draft stays as the paste left it.
pub(super) struct PasteOffer {
    /// The bytes of the draft that the paste inserted, which Attach takes out again.
    range: Range<usize>,
    /// The draft as the paste left it. Any other draft ends the offer.
    draft: SharedString,
    path: PathBuf,
    /// The file's name and size, once the lookup has found it, which shows the row.
    found: Option<(String, u64)>,
    /// Looks the path up. It ends with the offer.
    _lookup: Task<()>,
}

/// Holds one of the [`MAX_RUNNING_LOOKUPS`] places counted by `running` until its thread is done.
struct LookupSlot {
    running: Arc<AtomicUsize>,
}

impl LookupSlot {
    /// Takes one of the places `running` counts, or `None` while every one is held.
    fn take(running: &Arc<AtomicUsize>) -> Option<Self> {
        running
            .try_update(Ordering::AcqRel, Ordering::Acquire, |held| {
                (held < MAX_RUNNING_LOOKUPS).then_some(held + 1)
            })
            .ok()
            .map(|_| Self {
                running: Arc::clone(running),
            })
    }
}

impl Drop for LookupSlot {
    fn drop(&mut self) {
        self.running.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Why a lookup of a pasted path found nothing.
#[derive(Debug, thiserror::Error)]
enum LookupError {
    #[error("the lookup took longer than its limit")]
    TimedOut,
    #[error("could not start the lookup's thread")]
    Spawn(#[source] std::io::Error),
    #[error("the lookup's thread ended without an answer")]
    Abandoned,
    #[error("the lookup's task did not finish")]
    Task(#[source] TokioBridgeError),
}

/// Runs `stat` on a thread of its own, which holds `slot` until `stat` returns, and waits at
/// most `limit` for its answer. Runs inside a tokio runtime, for the timer.
///
/// The thread is deliberately not one of the runtime's blocking threads: dropping a tokio
/// runtime waits for every blocking task without limit, and GPUI drops its globals, the GUI's
/// runtime among them, while the app quits. A stat stuck on a hung mount would then keep the app
/// from quitting. A thread of its own is left behind instead and ends with the process.
async fn look_up_within(
    slot: LookupSlot,
    limit: Duration,
    stat: impl FnOnce() -> Option<u64> + Send + 'static,
) -> Result<Option<u64>, LookupError> {
    let (answer, answered) = oneshot::channel();
    std::thread::Builder::new()
        .name(LOOKUP_THREAD_NAME.to_owned())
        .spawn(move || {
            let size = stat();
            // Given back before the answer, so whoever reads the answer finds the slot free.
            drop(slot);
            // The receiver is gone once the lookup has timed out, and nobody waits any more.
            answer.send(size).ok();
        })
        .map_err(LookupError::Spawn)?;
    match tokio::time::timeout(limit, answered).await {
        Ok(Ok(size)) => Ok(size),
        Ok(Err(_)) => Err(LookupError::Abandoned),
        Err(_) => Err(LookupError::TimedOut),
    }
}

/// The bytes of `after` that a paste of `text` over `selection` of `before` inserted, when
/// `after` is exactly `before` with that one paste made, which a paste at several cursors is
/// not.
fn pasted_range(
    before: &str,
    selection: Range<usize>,
    text: &str,
    after: &str,
) -> Option<Range<usize>> {
    let kept_before = before.get(..selection.start)?;
    let kept_after = before.get(selection.end..)?;
    let one_paste = after.len() == kept_before.len() + text.len() + kept_after.len()
        && after.starts_with(kept_before)
        && after.ends_with(kept_after)
        && after.get(selection.start..selection.start + text.len()) == Some(text);
    one_paste.then(|| selection.start..selection.start + text.len())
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
    /// What the question of the paste row reads while it is shown.
    pub fn paste_confirm(&self, cx: &App) -> Option<String> {
        let (name, size) = self.current_paste_offer(cx)?.found.as_ref()?;
        Some(format!("Attach {name} ({})?", format_size(*size)))
    }

    /// The paste offer, while the draft is as its paste left it. Some edits, such as a command
    /// the drawer fills in, set the draft without reporting a change, so this is checked again
    /// wherever the offer is used.
    fn current_paste_offer(&self, cx: &App) -> Option<&PasteOffer> {
        let draft = self.composer.read(cx).value();
        self.paste_offer
            .as_ref()
            .filter(|offer| offer.draft == draft)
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
    /// field inserts nothing. Copied files attach. Text is always left to the field, which pastes
    /// it at once; when it is one local path, the path is then looked up off the UI thread, and
    /// an existing file is offered for attaching in the text's place. With attachments turned
    /// off nothing is taken and nothing is offered.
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
        if let Some(text) = item.text()
            && let Some(path) = pasted_file_path(&text)
        {
            let composer = self.composer.read(cx);
            let before = composer.value();
            let selection = composer.selected_range();
            // Runs once the field's own paste, which comes after this hook, has edited the draft.
            cx.defer_in(window, move |view, window, cx| {
                view.look_up_pasted(path, &text, &before, selection, window, cx);
            });
        }
        false
    }

    /// Starts looking up `path`, which the field has just pasted as `text` over `selection` of
    /// the draft `before`, unless the draft is not exactly that one paste, as when the field took
    /// no paste or pasted at several cursors. Supersedes any earlier offer.
    fn look_up_pasted(
        &mut self,
        path: PathBuf,
        text: &str,
        before: &str,
        selection: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.end_paste_offer(window, cx);
        let draft = self.composer.read(cx).value();
        let Some(range) = pasted_range(before, selection, text, &draft) else {
            return;
        };
        let Some(slot) = LookupSlot::take(&self.running_lookups) else {
            tracing::warn!(
                running = MAX_RUNNING_LOOKUPS,
                result = "skipped",
                "chat_view.paste_lookup"
            );
            return;
        };
        let looked_up = path.clone();
        let size = tokio_bridge::spawn(
            cx,
            look_up_within(slot, LOOKUP_LIMIT, move || file_size(&looked_up)),
        );
        let lookup = cx.spawn_in(window, async move |this, cx| {
            let size = match size.await.map_err(LookupError::Task).and_then(|size| size) {
                Ok(size) => size,
                Err(LookupError::TimedOut) => {
                    tracing::info!(result = "timed_out", "chat_view.paste_lookup");
                    None
                }
                Err(error) => {
                    tracing::warn!(error = %error_chain(&error), "chat_view.paste_lookup");
                    None
                }
            };
            this.update_in(cx, |view, window, cx| {
                view.pasted_looked_up(size, window, cx);
            })
            .ok();
        });
        self.paste_offer = Some(PasteOffer {
            range,
            draft,
            path,
            found: None,
            _lookup: lookup,
        });
    }

    /// Shows the paste row when the lookup found a file, of the given size, the offer still stands,
    /// and the keyboard is still in the composer, which the row then takes. Otherwise the offer ends.
    fn pasted_looked_up(&mut self, size: Option<u64>, window: &mut Window, cx: &mut Context<Self>) {
        let in_composer = self.composer_focus(cx).is_focused(window);
        let draft = self.composer.read(cx).value();
        let Some(offer) = self.paste_offer.as_mut() else {
            return;
        };
        match size {
            Some(size) if in_composer && offer.draft == draft => {
                offer.found = Some((basename(&offer.path), size));
                window.focus(&self.paste_focus, cx);
            }
            _ => self.paste_offer = None,
        }
        cx.notify();
    }

    /// Ends the paste offer once the draft is no longer as its paste left it. Called on every
    /// change to the draft, which comes from the keyboard in the composer, so the row never has
    /// the focus to give back.
    pub(super) fn drop_stale_paste_offer(&mut self, cx: &mut Context<Self>) {
        let draft = self.composer.read(cx).value();
        if self
            .paste_offer
            .as_ref()
            .is_some_and(|offer| offer.draft != draft)
        {
            self.paste_offer = None;
            cx.notify();
        }
    }

    /// Ends the paste offer, its lookup included, and gives the keyboard back to the composer
    /// if the row had it. The pasted text stays in the draft. Returns the offer.
    pub(super) fn end_paste_offer(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<PasteOffer> {
        let offer = self.paste_offer.take()?;
        if self.paste_row_focus.contains_focused(window, cx) {
            window.focus(&self.composer_focus(cx), cx);
        }
        cx.notify();
        Some(offer)
    }

    /// Paste as text: keeps the pasted text and attaches nothing.
    fn keep_pasted_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.end_paste_offer(window, cx);
    }

    /// Attach: takes the pasted text out of the draft and attaches its file instead.
    fn attach_pasted(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.current_paste_offer(cx).is_some();
        let Some(offer) = self.end_paste_offer(window, cx).filter(|_| current) else {
            return;
        };
        self.composer.update(cx, |composer, cx| {
            composer.set_selected_range(offer.range, cx);
            composer.replace("", window, cx);
        });
        self.attach_paths(vec![offer.path], cx);
    }

    /// The row that asks whether to attach a pasted path's file in place of the text, once the
    /// file is found. Enter on Paste as text, which has the focus, and Esc anywhere in the row
    /// keep the text.
    pub(super) fn paste_row(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let question = self.paste_confirm(cx)?;
        let theme = cx.theme();
        let paste_as_text = Button::new(PASTE_AS_TEXT_SELECTOR)
            .small()
            .primary()
            .track_focus(&self.paste_focus)
            .label(PASTE_AS_TEXT_LABEL)
            .on_click(cx.listener(|view, _, window, cx| view.keep_pasted_text(window, cx)));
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
                .track_focus(&self.paste_row_focus)
                .on_action(cx.listener(|view, _: &Escape, window, cx| {
                    view.keep_pasted_text(window, cx);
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
                h_flex().absolute().inset_0().justify_center().child(
                    div()
                        .id(DROP_TO_ATTACH_SELECTOR)
                        .debug_selector(|| DROP_TO_ATTACH_SELECTOR.to_owned())
                        .role(Role::Status)
                        .aria_label(DROP_PROMPT)
                        .px(PROMPT_PADDING_X)
                        .py(PROMPT_PADDING_Y)
                        .rounded(theme.radius)
                        // Solid, because files attached already are under the words.
                        .bg(theme.primary)
                        .text_size(HEADING_SIZE)
                        .text_color(theme.primary_foreground)
                        .child(DROP_PROMPT),
                ),
            )
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;
    use std::thread;
    use std::time::{Duration, Instant};

    use super::{
        LookupError, LookupSlot, MAX_RUNNING_LOOKUPS, look_up_within, pasted_file_path,
        pasted_range,
    };

    const PATIENCE: Duration = Duration::from_secs(5);

    #[test]
    fn a_paste_at_the_selection_is_found_and_any_other_edit_is_not() {
        assert_eq!(pasted_range("See ", 4..4, "/a", "See /a"), Some(4..6));
        assert_eq!(pasted_range("replace me", 0..10, "/a", "/a"), Some(0..2));
        assert_eq!(pasted_range("é and", 2..2, "/a", "é/a and"), Some(2..4));
        assert_eq!(pasted_range("See ", 4..4, "/a", "See "), None, "no paste");
        assert_eq!(
            pasted_range("x\ny", 0..0, "/a", "/ax\n/ay"),
            None,
            "a paste at two cursors, the active one first"
        );
        assert_eq!(
            pasted_range("x\ny", 2..2, "/a", "/ax\n/ay"),
            None,
            "a paste at two cursors, the active one last"
        );
    }

    #[test]
    fn no_more_than_the_cap_of_lookups_hold_a_slot_at_once() {
        let running = Arc::new(AtomicUsize::new(0));
        let mut taken: Vec<LookupSlot> = (0..MAX_RUNNING_LOOKUPS)
            .map(|_| LookupSlot::take(&running).expect("a slot is free"))
            .collect();
        assert!(LookupSlot::take(&running).is_none(), "the cap is reached");
        assert!(
            LookupSlot::take(&Arc::default()).is_some(),
            "another chat counts its own lookups"
        );
        taken.pop();
        assert!(
            LookupSlot::take(&running).is_some(),
            "a freed slot is taken again"
        );
    }

    #[test]
    fn a_stuck_lookup_times_out_keeps_its_slot_and_never_holds_up_its_runtime() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .expect("the runtime starts");
        let (release, released) = mpsc::channel::<()>();
        let running = Arc::new(AtomicUsize::new(0));
        let slot = LookupSlot::take(&running).expect("a slot is free");

        let answer = runtime.block_on(look_up_within(slot, Duration::from_millis(10), move || {
            released.recv().ok();
            Some(1)
        }));

        assert!(matches!(answer, Err(LookupError::TimedOut)), "{answer:?}");
        assert_eq!(running.load(Ordering::Acquire), 1);
        let (dropped, runtime_dropped) = mpsc::channel();
        thread::spawn(move || {
            drop(runtime);
            dropped.send(()).ok();
        });
        assert!(
            runtime_dropped.recv_timeout(PATIENCE).is_ok(),
            "dropping the runtime, as quitting does, waits for the stuck lookup"
        );
        release.send(()).expect("the lookup still waits");
        let deadline = Instant::now() + PATIENCE;
        while running.load(Ordering::Acquire) != 0 {
            assert!(Instant::now() < deadline, "the slot is never given back");
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn a_lookup_within_its_limit_answers() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .expect("the runtime starts");
        let slot = LookupSlot::take(&Arc::default()).expect("a slot is free");

        let answer = runtime.block_on(look_up_within(slot, PATIENCE, || Some(7)));

        assert!(matches!(answer, Ok(Some(7))), "{answer:?}");
    }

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
