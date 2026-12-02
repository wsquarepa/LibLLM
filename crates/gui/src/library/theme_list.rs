//! The Themes row list, with each theme's mode, base colours and use in the configuration.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use adamantine_app::theme_store::same_theme_name;
use adamantine_core::config::AppearanceConfig;
use adamantine_core::text::error_chain;
use gpui::{
    App, Context, Div, Pixels, Point, Role, SharedString, Stateful, Window, div, prelude::*, px,
};
use gpui_component::ThemeToken;
use gpui_component::menu::PopupMenuItem;
use gpui_component::{ActiveTheme as _, h_flex};

use super::row_list::{Row, RowList, RowListView, row_frame};
use super::{Kind, Layout, Library, LibraryEvent};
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

    fn file(&self) -> Option<(&Path, Option<&str>)> {
        match self {
            Self::Valid { preview, .. } => match &preview.source {
                ThemeSource::BuiltIn(_) => None,
                ThemeSource::File(path) => Some((path, Some(&preview.name))),
            },
            Self::Invalid { error, .. } => Some((error.path(), error.name())),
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

    /// Opens the Themes list if the Library is free to switch kinds.
    pub(crate) fn browse_themes(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.editor.is_some() || self.import.is_some() {
            return false;
        }
        self.switch_kind(Kind::Theme, window, cx);
        self.focus_filter(window, cx);
        true
    }

    pub(crate) fn show_themes(
        &mut self,
        previews: Vec<ThemePreview>,
        invalid: &[Rc<InvalidTheme>],
        appearance: &AppearanceConfig,
        cx: &mut Context<Self>,
    ) {
        let configured = |name: &str| {
            [&appearance.light_theme, &appearance.dark_theme]
                .into_iter()
                .any(|slot| same_theme_name(slot, name))
        };
        let built_ins = built_in_names(cx);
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
        cx.notify();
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
            rename: |_, _, _, cx| cx.propagate(),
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
        let items = row
            .requests()
            .into_iter()
            .map(|request| {
                let view = view.clone();
                PopupMenuItem::new(request.label()).on_click(move |_, _, cx| {
                    view.update(cx, |_, cx| cx.emit(LibraryEvent::Theme(request.clone())))
                        .ok();
                })
            })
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
