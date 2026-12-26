//! The Themes of the Library's list, with each one's mode, base colours and use in the
//! configuration, and opening the editor on one.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use adamantine_app::theme_store::{Mode, same_theme_name};
use adamantine_core::config::{AppearanceConfig, ThemeChoice};
use adamantine_core::text::{copy_name, error_chain};
use gpui::{
    App, Context, Div, Hsla, Pixels, Role, SharedString, Stateful, Window, div, prelude::*, px,
};
use gpui_component::{ActiveTheme as _, ThemeMode as ToolkitThemeMode, ThemeToken, h_flex};

use super::editing::{Arrival, OpenEditor};
use super::editor::{EditorId, Refusal};
use super::items::{Item, RowId};
use super::row_list::invalid_mark;
use super::theme_editor::{StoredFile, ThemeEditor, ThemeFile, ThemeStart};
use super::{Kind, Library, LibraryEvent};
use crate::theme::{InvalidTheme, LoadedTheme, ThemeSource, built_in_names, mode_label};
use crate::tooltip::tooltipped;

const ROW_HEIGHT: Pixels = px(60.);
const INVALID_ROW_HEIGHT: Pixels = px(88.);
/// The share of the text colour in [`swatch_edge`].
const SWATCH_EDGE_OPACITY: f32 = 0.3;
pub(super) const COLOUR_LABELS: [&str; 4] = ["Background", "Foreground", "Primary", "Accent"];

/// How the configuration uses a valid theme.
#[derive(Clone, Copy)]
pub(super) enum Usage {
    Unused,
    Configured,
    /// The built-in that the default choice shows while the window has the theme's mode.
    ShownByDefault,
}

pub(super) enum ListedTheme {
    Valid {
        preview: Box<LoadedTheme>,
        usage: Usage,
    },
    Invalid {
        name: String,
        error: Rc<InvalidTheme>,
        in_use: bool,
    },
}

impl ListedTheme {
    pub(super) fn id(&self) -> RowId {
        match self {
            Self::Valid { preview, .. } => RowId::Theme(preview.name.clone()),
            Self::Invalid { error, .. } => RowId::InvalidThemeFile(error.path().to_owned()),
        }
    }

    pub(super) fn name(&self) -> &str {
        match self {
            Self::Valid { preview, .. } => &preview.name,
            Self::Invalid { name, .. } => name,
        }
    }

    fn in_use(&self, cx: &App) -> bool {
        match self {
            Self::Valid { preview, usage } => match usage {
                Usage::Unused => false,
                Usage::Configured => true,
                Usage::ShownByDefault => preview.mode == window_mode(cx),
            },
            Self::Invalid { in_use, .. } => *in_use,
        }
    }

    pub(super) fn label(&self, cx: &App) -> String {
        let usage = if self.in_use(cx) { ", In use" } else { "" };
        match self {
            Self::Valid { preview, .. } => {
                let mode = mode_label(preview.mode);
                format!("{}, {mode}{usage}", preview.name)
            }
            Self::Invalid { name, error, .. } => {
                format!("{name}, Invalid{usage}. {}", error_chain(error.as_ref()))
            }
        }
    }

    pub(super) fn height(&self) -> Pixels {
        match self {
            Self::Valid { .. } => ROW_HEIGHT,
            Self::Invalid { .. } => INVALID_ROW_HEIGHT,
        }
    }

    /// The theme's preview, when it is valid.
    pub(super) fn preview(&self) -> Option<&LoadedTheme> {
        match self {
            Self::Valid { preview, .. } => Some(preview),
            Self::Invalid { .. } => None,
        }
    }

    /// Whether an editor can open on the theme: a valid one whose file the app writes.
    pub(super) fn editable(&self) -> bool {
        self.preview()
            .is_some_and(|preview| matches!(preview.source, ThemeSource::File(_)))
    }

    /// The name a theme of this file takes from others, which a new name may not take.
    fn taken_name(&self) -> Option<&str> {
        match self {
            Self::Valid { preview, .. } => Some(&preview.name),
            Self::Invalid { error, .. } => error.name(),
        }
    }

    /// The theme's file, and the name it gives the theme.
    pub(super) fn file(&self) -> Option<(&Path, Option<&str>)> {
        match self {
            Self::Valid { preview, .. } => match &preview.source {
                ThemeSource::BuiltIn(_) => None,
                ThemeSource::File(path) => Some((path, Some(&preview.name))),
            },
            Self::Invalid { error, .. } => Some((error.path(), error.name())),
        }
    }

    /// What this row says the file at `path` holds, if it is that file's row. `contents` holds
    /// each file's bytes as the rows were listed.
    fn listed_file(
        &self,
        path: &Path,
        contents: &HashMap<PathBuf, Arc<[u8]>>,
    ) -> Option<ThemeFile> {
        match self {
            Self::Valid { preview, .. } => match &preview.source {
                ThemeSource::File(file) if file == path => Some(ThemeFile::Theme {
                    name: preview.name.clone(),
                    theme: preview.theme.clone(),
                }),
                ThemeSource::File(_) | ThemeSource::BuiltIn(_) => None,
            },
            Self::Invalid { error, .. } => (error.path() == path).then(|| ThemeFile::Invalid {
                reason: error_chain(error.as_ref()).into(),
                contents: contents.get(path).cloned(),
            }),
        }
    }

    /// `frame` with the theme's name, mode, use and base colours, or what is wrong with its file.
    pub(super) fn draw(&self, frame: Stateful<Div>, cx: &App) -> Stateful<Div> {
        let in_use = self.in_use(cx);
        match self {
            Self::Invalid { name, error, .. } => frame
                .child(
                    h_flex()
                        .gap_2()
                        .child(div().truncate().child(name.clone()))
                        .child(invalid_mark(cx))
                        .when(in_use, |line| line.child(in_use_badge(cx))),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().danger)
                        .line_clamp(3)
                        .text_ellipsis()
                        .child(error_chain(error.as_ref())),
                ),
            Self::Valid { preview, .. } => {
                let name = &preview.name;
                let mode = mode_label(preview.mode);
                let in_use = in_use.then(|| theme_in_use_selector(name));
                let selector = theme_selector(name);
                let swatches = h_flex().gap_2().children(
                    COLOUR_LABELS
                        .into_iter()
                        .zip(preview.swatches())
                        .map(|(label, colour)| {
                            let selector = format!("{selector}-{}", label.to_lowercase());
                            tooltipped(
                                format!("{selector}-name"),
                                Some(label.into()),
                                swatch(selector, label, colour, cx).size(px(12.)),
                            )
                            .flex_shrink_0()
                        }),
                );
                frame
                    .child(
                        h_flex()
                            .gap_2()
                            .child(div().truncate().child(name.clone()))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(mode),
                            )
                            .when_some(in_use, |line, selector| {
                                line.child(in_use_badge(cx).debug_selector(move || selector))
                            }),
                    )
                    .child(swatches)
            }
        }
    }
}

/// Marks the theme the window's look comes from. Its fill stays visible on a selected row.
fn in_use_badge(cx: &App) -> Div {
    div()
        .rounded_sm()
        .px_1()
        .text_xs()
        .bg(cx.theme().muted_foreground.opacity(0.2))
        .child("In use")
}

fn window_mode(cx: &App) -> Mode {
    match cx.theme().mode {
        ToolkitThemeMode::Light => Mode::Light,
        ToolkitThemeMode::Dark => Mode::Dark,
    }
}

/// The theme an editor asked for from outside the Library opens on.
pub(crate) enum ThemeEditorStart {
    /// The custom theme with this name.
    Edit(String),
    /// A copy of the valid theme with this name, built-ins included.
    Duplicate(String),
}

/// A file operation for the desktop application, requested from a row or its detail.
#[derive(Clone)]
pub(crate) enum ThemeRequest {
    Export { name: String, source: ThemeSource },
    ShowInFolder(PathBuf),
    Delete { path: PathBuf, name: Option<String> },
}

impl From<ThemeRequest> for LibraryEvent {
    fn from(request: ThemeRequest) -> Self {
        Self::Theme(request)
    }
}

/// The colour of a swatch's edge, which then stands apart from the page, the panel and the selected
/// row even where the swatch has their colour.
pub(super) fn swatch_edge(cx: &App) -> Hsla {
    cx.theme().foreground.opacity(SWATCH_EDGE_OPACITY)
}

pub(super) fn swatch(
    selector: String,
    label: &'static str,
    colour: ThemeToken,
    cx: &App,
) -> Stateful<Div> {
    div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector)
        .role(Role::Image)
        .aria_label(label)
        .border_1()
        .border_color(swatch_edge(cx))
        .rounded_sm()
        .bg(colour.background)
}

/// Names the row of the valid theme called `name` so headless tests can find it.
pub fn theme_selector(name: &str) -> String {
    format!("library-theme-row-{name}")
}

/// Names the mark of the theme called `name` while it is in use.
pub fn theme_in_use_selector(name: &str) -> String {
    format!("library-theme-in-use-{name}")
}

/// Names the row of the theme file called `file_name` that is not a valid theme.
pub fn invalid_theme_selector(file_name: &str) -> String {
    format!("library-theme-invalid-{file_name}")
}

pub(super) fn file_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

impl Library {
    /// Lists `previews` and `invalid`, the themes as just read, whose files held `contents`.
    pub(crate) fn show_themes(
        &mut self,
        previews: Vec<LoadedTheme>,
        invalid: &[Rc<InvalidTheme>],
        contents: Rc<HashMap<PathBuf, Arc<[u8]>>>,
        appearance: &AppearanceConfig,
        cx: &mut Context<Self>,
    ) {
        let built_ins = built_in_names(cx);
        let [light, dark] = built_ins;
        let chosen = match &appearance.theme {
            ThemeChoice::Default => None,
            ThemeChoice::Light => Some(light),
            ThemeChoice::Dark => Some(dark),
            ThemeChoice::Custom(name) => Some(name.as_str()),
        };
        let configured = |name: &str| chosen.is_some_and(|chosen| same_theme_name(chosen, name));
        let usage = |preview: &LoadedTheme| {
            if configured(&preview.name) {
                Usage::Configured
            } else if chosen.is_none() && matches!(preview.source, ThemeSource::BuiltIn(_)) {
                Usage::ShownByDefault
            } else {
                Usage::Unused
            }
        };
        let mut rows: Vec<_> = previews
            .into_iter()
            .map(|preview| ListedTheme::Valid {
                usage: usage(&preview),
                preview: Box::new(preview),
            })
            .chain(invalid.iter().cloned().map(|error| {
                ListedTheme::Invalid {
                    name: error
                        .name()
                        .map_or_else(|| file_name(error.path()), str::to_owned),
                    in_use: error.name().is_some_and(|name| {
                        configured(name)
                            && !built_ins
                                .iter()
                                .any(|built_in| same_theme_name(built_in, name))
                    }),
                    error,
                }
            }))
            .collect();
        rows.sort_by_cached_key(|row| row.name().to_lowercase());
        let items = rows.into_iter().map(Item::Theme).collect();
        self.browser.relist(Kind::Theme, Ok(items), cx);
        self.theme_contents = contents;
        self.show_editor_its_file(cx);
        cx.notify();
    }

    /// Tells the theme editor, when one is open on a stored theme, what the list now says its
    /// file holds. Waits while a save runs, so that the app's own write never shows as a change
    /// on disk: an editor that is still open once the save ends is told then.
    pub(super) fn show_editor_its_file(&self, cx: &mut Context<Self>) {
        if self.editor.as_ref().is_some_and(OpenEditor::saving) {
            return;
        }
        let Some(form) = self.editor::<ThemeEditor>() else {
            return;
        };
        let Some(path) = form.read(cx).file().map(Path::to_owned) else {
            return;
        };
        let listed = self
            .themes()
            .find_map(|row| row.listed_file(&path, &self.theme_contents))
            .unwrap_or(ThemeFile::Deleted);
        form.update(cx, |form, cx| form.file_listed(listed, cx));
    }

    /// Discards the theme editor's draft and opens it again on its file's theme as the list now
    /// has it. Does nothing unless the file holds a valid theme.
    pub(super) fn reload_theme_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self
            .editor::<ThemeEditor>()
            .and_then(|form| form.read(cx).file().map(Path::to_owned))
        else {
            return;
        };
        let Some(name) =
            self.themes()
                .find_map(|row| match row.listed_file(&path, &self.theme_contents) {
                    Some(ThemeFile::Theme { name, .. }) => Some(name),
                    _ => None,
                })
        else {
            return;
        };
        if let Some(arrival) = self.drop_editor_to_reopen() {
            self.edit_theme(&name, arrival, window, cx);
        }
    }

    fn themes(&self) -> impl Iterator<Item = &ListedTheme> {
        let items = self.browser.stored(Kind::Theme).unwrap_or_default();
        items.iter().filter_map(|item| match item {
            Item::Theme(theme) => Some(theme),
            _ => None,
        })
    }

    /// The names every theme of the list has, but the one called `except`, ignoring case.
    fn taken_theme_names(&self, except: Option<&str>) -> Vec<String> {
        self.themes()
            .filter_map(ListedTheme::taken_name)
            .filter(|name| except.is_none_or(|except| !same_theme_name(name, except)))
            .map(str::to_owned)
            .collect()
    }

    /// The valid theme called `name`, ignoring case.
    fn valid_theme(&self, name: &str) -> Option<&LoadedTheme> {
        self.themes()
            .filter_map(ListedTheme::preview)
            .find(|preview| same_theme_name(&preview.name, name))
    }

    /// Opens an editor on a new theme: unnamed, in the mode the window shows, with every colour
    /// derived.
    pub(super) fn new_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let start = ThemeStart {
            stored: None,
            name: String::new(),
            mode: window_mode(cx),
            theme: Rc::default(),
            taken: self.taken_theme_names(None),
        };
        self.open_theme_draft(start, Arrival::List, window, cx);
    }

    /// Opens an editor on the custom theme called `name`. Returns whether it opened: a built-in
    /// or a theme that is not listed has none.
    pub(super) fn edit_theme(
        &mut self,
        name: &str,
        arrival: Arrival,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(preview) = self.valid_theme(name) else {
            return false;
        };
        let ThemeSource::File(path) = &preview.source else {
            return false;
        };
        let start = ThemeStart {
            stored: Some(StoredFile {
                name: preview.name.clone(),
                path: path.clone(),
            }),
            name: preview.name.clone(),
            mode: preview.mode,
            theme: preview.theme.clone(),
            taken: self.taken_theme_names(Some(&preview.name)),
        };
        self.open_theme_draft(start, arrival, window, cx)
    }

    /// Opens an editor on a copy of the valid theme called `name`, built-ins included, under the
    /// first copy name free. Nothing is written until the draft is saved. Returns whether it
    /// opened.
    pub(super) fn duplicate_theme(
        &mut self,
        name: &str,
        arrival: Arrival,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(preview) = self.valid_theme(name) else {
            return false;
        };
        let taken = self.taken_theme_names(None);
        let start = ThemeStart {
            stored: None,
            name: copy_name(&preview.name, taken.iter().map(String::as_str)),
            mode: preview.mode,
            theme: preview.theme.clone(),
            taken,
        };
        self.open_theme_draft(start, arrival, window, cx)
    }

    /// Shows the Themes and opens an editor on `start`, for a user who asked for it from outside
    /// the Library, which finishing leaves as `arrival` says. Returns whether it opened: not
    /// while an editor or an import is open, nor on a theme that is not listed.
    pub(crate) fn edit_theme_from_outside(
        &mut self,
        start: ThemeEditorStart,
        arrival: Arrival,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.holds_editor_or_import() {
            return false;
        }
        self.switch_kind(Kind::Theme, window, cx);
        let (ThemeEditorStart::Edit(name) | ThemeEditorStart::Duplicate(name)) = &start;
        self.select_theme(name, cx);
        match &start {
            ThemeEditorStart::Edit(name) => self.edit_theme(name, arrival, window, cx),
            ThemeEditorStart::Duplicate(name) => self.duplicate_theme(name, arrival, window, cx),
        }
    }

    fn open_theme_draft(
        &mut self,
        start: ThemeStart,
        arrival: Arrival,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.open_editor(arrival, window, cx, |window, cx| {
            ThemeEditor::new(start, window, cx)
        })
    }

    /// Keeps the theme editor open after its save was refused for `reason`, that the draft's file
    /// no longer held what the user last saw, and shows the notice about what it holds now.
    pub(crate) fn theme_file_changed(
        &mut self,
        editor: EditorId,
        reason: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let form = self
            .editor::<ThemeEditor>()
            .filter(|_| self.holds_editor(editor));
        self.refused(editor, Refusal::Form(reason), window, cx);
        if let Some(form) = form {
            form.update(cx, |form, cx| form.file_changed_under_save(cx));
        }
    }

    pub(crate) fn select_theme(&mut self, name: &str, cx: &mut Context<Self>) {
        self.browser.select_id(&RowId::Theme(name.to_owned()), cx);
    }
}
