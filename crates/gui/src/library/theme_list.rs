//! The Themes row list, with each theme's mode, base colours and use in the configuration.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use adamantine_app::theme_store::{Mode, copy_name, same_theme_name};
use adamantine_core::config::{AppearanceConfig, ThemeChoice};
use adamantine_core::text::error_chain;
use gpui::{
    App, AppContext as _, Context, Div, Pixels, Point, Role, SharedString, Stateful, Window, div,
    prelude::*, px,
};
use gpui_component::menu::PopupMenuItem;
use gpui_component::{ActiveTheme as _, ThemeMode as ToolkitThemeMode, ThemeToken, h_flex};

use super::editing::{Arrival, EditorForm, EditorId, OpenEditor};
use super::row_list::{Row, RowList, RowListView, row_frame};
use super::theme_editor::{StoredFile, ThemeEditor, ThemeFile, ThemeStart};
use super::{DuplicateItem, Kind, Layout, Library, LibraryEvent, NewItem, ThemeDraftRequest};
use crate::theme::{InvalidTheme, ThemePreview, ThemeSource, built_in_names, mode_label};

const ROW_HEIGHT: Pixels = px(60.);
const INVALID_ROW_HEIGHT: Pixels = px(88.);
pub(super) const COLOUR_LABELS: [&str; 4] = ["Background", "Foreground", "Primary", "Accent"];

#[derive(Clone, PartialEq, Eq)]
pub(super) enum ThemeRowId {
    Name(String),
    InvalidFile(PathBuf),
}

pub(super) enum ListedTheme {
    Valid {
        preview: Box<ThemePreview>,
        in_use: bool,
    },
    Invalid {
        name: String,
        error: Rc<InvalidTheme>,
        in_use: bool,
    },
}

impl ListedTheme {
    fn label(&self) -> String {
        match self {
            Self::Valid { preview, in_use } => {
                let mode = mode_label(preview.mode);
                let usage = if *in_use { ", In use" } else { "" };
                format!("{}, {mode}{usage}", preview.name)
            }
            Self::Invalid {
                name,
                error,
                in_use,
            } => {
                let usage = if *in_use { ", In use" } else { "" };
                format!("{name}, Invalid{usage}. {}", error_chain(error.as_ref()))
            }
        }
    }

    fn height(&self) -> Pixels {
        match self {
            Self::Valid { .. } => ROW_HEIGHT,
            Self::Invalid { .. } => INVALID_ROW_HEIGHT,
        }
    }

    pub(super) fn selector(&self) -> String {
        match self {
            Self::Valid { preview, .. } => format!("library-theme-row-{}", preview.name),
            Self::Invalid { error, .. } => {
                format!("library-theme-invalid-{}", file_name(error))
            }
        }
    }

    /// The theme's preview, when it is valid.
    pub(super) fn preview(&self) -> Option<&ThemePreview> {
        match self {
            Self::Valid { preview, .. } => Some(preview),
            Self::Invalid { .. } => None,
        }
    }

    /// The name of a custom theme an editor can open on: a valid one whose file the app writes.
    pub(super) fn editable(&self) -> Option<&str> {
        self.preview()
            .filter(|preview| matches!(preview.source, ThemeSource::File(_)))
            .map(|preview| preview.name.as_str())
    }

    /// The name a theme of this file takes from others, which a new name may not take.
    fn taken_name(&self) -> Option<&str> {
        match self {
            Self::Valid { preview, .. } => Some(&preview.name),
            Self::Invalid { error, .. } => error.name(),
        }
    }

    fn file(&self) -> Option<(&Path, Option<&str>)> {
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

    fn delete_request(&self) -> Option<ThemeRequest> {
        let (path, name) = self.file()?;
        Some(ThemeRequest::Delete {
            path: path.to_owned(),
            name: name.map(str::to_owned),
        })
    }

    pub(super) fn requests(&self) -> Vec<ThemeRequest> {
        let mut requests = Vec::new();
        if let Self::Valid { preview, .. } = self {
            requests.push(ThemeRequest::Export {
                name: preview.name.clone(),
                source: preview.source.clone(),
            });
        }
        if let Some((path, _)) = self.file() {
            requests.push(ThemeRequest::ShowInFolder(path.to_owned()));
        }
        requests.extend(self.delete_request());
        requests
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

impl ThemeRequest {
    pub(super) fn label(&self) -> &'static str {
        match self {
            Self::Export { .. } => "Export…",
            Self::ShowInFolder(_) => "Show in folder",
            Self::Delete { .. } => "Delete",
        }
    }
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
        .border_color(cx.theme().border)
        .rounded_sm()
        .bg(colour.background)
}

fn file_name(error: &InvalidTheme) -> String {
    error
        .path()
        .file_name()
        .unwrap_or(error.path().as_os_str())
        .to_string_lossy()
        .into_owned()
}

impl Row<ThemeRowId> for ListedTheme {
    fn id(&self) -> ThemeRowId {
        match self {
            Self::Valid { preview, .. } => ThemeRowId::Name(preview.name.clone()),
            Self::Invalid { error, .. } => ThemeRowId::InvalidFile(error.path().to_owned()),
        }
    }

    fn name(&self) -> &str {
        match self {
            Self::Valid { preview, .. } => &preview.name,
            Self::Invalid { name, .. } => name,
        }
    }
}

pub(super) type ThemeList = RowList<ListedTheme, ThemeRowId>;

impl Library {
    /// The accessible labels of the rows in the Themes list.
    pub fn theme_row_labels(&self) -> Vec<String> {
        self.themes.shown().map(ListedTheme::label).collect()
    }

    /// Opens the Themes list if the Library is free to switch kinds. Like any switch of kind, it
    /// ends whatever was in progress on a row of the list it leaves.
    pub(crate) fn browse_themes(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.holds_editor_or_import() {
            return false;
        }
        self.switch_kind(Kind::Theme, window, cx);
        self.focus_filter(window, cx);
        true
    }

    /// Lists `previews` and `invalid`, the themes as just read, whose files held `contents`.
    pub(crate) fn show_themes(
        &mut self,
        previews: Vec<ThemePreview>,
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
        let mut rows: Vec<_> = previews
            .into_iter()
            .map(|preview| ListedTheme::Valid {
                in_use: configured(&preview.name),
                preview: Box::new(preview),
            })
            .chain(invalid.iter().cloned().map(|error| {
                ListedTheme::Invalid {
                    name: error
                        .name()
                        .map_or_else(|| file_name(&error), str::to_owned),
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
        self.themes.relist(Ok(rows));
        self.theme_contents = contents;
        self.show_editor_its_file(cx);
        cx.notify();
    }

    /// Tells the theme editor, when one is open on a stored theme, what the list now says its
    /// file holds. Waits while a save runs, so that the app's own write never shows as a change
    /// on disk: a save that succeeds closes the editor, and one that fails tells it then.
    pub(super) fn show_editor_its_file(&self, cx: &mut Context<Self>) {
        if self.editor.as_ref().is_some_and(OpenEditor::saving) {
            return;
        }
        let Some(form) = self.theme_editor() else {
            return;
        };
        let Some(path) = form.read(cx).file().map(Path::to_owned) else {
            return;
        };
        let listed = self
            .themes
            .all()
            .iter()
            .find_map(|row| row.listed_file(&path, &self.theme_contents))
            .unwrap_or(ThemeFile::Deleted);
        form.update(cx, |form, cx| form.file_listed(listed, cx));
    }

    /// Discards the theme editor's draft and opens it again on its file's theme as the list now
    /// has it. Does nothing unless the file holds a valid theme.
    pub(super) fn reload_theme_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self
            .theme_editor()
            .and_then(|form| form.read(cx).file().map(Path::to_owned))
        else {
            return;
        };
        let Some(name) = self.themes.all().iter().find_map(|row| {
            match row.listed_file(&path, &self.theme_contents) {
                Some(ThemeFile::Theme { name, .. }) => Some(name),
                _ => None,
            }
        }) else {
            return;
        };
        if let Some(arrival) = self.drop_editor_to_reopen() {
            self.edit_theme(&name, arrival, window, cx);
        }
    }

    pub(crate) fn return_to_themes_after_delete(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.themes.shown_count() == 0 {
            self.focus_filter(window, cx);
        } else {
            self.close_detail_view(window, cx);
        }
    }

    pub(super) fn filter_themes(&mut self, query: String, cx: &mut Context<Self>) {
        self.themes.close_menu(cx);
        self.themes.filter(query);
        cx.notify();
    }

    pub(super) fn theme_list(
        &self,
        width: Pixels,
        layout: Layout,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        RowListView {
            id: "library-theme-list",
            rows_id: "library-theme-rows",
            list: &self.themes,
            kind: "themes",
            row_height: |library, position| {
                library
                    .themes
                    .at(position)
                    .map_or(ROW_HEIGHT, ListedTheme::height)
            },
            row: Self::theme_row,
            move_cursor: |library, direction, cx| {
                library.themes.step(direction);
                cx.notify();
            },
            open: Self::open_theme_row,
            rename: |library, id, window, cx| match id {
                ThemeRowId::Name(name) if library.edit_theme(&name, Arrival::List, window, cx) => {}
                _ => cx.propagate(),
            },
            delete: |library, id, _, cx| {
                if let Some(request) = library.themes.get(id).and_then(ListedTheme::delete_request)
                {
                    cx.emit(LibraryEvent::Theme(request));
                }
            },
            show_menu: Self::show_theme_menu,
            state: |library| &library.themes,
        }
        .render(self, width, layout, cx)
        .on_action(cx.listener(|library, _: &NewItem, window, cx| {
            library.new_theme(window, cx);
        }))
        .on_action(cx.listener(|library, _: &DuplicateItem, window, cx| {
            let name = library
                .themes
                .selected()
                .and_then(ListedTheme::preview)
                .map(|preview| preview.name.clone());
            match name {
                Some(name) if library.duplicate_theme(&name, Arrival::List, window, cx) => {}
                _ => cx.propagate(),
            }
        }))
    }

    /// The names every theme of the list has, but the one called `except`, ignoring case.
    fn taken_theme_names(&self, except: Option<&str>) -> Vec<String> {
        self.themes
            .all()
            .iter()
            .filter_map(ListedTheme::taken_name)
            .filter(|name| except.is_none_or(|except| !same_theme_name(name, except)))
            .map(str::to_owned)
            .collect()
    }

    /// The valid theme called `name`, ignoring case.
    fn valid_theme(&self, name: &str) -> Option<&ThemePreview> {
        self.themes
            .all()
            .iter()
            .filter_map(ListedTheme::preview)
            .find(|preview| same_theme_name(&preview.name, name))
    }

    /// Opens an editor on a new theme: unnamed, in the mode the window shows, with every colour
    /// derived.
    pub(super) fn new_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mode = match cx.theme().mode {
            ToolkitThemeMode::Light => Mode::Light,
            ToolkitThemeMode::Dark => Mode::Dark,
        };
        let start = ThemeStart {
            stored: None,
            name: String::new(),
            mode,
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
        self.themes.select_id(ThemeRowId::Name(name.clone()));
        match &start {
            ThemeEditorStart::Edit(name) => self.edit_theme(name, arrival, window, cx),
            ThemeEditorStart::Duplicate(name) => self.duplicate_theme(name, arrival, window, cx),
        }
    }

    /// Opens the theme editor on `start` and shows its draft on the window. Returns whether it
    /// opened: not while another editor is open.
    fn open_theme_draft(
        &mut self,
        start: ThemeStart,
        arrival: Arrival,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.holds_editor_or_import() {
            return false;
        }
        self.themes.close_menu(cx);
        let form = cx.new(|cx| ThemeEditor::new(start, window, cx));
        let subscription = self.subscribe_to_form(&form, window, cx);
        let theme = form.read(cx).theme(cx);
        self.open_editor(
            EditorForm::Theme(form),
            arrival,
            None,
            subscription,
            window,
            cx,
        );
        cx.emit(LibraryEvent::ThemeDraft(ThemeDraftRequest::Preview(theme)));
        true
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
        self.refuse_save(
            editor,
            reason,
            |form, _, _, cx| {
                if let EditorForm::Theme(form) = form {
                    form.update(cx, |form, cx| form.file_changed_under_save(cx));
                }
            },
            window,
            cx,
        );
    }

    /// Records that the draft was stored as the theme called `name`, and leaves for where the
    /// save was headed.
    pub(crate) fn theme_saved(
        &mut self,
        editor: EditorId,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(then) = self.finish_save(editor) else {
            return;
        };
        self.themes.select_id(ThemeRowId::Name(name.to_owned()));
        self.leave(then, window, cx);
    }

    fn open_theme_row(&mut self, layout: Layout, window: &mut Window, cx: &mut Context<Self>) {
        if layout == Layout::Narrow && self.themes.selected().is_some() {
            self.detail_view = true;
            window.focus(&self.back_focus, cx);
            cx.notify();
        }
    }

    fn show_theme_menu(
        &mut self,
        id: ThemeRowId,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(row) = self.themes.get(id.clone()) else {
            return;
        };
        let view = cx.weak_entity();
        let editable = row.editable().map(str::to_owned);
        let valid = row.preview().map(|preview| preview.name.clone());
        let library = view.clone();
        let edit = editable.map(|name| {
            PopupMenuItem::new("Edit…").on_click(move |_, window, cx| {
                library
                    .update(cx, |library, cx| {
                        library.edit_theme(&name, Arrival::List, window, cx);
                    })
                    .ok();
            })
        });
        let library = view.clone();
        let duplicate = valid.map(|name| {
            PopupMenuItem::new("Duplicate").on_click(move |_, window, cx| {
                library
                    .update(cx, |library, cx| {
                        library.duplicate_theme(&name, Arrival::List, window, cx);
                    })
                    .ok();
            })
        });
        let items = edit
            .into_iter()
            .chain(duplicate)
            .chain(row.requests().into_iter().map(|request| {
                let view = view.clone();
                PopupMenuItem::new(request.label()).on_click(move |_, _, cx| {
                    view.update(cx, |_, cx| cx.emit(LibraryEvent::Theme(request.clone())))
                        .ok();
                })
            }))
            .collect();
        self.themes.select_id(id.clone());
        window.focus(&self.themes.focus, cx);
        self.themes.open_menu(id, position, items, window, cx);
        cx.notify();
    }

    fn theme_row(
        &self,
        position: usize,
        layout: Layout,
        cx: &Context<Self>,
    ) -> Option<Stateful<Div>> {
        let row = self.themes.at(position)?;
        let frame = row_frame(
            row.selector(),
            row.label(),
            row.height(),
            self.themes.cursor == Some(position),
            row.id(),
            Self::show_theme_menu,
            cx,
        )
        .on_click(cx.listener(move |library, _, window: &mut Window, cx| {
            library.themes.select(Some(position));
            window.focus(&library.themes.focus, cx);
            library.open_theme_row(layout, window, cx);
            cx.notify();
        }));
        Some(match row {
            ListedTheme::Invalid {
                name,
                error,
                in_use,
            } => frame
                .child(
                    h_flex()
                        .gap_2()
                        .child(div().truncate().child(name.clone()))
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().danger)
                                .child("Invalid"),
                        )
                        .when(*in_use, |line| line.child(div().text_xs().child("In use"))),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().danger)
                        .line_clamp(3)
                        .child(error_chain(error.as_ref())),
                ),
            ListedTheme::Valid { preview, in_use } => {
                let name = &preview.name;
                let mode = mode_label(preview.mode);
                let in_use = in_use.then(|| format!("library-theme-in-use-{name}"));
                let selector = row.selector();
                let swatches = h_flex().flex_wrap().gap_2().children(
                    COLOUR_LABELS
                        .into_iter()
                        .zip(preview.swatches)
                        .map(|(label, colour)| {
                            let selector = format!("{selector}-{}", label.to_lowercase());
                            h_flex()
                                .gap_1()
                                .child(swatch(selector, label, colour, cx).size(px(12.)))
                                .child(div().text_xs().child(label))
                        }),
                );
                frame
                    .child(
                        h_flex()
                            .gap_2()
                            .child(div().truncate().child(name.clone()))
                            .child(
                                div()
                                    .rounded_sm()
                                    .px_1()
                                    .text_xs()
                                    .bg(cx.theme().secondary)
                                    .child(mode),
                            )
                            .when_some(in_use, |line, selector| {
                                line.child(
                                    div()
                                        .debug_selector(move || selector)
                                        .text_xs()
                                        .child("In use"),
                                )
                            }),
                    )
                    .child(swatches)
            }
        })
    }
}
