//! The theme editor's form: a name, a Light/Dark mode and the colours, over the theme object
//! the draft started from. The draft is that object with the form's name, mode and changed
//! colours written into it, so every key the form does not show is kept.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use adamantine_app::theme_store::{Mode, ThemeBaseline, ThemeEdit, same_theme_name};
use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable as _, Role,
    SharedString, Subscription, Window, div, prelude::*,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::radio::{Radio, RadioGroup};
use gpui_component::{ActiveTheme as _, Disableable as _, h_flex, v_flex};
use serde_json::{Map, Value};

use super::colour_field::ColourKey;
use super::editing::EditorEvent;
use super::theme_colours::{ColourChanged, ThemeColours};
use crate::confirm;
use crate::theme::mode_label;
use crate::theme::type_scale::SUPPORTING_SIZE;

pub const THEME_EDITOR_SELECTOR: &str = "theme-editor";
pub const THEME_EDITOR_NAME_SELECTOR: &str = "theme-editor-name";
pub const THEME_EDITOR_NAME_ERROR_SELECTOR: &str = "theme-editor-name-error";
pub const THEME_EDITOR_MODE_SELECTOR: &str = "theme-editor-mode";
pub const THEME_EDITOR_ERROR_SELECTOR: &str = "theme-editor-error";
pub const THEME_EDITOR_RESET_COLOURS_SELECTOR: &str = "theme-editor-reset-colours";
pub const THEME_EDITOR_CANCEL_SELECTOR: &str = "theme-editor-cancel";
pub const THEME_EDITOR_SAVE_SELECTOR: &str = "theme-editor-save";
pub const THEME_FILE_NOTICE_SELECTOR: &str = "theme-editor-file-notice";
pub const THEME_FILE_RELOAD_SELECTOR: &str = "theme-editor-file-reload";
pub const THEME_FILE_KEEP_EDITING_SELECTOR: &str = "theme-editor-file-keep-editing";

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
const MODES: [Mode; 2] = [Mode::Light, Mode::Dark];

/// The colours that drive the rest, at the top of the editor.
const BASE_COLOURS: [ColourKey; 26] = [
    ColourKey {
        key: "background",
        label: "Background",
        resolved: |colors| colors.background,
    },
    ColourKey {
        key: "foreground",
        label: "Foreground",
        resolved: |colors| colors.foreground,
    },
    ColourKey {
        key: "border",
        label: "Border",
        resolved: |colors| colors.border,
    },
    ColourKey {
        key: "input.border",
        label: "Input border",
        resolved: |colors| colors.input,
    },
    ColourKey {
        key: "ring",
        label: "Focus ring",
        resolved: |colors| colors.ring,
    },
    ColourKey {
        key: "selection.background",
        label: "Selection",
        resolved: |colors| colors.selection,
    },
    ColourKey {
        key: "muted.background",
        label: "Muted",
        resolved: |colors| colors.muted,
    },
    ColourKey {
        key: "muted.foreground",
        label: "Muted foreground",
        resolved: |colors| colors.muted_foreground,
    },
    ColourKey {
        key: "primary.background",
        label: "Primary",
        resolved: |colors| colors.primary,
    },
    ColourKey {
        key: "primary.foreground",
        label: "Primary foreground",
        resolved: |colors| colors.primary_foreground,
    },
    ColourKey {
        key: "secondary.background",
        label: "Secondary",
        resolved: |colors| colors.secondary,
    },
    ColourKey {
        key: "secondary.foreground",
        label: "Secondary foreground",
        resolved: |colors| colors.secondary_foreground,
    },
    ColourKey {
        key: "accent.background",
        label: "Accent",
        resolved: |colors| colors.accent,
    },
    ColourKey {
        key: "accent.foreground",
        label: "Accent foreground",
        resolved: |colors| colors.accent_foreground,
    },
    ColourKey {
        key: "danger.background",
        label: "Danger",
        resolved: |colors| colors.danger,
    },
    ColourKey {
        key: "danger.foreground",
        label: "Danger foreground",
        resolved: |colors| colors.danger_foreground,
    },
    ColourKey {
        key: "success.background",
        label: "Success",
        resolved: |colors| colors.success,
    },
    ColourKey {
        key: "warning.background",
        label: "Warning",
        resolved: |colors| colors.warning,
    },
    ColourKey {
        key: "info.background",
        label: "Info",
        resolved: |colors| colors.info,
    },
    ColourKey {
        key: "sidebar.background",
        label: "Sidebar",
        resolved: |colors| colors.sidebar,
    },
    ColourKey {
        key: "sidebar.foreground",
        label: "Sidebar foreground",
        resolved: |colors| colors.sidebar_foreground,
    },
    ColourKey {
        key: "sidebar.border",
        label: "Sidebar border",
        resolved: |colors| colors.sidebar_border,
    },
    ColourKey {
        key: "sidebar.accent.background",
        label: "Sidebar accent",
        resolved: |colors| colors.sidebar_accent,
    },
    ColourKey {
        key: "sidebar.accent.foreground",
        label: "Sidebar accent foreground",
        resolved: |colors| colors.sidebar_accent_foreground,
    },
    ColourKey {
        key: "sidebar.primary.background",
        label: "Sidebar primary",
        resolved: |colors| colors.sidebar_primary,
    },
    ColourKey {
        key: "sidebar.primary.foreground",
        label: "Sidebar primary foreground",
        resolved: |colors| colors.sidebar_primary_foreground,
    },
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
#[derive(Clone, Debug)]
pub(crate) struct ThemeDraft {
    /// The stored theme the edit is saved into, or `None` to store a new theme.
    pub(crate) stored: Option<StoredDraft>,
    /// The whole draft: the theme object it is shown on with the edit written into it.
    pub(crate) theme: Map<String, Value>,
    pub(crate) edit: ThemeEdit,
}

/// Where a draft of a stored theme is saved.
#[derive(Clone, Debug)]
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
    /// Whether a save is under way, which holds the notice back until it ends: a save that
    /// succeeds closes the editor, so its own write is never shown as a change on disk.
    saving: bool,
    name: Entity<InputState>,
    mode: Mode,
    colours: Entity<ThemeColours>,
    /// Why the name typed cannot be saved.
    name_error: Option<SharedString>,
    /// Why the last save was refused.
    error: Option<SharedString>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<EditorEvent> for ThemeEditor {}

impl ThemeEditor {
    pub(super) fn new(start: ThemeStart, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("Theme name"));
        name.update(cx, |name, cx| {
            name.set_value(start.name.clone(), window, cx)
        });
        let mut subscriptions =
            vec![
                cx.subscribe(&name, |editor: &mut Self, _, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change) {
                        editor.error = None;
                        editor.name_error = editor.name_clash(cx);
                        cx.notify();
                    }
                }),
            ];
        let colours = cx.new(|cx| ThemeColours::new(&start.theme, &BASE_COLOURS, window, cx));
        subscriptions.push(cx.subscribe(
            &colours,
            |editor: &mut Self, _, _: &ColourChanged, cx| {
                editor.error = None;
                editor.preview(cx);
            },
        ));
        Self {
            mode: start.mode,
            start,
            on_disk: None,
            notice: false,
            accepted: None,
            saving: false,
            name,
            colours,
            name_error: None,
            error: None,
            _subscriptions: subscriptions,
        }
    }

    /// The accessible label of the notice that the theme's file changed on disk, while it shows.
    pub fn file_notice(&self) -> Option<String> {
        let on_disk = self
            .on_disk
            .as_ref()
            .filter(|_| self.notice && !self.saving)?;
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
    /// when that changed since the last listing and is not what the draft started from. The
    /// app's own saves never show it: the notice is held back while a save is under way, and a
    /// save that succeeds closes the editor before it ends. An editor opened afterwards starts
    /// from the file as saved.
    pub(super) fn file_listed(&mut self, listed: ThemeFile, cx: &mut Context<Self>) {
        let started = self.start.stored.as_ref().map(|stored| ThemeFile::Theme {
            name: stored.name.clone(),
            theme: self.start.theme.clone(),
        });
        let on_disk = (Some(&listed) != started.as_ref()).then_some(listed);
        if on_disk != self.on_disk {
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
        self.preview(cx);
    }

    /// Records that a save of the draft has begun.
    pub(super) fn start_saving(&mut self, cx: &mut Context<Self>) {
        self.saving = true;
        cx.notify();
    }

    /// Ends the save under way, which was refused because the file no longer held what the user
    /// last saw, and shows the notice about what it holds now.
    pub(super) fn file_changed_under_save(&mut self, cx: &mut Context<Self>) {
        self.saving = false;
        if self.on_disk.is_some() {
            self.notice = true;
        } else {
            self.error = Some(format!("{FILE_CHANGED}. {SAVE_AGAIN}").into());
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

    pub(super) fn name_focus(&self, cx: &App) -> FocusHandle {
        self.name.read(cx).focus_handle(cx)
    }

    /// The name the draft started with, or that it is a new theme when it started unnamed.
    pub(super) fn title(&self) -> &str {
        if self.start.name.is_empty() {
            NEW_THEME_TITLE
        } else {
            &self.start.name
        }
    }

    fn typed_name(&self, cx: &App) -> String {
        self.name.read(cx).value().trim().to_owned()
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
    pub(super) fn theme(&self, cx: &App) -> Map<String, Value> {
        let (mut theme, edit) = match self.kept_theme() {
            Some(kept) => (kept.clone(), self.saved_edit(cx)),
            None => ((*self.start.theme).clone(), self.edit(cx)),
        };
        edit.apply(&mut theme);
        theme
    }

    pub(super) fn is_dirty(&self, cx: &App) -> bool {
        let edit = self.edit(cx);
        edit.name != self.start.name || edit.mode != self.start.mode || !edit.colours.is_empty()
    }

    /// Why the name typed cannot be saved because another theme has it, ignoring case.
    fn name_clash(&self, cx: &App) -> Option<SharedString> {
        let name = self.typed_name(cx);
        self.start
            .taken
            .iter()
            .find(|taken| same_theme_name(taken, &name))
            .map(|taken| format!("A theme called {taken:?} already exists").into())
    }

    /// What the form spells, or why it cannot be saved, which the form then shows by the fields
    /// at fault.
    pub(super) fn draft(&mut self, cx: &mut Context<Self>) -> Result<ThemeDraft, String> {
        let unreadable = self
            .colours
            .update(cx, |colours, cx| colours.invalid_count(cx));
        self.name_error = if self.typed_name(cx).is_empty() {
            Some("A theme needs a name".into())
        } else {
            self.name_clash(cx)
        };
        cx.notify();
        if let Some(error) = &self.name_error {
            return Err(error.to_string());
        }
        match unreadable {
            0 => Ok(ThemeDraft {
                stored: self.stored_draft(),
                theme: self.theme(cx),
                edit: self.saved_edit(cx),
            }),
            1 => Err("A colour cannot be read; fix it to save".to_owned()),
            count => Err(format!("{count} colours cannot be read; fix them to save")),
        }
    }

    /// Says why the draft was not stored, ending the save under way.
    pub(super) fn fail(&mut self, message: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.saving = false;
        self.error = Some(message.into());
        cx.notify();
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
            self.error = None;
            self.preview(cx);
        }
    }

    fn name_field(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        v_flex()
            .gap_1()
            .child(div().text_sm().child("Name"))
            .child(
                div()
                    .debug_selector(|| THEME_EDITOR_NAME_SELECTOR.to_owned())
                    .child(Input::new(&self.name).aria_label("Name")),
            )
            .when_some(self.name_error.clone(), |field, error| {
                field.child(
                    div()
                        .id(THEME_EDITOR_NAME_ERROR_SELECTOR)
                        .debug_selector(|| THEME_EDITOR_NAME_ERROR_SELECTOR.to_owned())
                        .role(Role::Alert)
                        .text_size(SUPPORTING_SIZE)
                        .text_color(cx.theme().danger)
                        .child(error),
                )
            })
    }

    fn mode_field(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let selected = MODES.iter().position(|mode| *mode == self.mode);
        v_flex().gap_1().child(div().text_sm().child("Mode")).child(
            div()
                .debug_selector(|| THEME_EDITOR_MODE_SELECTOR.to_owned())
                .child(
                    RadioGroup::horizontal(THEME_EDITOR_MODE_SELECTOR)
                        .children(MODES.map(|mode| {
                            Radio::new(mode.as_str())
                                .label(mode_label(mode))
                                .debug_selector(move || theme_mode_selector(mode).to_owned())
                        }))
                        .selected_index(selected)
                        .on_click(cx.listener(|editor, index: &usize, _, cx| {
                            if let Some(mode) = MODES.get(*index) {
                                editor.set_mode(*mode, cx);
                            }
                        })),
                ),
        )
    }

    fn confirm_reset_colours(&self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.typed_name(cx);
        let name = if name.is_empty() { self.title() } else { &name };
        let editor = cx.entity().downgrade();
        confirm::destructive(
            RESET_COLOURS,
            format!(
                "Clear all colour overrides in {name:?}? The draft will show derived colours. The theme file changes when you save."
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
                        editor.error = None;
                        editor.preview(cx);
                    });
                }
            },
        );
    }

    /// The notice that the file changed on disk, with Reload, which only a valid theme in the file
    /// enables, and Keep editing.
    fn file_notice_view(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let label = self.file_notice()?;
        let on_disk = self.on_disk.as_ref()?;
        let reloadable = matches!(on_disk, ThemeFile::Theme { .. });
        let wrapped = |selector: &'static str| div().debug_selector(move || selector.to_owned());
        Some(
            v_flex()
                .id(THEME_FILE_NOTICE_SELECTOR)
                .debug_selector(|| THEME_FILE_NOTICE_SELECTOR.to_owned())
                .role(Role::Alert)
                .aria_label(label)
                .gap_2()
                .p_2()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().warning)
                .child(div().text_sm().child(FILE_CHANGED))
                .when_some(file_change_reason(on_disk), |notice, reason| {
                    notice.child(div().text_size(SUPPORTING_SIZE).child(reason))
                })
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            wrapped(THEME_FILE_RELOAD_SELECTOR).child(
                                Button::new(THEME_FILE_RELOAD_SELECTOR)
                                    .label("Reload")
                                    .disabled(!reloadable)
                                    .on_click(
                                        cx.listener(|_, _, _, cx| cx.emit(EditorEvent::Reload)),
                                    ),
                            ),
                        )
                        .child(
                            wrapped(THEME_FILE_KEEP_EDITING_SELECTOR).child(
                                Button::new(THEME_FILE_KEEP_EDITING_SELECTOR)
                                    .label("Keep editing")
                                    .on_click(
                                        cx.listener(|editor, _, _, cx| editor.keep_editing(cx)),
                                    ),
                            ),
                        ),
                ),
        )
    }

    fn footer(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let wrapped = |selector: &'static str| div().debug_selector(move || selector.to_owned());
        h_flex()
            .gap_2()
            .justify_end()
            .child(
                wrapped(THEME_EDITOR_RESET_COLOURS_SELECTOR)
                    .mr_auto()
                    .child(
                        Button::new(THEME_EDITOR_RESET_COLOURS_SELECTOR)
                            .label(RESET_COLOURS)
                            .on_click(cx.listener(|editor, _, window, cx| {
                                editor.confirm_reset_colours(window, cx);
                            })),
                    ),
            )
            .child(
                wrapped(THEME_EDITOR_CANCEL_SELECTOR).child(
                    Button::new(THEME_EDITOR_CANCEL_SELECTOR)
                        .label("Cancel")
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(EditorEvent::Cancel))),
                ),
            )
            .child(
                wrapped(THEME_EDITOR_SAVE_SELECTOR).child(
                    Button::new(THEME_EDITOR_SAVE_SELECTOR)
                        .primary()
                        .label("Save")
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(EditorEvent::Save))),
                ),
            )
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

impl Render for ThemeEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let fields = v_flex()
            .id("theme-editor-fields")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .gap_3()
            .child(self.name_field(cx))
            .child(self.mode_field(cx))
            .child(self.colours.clone());
        v_flex()
            .debug_selector(|| THEME_EDITOR_SELECTOR.to_owned())
            .size_full()
            .gap_3()
            .children(self.file_notice_view(cx))
            .child(fields)
            .when_some(self.error.clone(), |form, error| {
                form.child(
                    div()
                        .id(THEME_EDITOR_ERROR_SELECTOR)
                        .debug_selector(|| THEME_EDITOR_ERROR_SELECTOR.to_owned())
                        .role(Role::Alert)
                        .text_sm()
                        .text_color(cx.theme().danger)
                        .child(error),
                )
            })
            .child(self.footer(cx))
    }
}
