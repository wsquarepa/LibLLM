//! The theme editor's form: a name, a Light/Dark mode and the colours, over the theme object
//! the draft started from. The draft is that object with the form's name, mode and changed
//! colours written into it, so every key the form does not show is kept.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use adamantine_app::theme_store::{Mode, ThemeBaseline, ThemeEdit, same_theme_name};
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Role,
    SharedString, Subscription, Window, div, prelude::*,
};
use gpui_component::button::Button;
use gpui_component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use serde_json::{Map, Value};

use super::editor::{
    BadName, DraftHead, EditorEvent, EditorId, LibraryEditor, Refusal, editor_page,
};
use super::grid::Layout;
use super::theme_colours::{ColourChanged, ThemeColours};
use super::{Kind, LibraryEvent, ThemeDraftRequest};
use crate::confirm;
use crate::dialog_controls::{field_label, labelled_button};
use crate::feedback_line::{Tone, summed_up_line};
use crate::radio_group::{RadioOption, radio_group};
use crate::theme::mode_label;
use crate::theme::type_scale::SUPPORTING_SIZE;

pub const THEME_EDITOR_SELECTOR: &str = "theme-editor";
pub const THEME_EDITOR_MODE_SELECTOR: &str = "theme-editor-mode";
pub const THEME_EDITOR_RESET_COLOURS_SELECTOR: &str = "theme-editor-reset-colours";

pub const THEME_FILE_NOTICE_SELECTOR: &str = "theme-editor-file-notice";
pub const THEME_FILE_RELOAD_SELECTOR: &str = "theme-editor-file-reload";
pub const THEME_FILE_KEEP_EDITING_SELECTOR: &str = "theme-editor-file-keep-editing";
/// The one row of the notice where the window is narrow.
const THEME_FILE_LINE_SELECTOR: &str = "theme-editor-file-line";

/// Names the Mode option for `mode`.
pub fn theme_mode_selector(mode: Mode) -> &'static str {
    match mode {
        Mode::Light => "theme-editor-mode-light",
        Mode::Dark => "theme-editor-mode-dark",
    }
}

const RESET_COLOURS: &str = "Reset all colours";
const NEW_THEME_TITLE: &str = "New theme";
const FILE_CHANGED: &str = "This theme's file changed on disk";
const FILE_DELETED: &str = "The file was deleted. Save writes the draft to it again.";
const SAVE_AGAIN: &str = "Save again to write the draft over it.";
/// Why a save was refused while the notice offers Keep editing.
const PRESS_KEEP_EDITING: &str = "Press Keep editing to save over the changed file.";
const MODES: [Mode; 2] = [Mode::Light, Mode::Dark];
const MODE_LABEL: &str = "Mode";

/// The key and label of each colour that drives the rest, at the top of the editor.
const BASE_COLOURS: [(&str, &str); 26] = [
    ("background", "Background"),
    ("foreground", "Foreground"),
    ("border", "Border"),
    ("input.border", "Input border"),
    ("ring", "Focus ring"),
    ("selection.background", "Selection"),
    ("muted.background", "Muted"),
    ("muted.foreground", "Muted foreground"),
    ("primary.background", "Primary"),
    ("primary.foreground", "Primary foreground"),
    ("secondary.background", "Secondary"),
    ("secondary.foreground", "Secondary foreground"),
    ("accent.background", "Accent"),
    ("accent.foreground", "Accent foreground"),
    ("danger.background", "Danger"),
    ("danger.foreground", "Danger foreground"),
    ("success.background", "Success"),
    ("warning.background", "Warning"),
    ("info.background", "Info"),
    ("sidebar.background", "Sidebar"),
    ("sidebar.foreground", "Sidebar foreground"),
    ("sidebar.border", "Sidebar border"),
    ("sidebar.accent.background", "Sidebar accent"),
    ("sidebar.accent.foreground", "Sidebar accent foreground"),
    ("sidebar.primary.background", "Sidebar primary"),
    ("sidebar.primary.foreground", "Sidebar primary foreground"),
];

/// A stored theme an editor edits.
pub(super) struct StoredFile {
    pub(super) name: String,
    pub(super) path: PathBuf,
}

/// What an editor opens on.
pub(super) struct ThemeStart {
    /// The stored theme the draft edits, or `None` for a theme no file holds yet.
    pub(super) stored: Option<StoredFile>,
    pub(super) name: String,
    pub(super) mode: Mode,
    /// The theme object the draft starts from, whose keys the form does not show are kept.
    pub(super) theme: Rc<Map<String, Value>>,
    /// The names of the other themes, which the draft's may not take, ignoring case.
    pub(super) taken: Vec<String>,
}

/// What a save stores.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ThemeDraft {
    /// The stored theme the edit is saved into, or `None` to store a new theme.
    pub(crate) stored: Option<StoredDraft>,
    /// The whole draft: the theme object it is shown on with the edit written into it.
    pub(crate) theme: Map<String, Value>,
    pub(crate) edit: ThemeEdit,
}

/// A draft as a save stored it in the file `path`.
pub(crate) struct StoredThemeDraft {
    pub(crate) path: PathBuf,
    pub(crate) draft: ThemeDraft,
}

/// Where a draft of a stored theme is saved.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct StoredDraft {
    /// The name the theme's file holds as last listed, which the config's slots may name.
    pub(crate) name: String,
    /// The file the editor opened, which the save writes.
    pub(crate) path: PathBuf,
    /// What the user last saw the file hold, which it must hold still to be written.
    pub(crate) baseline: ThemeBaseline,
}

/// The edited theme's file as the themes folder was last listed. A valid theme is compared as
/// the theme object the store parsed, not as bytes, so a hand edit that only reformats the file
/// or reorders its keys changes nothing the draft or a save would act on, and is no change.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum ThemeFile {
    /// It holds a valid theme called `name`, whose theme object is `theme`.
    Theme {
        name: String,
        theme: Rc<Map<String, Value>>,
    },
    /// It is not a valid theme, for `reason`. It is compared by its bytes, `None` when they could
    /// not be read, since the listing has no theme object for it.
    Invalid {
        reason: SharedString,
        contents: Option<Arc<[u8]>>,
    },
    Deleted,
}

impl ThemeFile {
    /// What a save requires the file to hold still once the user has seen it hold this.
    fn baseline(&self) -> ThemeBaseline {
        match self {
            Self::Theme { theme, .. } => ThemeBaseline::Theme((**theme).clone()),
            Self::Invalid { contents, .. } => ThemeBaseline::Contents(contents.clone()),
            Self::Deleted => ThemeBaseline::Contents(None),
        }
    }
}

pub struct ThemeEditor {
    start: ThemeStart,
    /// The edited theme's file as last listed, while it is not what the draft started from.
    on_disk: Option<ThemeFile>,
    /// Whether the notice about `on_disk` is due. Keep editing dismisses it until the file
    /// changes again.
    notice: bool,
    /// What the user last saw the file hold, while it is not what the draft started from: the
    /// `on_disk` they kept editing over. A save requires the file to hold it still.
    accepted: Option<ThemeFile>,
    head: DraftHead,
    mode: Mode,
    /// One per mode of [`MODES`], in order.
    mode_focus: [FocusHandle; MODES.len()],
    colours: Entity<ThemeColours>,
    _colour_changes: Subscription,
}

impl EventEmitter<EditorEvent> for ThemeEditor {}

impl ThemeEditor {
    pub(super) fn new(start: ThemeStart, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let head = DraftHead::new(&start.name, NEW_THEME_TITLE, window, cx);
        let colours = cx.new(|cx| ThemeColours::new(&start.theme, &BASE_COLOURS, window, cx));
        let colour_changes =
            cx.subscribe(&colours, |editor: &mut Self, _, _: &ColourChanged, cx| {
                editor.changed(cx);
                editor.preview(cx);
            });
        Self {
            mode: start.mode,
            mode_focus: std::array::from_fn(|_| cx.focus_handle()),
            start,
            on_disk: None,
            notice: false,
            accepted: None,
            head,
            colours,
            _colour_changes: colour_changes,
        }
    }

    /// The accessible label of the notice that the theme's file changed on disk, while it shows.
    pub fn file_notice(&self) -> Option<String> {
        let on_disk = self.on_disk.as_ref().filter(|_| self.notice)?;
        Some(match file_change_reason(on_disk) {
            Some(reason) => format!("{FILE_CHANGED}. {reason}"),
            None => FILE_CHANGED.to_owned(),
        })
    }

    /// The file of the stored theme the draft edits.
    pub(super) fn file(&self) -> Option<&Path> {
        self.start
            .stored
            .as_ref()
            .map(|stored| stored.path.as_path())
    }

    /// Takes in what the themes folder now holds in the draft's file, and makes the notice due
    /// when that changed since the last listing and is not what the draft started from.
    pub(super) fn file_listed(&mut self, listed: ThemeFile, cx: &mut Context<Self>) {
        let started = self.start.stored.as_ref().map(|stored| ThemeFile::Theme {
            name: stored.name.clone(),
            theme: self.start.theme.clone(),
        });
        let on_disk = (Some(&listed) != started.as_ref()).then_some(listed);
        if on_disk != self.on_disk {
            // Keep editing is then no longer what lets a save through.
            if matches!(on_disk, None | Some(ThemeFile::Deleted)) {
                self.head.withdraw(PRESS_KEEP_EDITING);
            }
            self.notice = on_disk.is_some();
            self.on_disk = on_disk;
            cx.notify();
        }
        // The file holds what the user has seen, whether as the draft started or as kept.
        if !self.notice {
            self.accepted = self.on_disk.clone();
        }
    }

    /// Dismisses the notice and shows the draft as a save now writes it: over the file's current
    /// theme, when the file holds one.
    fn keep_editing(&mut self, cx: &mut Context<Self>) {
        self.notice = false;
        self.accepted = self.on_disk.clone();
        self.head.withdraw(PRESS_KEEP_EDITING);
        self.preview(cx);
    }

    /// Says that the save was refused because the file no longer held what the user last saw, with
    /// the notice about what it holds now.
    pub(super) fn file_changed_under_save(&mut self, cx: &mut Context<Self>) {
        match self.on_disk {
            // The notice says Save writes the draft to the file again.
            Some(ThemeFile::Deleted) => {
                self.head.clear();
                self.notice = true;
            }
            Some(_) => {
                self.head
                    .refuse(Refusal::Form(PRESS_KEEP_EDITING.to_owned()));
                self.notice = true;
            }
            None => {
                let reason = format!("{FILE_CHANGED}. {SAVE_AGAIN}");
                self.head.refuse(Refusal::Form(reason));
            }
        }
        cx.notify();
    }

    /// Where a save of a stored theme writes, and what the file must hold still.
    fn stored_draft(&self) -> Option<StoredDraft> {
        let stored = self.start.stored.as_ref()?;
        let name = match &self.on_disk {
            Some(ThemeFile::Theme { name, .. }) => name.clone(),
            _ => stored.name.clone(),
        };
        let baseline = match (&self.on_disk, &self.accepted) {
            // The notice about a deleted file says Save writes the draft to it again, so a save
            // while it shows is deliberate.
            (Some(ThemeFile::Deleted), _) => ThemeBaseline::Contents(None),
            (_, Some(file)) => file.baseline(),
            (_, None) => ThemeBaseline::Theme((*self.start.theme).clone()),
        };
        Some(StoredDraft {
            name,
            path: stored.path.clone(),
            baseline,
        })
    }

    /// The file's current theme object, once the file changed under the draft and the user kept
    /// editing over it: the object a save edits.
    fn kept_theme(&self) -> Option<&Map<String, Value>> {
        match (&self.on_disk, self.notice) {
            (Some(ThemeFile::Theme { theme, .. }), false) => Some(theme),
            _ => None,
        }
    }

    fn typed_name(&self, cx: &App) -> String {
        self.head.name(cx).trim().to_owned()
    }

    /// The name, mode and colours of the form that differ from what the draft started with.
    fn edit(&self, cx: &App) -> ThemeEdit {
        ThemeEdit {
            name: self.typed_name(cx),
            mode: self.mode,
            colours: self.colours.read(cx).changes(&self.start.theme, cx),
        }
    }

    /// What a save writes into the file. Once the file changed on disk under the draft, that is
    /// every colour the form shows, not only the changed ones, so the saved file holds the draft
    /// wherever the form shows it and the file's own content everywhere else.
    fn saved_edit(&self, cx: &App) -> ThemeEdit {
        let mut edit = self.edit(cx);
        if self.on_disk.is_some() {
            edit.colours = self.colours.read(cx).all_values(cx);
        }
        edit
    }

    /// The draft as one theme object: the edit written into the theme object the draft started
    /// from, or, once the user kept editing over a changed file, what a save writes into that
    /// file's theme object.
    fn theme(&self, cx: &App) -> Map<String, Value> {
        let (mut theme, edit) = match self.kept_theme() {
            Some(kept) => (kept.clone(), self.saved_edit(cx)),
            None => ((*self.start.theme).clone(), self.edit(cx)),
        };
        edit.apply(&mut theme);
        theme
    }

    /// Why the name typed cannot be saved because another theme has it, ignoring case.
    fn name_clash(&self, cx: &App) -> Option<String> {
        let name = self.typed_name(cx);
        self.start
            .taken
            .iter()
            .find(|taken| same_theme_name(taken, &name))
            .map(|taken| format!("A theme called {taken:?} already exists"))
    }

    /// Asks for the draft to be shown on the window, while every colour can be read.
    fn preview(&mut self, cx: &mut Context<Self>) {
        if self.colours.read(cx).is_valid(cx) {
            cx.emit(EditorEvent::Preview(self.theme(cx)));
        }
        cx.notify();
    }

    fn set_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        if self.mode != mode {
            self.mode = mode;
            self.changed(cx);
            self.preview(cx);
        }
    }

    fn mode_field(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let options = MODES.map(|mode| RadioOption {
            id: mode.as_str(),
            label: mode_label(mode),
            selector: theme_mode_selector(mode),
            tooltip: None,
        });
        let chosen = MODES
            .iter()
            .position(|mode| *mode == self.mode)
            .unwrap_or(0);
        v_flex().gap_1().child(field_label(MODE_LABEL)).child(
            div()
                .debug_selector(|| THEME_EDITOR_MODE_SELECTOR.to_owned())
                .child(radio_group(
                    THEME_EDITOR_MODE_SELECTOR,
                    MODE_LABEL,
                    &options,
                    chosen,
                    &self.mode_focus,
                    |editor: &mut Self, position, cx| {
                        if let Some(&mode) = MODES.get(position) {
                            editor.set_mode(mode, cx);
                        }
                    },
                    cx,
                )),
        )
    }

    fn confirm_reset_colours(&self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.typed_name(cx);
        let name = if name.is_empty() {
            self.head.title()
        } else {
            &name
        };
        let editor = cx.entity().downgrade();
        confirm::destructive(
            RESET_COLOURS,
            format!(
                "Reset all colours in {name:?}? Every colour in this editor, the base colours included, goes back to its default for the theme's mode. The theme file changes when you save."
            ),
            RESET_COLOURS,
            window,
            cx,
            move |window, cx| {
                if let Some(editor) = editor.upgrade() {
                    editor.update(cx, |editor, cx| {
                        editor
                            .colours
                            .update(cx, |colours, cx| colours.reset(window, cx));
                        editor.changed(cx);
                        editor.preview(cx);
                    });
                }
            },
        );
    }

    /// The notice that the file changed on disk, with Reload, which only a valid theme in the file
    /// enables, and Keep editing. A narrow window has one row for it, with why the file cannot be
    /// loaded behind Details.
    fn file_notice_view(&self, layout: Layout, cx: &Context<Self>) -> Option<AnyElement> {
        let label = self.file_notice()?;
        let on_disk = self.on_disk.as_ref()?;
        let reason = file_change_reason(on_disk);
        let reloadable = matches!(on_disk, ThemeFile::Theme { .. });
        let reload = Button::new(THEME_FILE_RELOAD_SELECTOR)
            .debug_selector(|| THEME_FILE_RELOAD_SELECTOR.to_owned())
            .label("Reload")
            .disabled(!reloadable)
            .on_click(cx.listener(|_, _, _, cx| cx.emit(EditorEvent::Reload)));
        let keep_editing = Button::new(THEME_FILE_KEEP_EDITING_SELECTOR)
            .debug_selector(|| THEME_FILE_KEEP_EDITING_SELECTOR.to_owned())
            .label("Keep editing")
            .on_click(cx.listener(|editor, _, _, cx| editor.keep_editing(cx)));
        let notice = v_flex()
            .id(THEME_FILE_NOTICE_SELECTOR)
            .debug_selector(|| THEME_FILE_NOTICE_SELECTOR.to_owned());
        let notice = match layout {
            Layout::Wide => notice
                .role(Role::Alert)
                .aria_label(label)
                .gap_2()
                .p_2()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().warning)
                .child(div().text_sm().child(FILE_CHANGED))
                .when_some(reason, |notice, reason| {
                    notice.child(div().text_size(SUPPORTING_SIZE).child(reason))
                })
                .child(h_flex().gap_2().child(reload).child(keep_editing)),
            Layout::Narrow => {
                let report = match reason {
                    Some(reason) => format!("{FILE_CHANGED}\n{reason}").into(),
                    None => FILE_CHANGED.into(),
                };
                let ways_out = h_flex()
                    .flex_shrink_0()
                    .gap_2()
                    .child(reload.small())
                    .child(keep_editing.small());
                notice.child(
                    summed_up_line(
                        THEME_FILE_LINE_SELECTOR,
                        "Theme file",
                        FILE_CHANGED.into(),
                        report,
                        Tone::Warning,
                    )
                    .spoken(Some(label.into()))
                    .action(Some(ways_out.into_any_element())),
                )
            }
        };
        Some(notice.into_any_element())
    }

    fn reset_button(&self, cx: &Context<Self>) -> Button {
        labelled_button(
            THEME_EDITOR_RESET_COLOURS_SELECTOR,
            None,
            RESET_COLOURS,
            None,
        )
        .on_click(cx.listener(|editor, _, window, cx| editor.confirm_reset_colours(window, cx)))
    }
}

/// What the notice says beyond its heading about `on_disk`: why Reload cannot load it.
fn file_change_reason(on_disk: &ThemeFile) -> Option<SharedString> {
    match on_disk {
        ThemeFile::Theme { .. } => None,
        ThemeFile::Invalid { reason, .. } => Some(format!("It cannot be loaded: {reason}").into()),
        ThemeFile::Deleted => Some(FILE_DELETED.into()),
    }
}

impl LibraryEditor for ThemeEditor {
    const KIND: Kind = Kind::Theme;

    type Stored = StoredThemeDraft;

    fn head(&self) -> &DraftHead {
        &self.head
    }

    fn head_mut(&mut self) -> &mut DraftHead {
        &mut self.head
    }

    /// Says at once whether another theme has the name typed, in place of why the last save was
    /// refused, as the draft that was about changed.
    fn changed(&mut self, cx: &mut Context<Self>) {
        self.head.clear();
        if let Some(clash) = self.name_clash(cx) {
            self.head.refuse(Refusal::Name(BadName::Taken, clash));
        }
        cx.notify();
    }

    fn is_dirty(&self, cx: &App) -> bool {
        let edit = self.edit(cx);
        edit.name != self.start.name || edit.mode != self.start.mode || !edit.colours.is_empty()
    }

    fn save(
        &mut self,
        editor: EditorId,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<LibraryEvent, Refusal> {
        // The fields of the colours that cannot be read say so even when the name is refused.
        self.colours.update(cx, |colours, cx| colours.check(cx));
        self.request(editor, cx)
    }

    fn request(&self, editor: EditorId, cx: &App) -> Result<LibraryEvent, Refusal> {
        if self.typed_name(cx).is_empty() {
            return Err(Refusal::Name(
                BadName::Missing,
                "A theme needs a name".to_owned(),
            ));
        }
        if let Some(clash) = self.name_clash(cx) {
            return Err(Refusal::Name(BadName::Taken, clash));
        }
        match self.colours.read(cx).invalid_count(cx) {
            0 => {
                let draft = ThemeDraft {
                    stored: self.stored_draft(),
                    theme: self.theme(cx),
                    edit: self.saved_edit(cx),
                };
                Ok(LibraryEvent::ThemeDraft(ThemeDraftRequest::Save(
                    editor, draft,
                )))
            }
            1 => Err(Refusal::Form(
                "A colour cannot be read; fix it to save".to_owned(),
            )),
            count => Err(Refusal::Form(format!(
                "{count} colours cannot be read; fix them to save"
            ))),
        }
    }

    fn continue_on(&mut self, StoredThemeDraft { path, draft }: StoredThemeDraft) {
        let name = draft.edit.name;
        self.head.stored_as(&name);
        self.start = ThemeStart {
            stored: Some(StoredFile {
                name: name.clone(),
                path,
            }),
            name,
            mode: draft.edit.mode,
            theme: Rc::new(draft.theme),
            taken: std::mem::take(&mut self.start.taken),
        };
        self.on_disk = None;
        self.notice = false;
        self.accepted = None;
    }

    fn opened(&mut self, cx: &mut Context<Self>) {
        self.preview(cx);
    }
}

impl Render for ThemeEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let fields = v_flex()
            .child(self.head.name_field())
            .child(self.mode_field(cx))
            .child(self.colours.clone());
        let notice = self.file_notice_view(Layout::of(window, cx), cx);
        editor_page(
            THEME_EDITOR_SELECTOR,
            &self.head,
            self.head.form(fields),
            notice,
            Some(self.reset_button(cx)),
            cx,
        )
    }
}
