//! The System prompts Library rows, selection, and actions.

use std::rc::Rc;

use adamantine_core::system_prompt::SystemPrompt;
use gpui::{
    App, AppContext as _, ClickEvent, Context, Entity, FocusHandle, MouseButton, MouseDownEvent,
    Pixels, Point, Role, ScrollStrategy, SharedString, Window, div, point, prelude::*, px, size,
};
use gpui_component::menu::PopupMenuItem;
use gpui_component::text::TextViewState;
use gpui_component::{ActiveTheme as _, VirtualListScrollHandle, v_flex, v_virtual_list};
use uuid::Uuid;

use super::detail::marked;
use super::system_prompt_editor::{Draft, SystemPromptEditorStart};
use super::{
    Arrival, DeleteItem, DuplicateItem, EMPTY_SELECTOR, Kind, Layout, Library, LibraryEvent,
    NewItem, OpenCard, RenameItem, ShowItemMenu, name_matches,
};
use crate::confirm;
use crate::detail_panel;
use crate::dialog_controls::labelled_button;
use crate::keyboard::{
    CursorDirection, LIBRARY_LIST_CONTEXT, NextItem, PreviousItem, cursor_index,
};
use crate::markdown::prepare;
use crate::row_menu::RowMenu;
use crate::theme;
use gpui_component::button::ButtonVariants as _;
use gpui_kit_assets::IconName;

const ROW_HEIGHT: Pixels = px(36.);

pub(crate) struct PromptEntry {
    pub(crate) prompt: SystemPrompt,
    pub(crate) usage: usize,
}

#[derive(Clone)]
pub(crate) enum SystemPromptRequest {
    Save {
        id: Option<Uuid>,
        name: String,
        content: String,
    },
    Delete(Uuid),
}

pub(super) fn usage_label(count: usize) -> String {
    format!("Used by {count} sessions")
}

pub(super) struct SystemPromptList {
    listed: Option<Result<Vec<PromptEntry>, String>>,
    filtered: Vec<usize>,
    cursor: Option<usize>,
    markdown: Option<Entity<TextViewState>>,
    scroll: VirtualListScrollHandle,
    pub(super) focus: FocusHandle,
    pub(super) row_menu: Entity<RowMenu>,
    pub(super) deleting: bool,
}

impl SystemPromptList {
    pub(super) fn new(cx: &mut App) -> Self {
        Self {
            listed: None,
            filtered: Vec::new(),
            cursor: None,
            markdown: None,
            scroll: VirtualListScrollHandle::new(),
            focus: cx.focus_handle(),
            row_menu: cx.new(|_| RowMenu::default()),
            deleting: false,
        }
    }

    fn entries(&self) -> &[PromptEntry] {
        self.listed
            .as_ref()
            .and_then(|listed| listed.as_deref().ok())
            .unwrap_or_default()
    }

    pub(super) fn count(&self) -> Option<usize> {
        self.listed.as_ref()?.as_ref().ok().map(Vec::len)
    }

    fn at(&self, position: usize) -> Option<&PromptEntry> {
        self.entries().get(*self.filtered.get(position)?)
    }

    fn position(&self, id: Uuid) -> Option<usize> {
        self.filtered
            .iter()
            .position(|&index| self.entries()[index].prompt.id == id)
    }

    fn selected(&self) -> Option<&PromptEntry> {
        self.cursor.and_then(|position| self.at(position))
    }

    fn select(&mut self, position: Option<usize>, cx: &mut App) {
        self.cursor = position;
        self.markdown = self
            .selected()
            .filter(|entry| !entry.prompt.content.is_empty())
            .map(|entry| {
                cx.new(|cx| TextViewState::markdown(&prepare(&entry.prompt.content).markdown, cx))
            });
        if let Some(position) = position {
            self.scroll
                .scroll_to_item(position, ScrollStrategy::Nearest);
        }
    }

    pub(super) fn editor_draft(
        &self,
        start: SystemPromptEditorStart,
    ) -> Option<(Draft, bool, usize)> {
        let find = |id| self.entries().iter().find(|entry| entry.prompt.id == id);
        match start {
            SystemPromptEditorStart::New => Some((Draft::default(), false, 0)),
            SystemPromptEditorStart::Stored(id) => {
                let entry = find(id)?;
                Some((
                    entry.prompt.clone().into(),
                    entry.prompt.builtin,
                    entry.usage,
                ))
            }
            SystemPromptEditorStart::Duplicate(id) => {
                let entry = find(id)?;
                let original = &entry.prompt.name;
                let base = format!("{original} copy");
                let names = self.entries();
                let used = |name: &str| {
                    names.iter().any(|entry| {
                        adamantine_core::text::folded_name(&entry.prompt.name)
                            == adamantine_core::text::folded_name(name)
                    })
                };
                let mut name = base.clone();
                for suffix in 2.. {
                    if !used(&name) {
                        break;
                    }
                    name = format!("{base} {suffix}");
                }
                Some((
                    Draft {
                        id: None,
                        name,
                        content: entry.prompt.content.clone(),
                    },
                    false,
                    0,
                ))
            }
        }
    }

    fn status(&self) -> Option<&str> {
        match &self.listed {
            None => Some("Loading system prompts…"),
            Some(Err(error)) => Some(error),
            Some(Ok(_)) if self.filtered.is_empty() => Some("No matching system prompts"),
            Some(Ok(_)) => None,
        }
    }
}

impl Library {
    pub(crate) fn show_system_prompts(
        &mut self,
        result: anyhow::Result<Vec<PromptEntry>>,
        select: Option<Uuid>,
        cx: &mut Context<Self>,
    ) {
        let selected =
            select.or_else(|| self.system_prompts.selected().map(|entry| entry.prompt.id));
        self.system_prompts.listed = Some(result.map_err(|error| format!("{error:#}")));
        self.refilter_system_prompts(selected, cx);
    }

    pub(super) fn refilter_system_prompts(
        &mut self,
        selected: Option<Uuid>,
        cx: &mut Context<Self>,
    ) {
        let query = self.filter.read(cx).value();
        let list = &mut self.system_prompts;
        list.filtered = list
            .entries()
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| {
                name_matches(&entry.prompt.name, query.as_str()).then_some(index)
            })
            .collect();
        let position = selected
            .and_then(|id| list.position(id))
            .or_else(|| (!list.filtered.is_empty()).then_some(0));
        list.select(position, cx);
        if self.detail_view && self.kind == Kind::SystemPrompt && position.is_none() {
            self.detail_view = false;
        }
        cx.notify();
    }

    fn move_system_prompt_cursor(&mut self, direction: CursorDirection, cx: &mut Context<Self>) {
        let list = &mut self.system_prompts;
        if let Some(position) = cursor_index(list.cursor, list.filtered.len(), direction) {
            list.select(Some(position), cx);
            cx.notify();
        }
    }

    pub(super) fn new_system_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_system_prompt_draft(
            SystemPromptEditorStart::New,
            Arrival::FromList,
            None,
            window,
            cx,
        );
    }

    fn edit_system_prompt(&mut self, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        self.open_system_prompt_draft(
            SystemPromptEditorStart::Stored(id),
            Arrival::FromList,
            None,
            window,
            cx,
        );
    }

    fn rename_system_prompt(&mut self, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .system_prompts
            .entries()
            .iter()
            .any(|entry| entry.prompt.id == id && !entry.prompt.builtin)
        {
            self.edit_system_prompt(id, window, cx);
        }
    }

    fn duplicate_system_prompt(&mut self, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        self.open_system_prompt_draft(
            SystemPromptEditorStart::Duplicate(id),
            Arrival::FromList,
            None,
            window,
            cx,
        );
    }

    fn delete_system_prompt(&mut self, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        if self.system_prompts.deleting {
            return;
        }
        let Some(entry) = self
            .system_prompts
            .entries()
            .iter()
            .find(|entry| entry.prompt.id == id && !entry.prompt.builtin)
        else {
            return;
        };
        let library = cx.weak_entity();
        confirm::destructive(
            "Delete system prompt",
            format!(
                "Delete “{}”? {}; they move to Assistant or Roleplay",
                entry.prompt.name,
                usage_label(entry.usage)
            ),
            "Delete system prompt",
            window,
            cx,
            move |_, cx| {
                library
                    .update(cx, |library, cx| {
                        library.system_prompts.deleting = true;
                        cx.emit(LibraryEvent::SystemPrompt(SystemPromptRequest::Delete(id)));
                        cx.notify();
                    })
                    .ok();
            },
        );
    }

    pub(crate) fn system_prompt_delete_finished(&mut self, cx: &mut Context<Self>) {
        self.system_prompts.deleting = false;
        cx.notify();
    }

    fn open_system_prompt_row(
        &mut self,
        layout: Layout,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(entry) = self.system_prompts.selected() else {
            return;
        };
        if layout == Layout::Narrow {
            self.detail_view = true;
            window.focus(&self.back_focus, cx);
            cx.notify();
        } else {
            self.edit_system_prompt(entry.prompt.id, window, cx);
        }
    }

    fn show_system_prompt_menu(
        &mut self,
        id: Uuid,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(position) = self.system_prompts.position(id) else {
            return;
        };
        let Some(entry) = self.system_prompts.at(position) else {
            return;
        };
        let builtin = entry.prompt.builtin;
        self.system_prompts.select(Some(position), cx);
        window.focus(&self.system_prompts.focus, cx);
        let library = cx.weak_entity();
        let item =
            |label: &'static str,
             run: fn(&mut Library, Uuid, &mut Window, &mut Context<Library>)| {
                let library = library.clone();
                PopupMenuItem::new(label).on_click(move |_, window, cx| {
                    library
                        .update(cx, |library, cx| run(library, id, window, cx))
                        .ok();
                })
            };
        let mut items = vec![
            item("Edit…", Self::edit_system_prompt),
            item("New", |library, _, window, cx| {
                library.new_system_prompt(window, cx)
            }),
            item("Duplicate", Self::duplicate_system_prompt),
        ];
        if !builtin {
            items.insert(1, item("Rename", Self::rename_system_prompt));
            items.push(item("Delete", Self::delete_system_prompt));
        }
        self.system_prompts
            .row_menu
            .update(cx, |menu, cx| menu.open(at, items, window, cx));
        cx.notify();
    }

    pub(super) fn system_prompt_rows(
        &self,
        width: Pixels,
        layout: Layout,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let count = self.system_prompts.filtered.len();
        let list = v_flex()
            .id("library-system-prompt-list")
            .key_context(LIBRARY_LIST_CONTEXT)
            .track_focus(&self.system_prompts.focus.clone().tab_stop(count > 0))
            .role(Role::ListBox)
            .aria_label(Kind::SystemPrompt.label())
            .w_full()
            .flex_1()
            .min_h_0()
            .map(|list| theme::focus_ring(list, false, cx))
            .focus(|style| theme::focus_ring(style, true, cx))
            .on_action(cx.listener(|library, _: &PreviousItem, _, cx| {
                library.move_system_prompt_cursor(CursorDirection::Previous, cx);
            }))
            .on_action(cx.listener(|library, _: &NextItem, _, cx| {
                library.move_system_prompt_cursor(CursorDirection::Next, cx);
            }))
            .on_action(cx.listener(move |library, _: &OpenCard, window, cx| {
                library.open_system_prompt_row(layout, window, cx);
            }))
            .on_action(cx.listener(|library, _: &NewItem, window, cx| {
                library.new_system_prompt(window, cx);
            }))
            .on_action(cx.listener(|library, _: &DuplicateItem, window, cx| {
                if let Some(entry) = library.system_prompts.selected() {
                    library.duplicate_system_prompt(entry.prompt.id, window, cx);
                }
            }))
            .on_action(cx.listener(|library, _: &RenameItem, window, cx| {
                if let Some(entry) = library.system_prompts.selected() {
                    library.rename_system_prompt(entry.prompt.id, window, cx);
                }
            }))
            .on_action(cx.listener(|library, _: &DeleteItem, window, cx| {
                if let Some(entry) = library.system_prompts.selected() {
                    library.delete_system_prompt(entry.prompt.id, window, cx);
                }
            }))
            .on_action(cx.listener(|library, _: &ShowItemMenu, window, cx| {
                let prompts = &library.system_prompts;
                if let Some(position) = prompts.cursor
                    && let Some(entry) = prompts.at(position)
                {
                    let scroll = prompts.scroll.base_handle();
                    let bounds = scroll.bounds();
                    let top = bounds.top() + scroll.offset().y + ROW_HEIGHT * position as f32;
                    library.show_system_prompt_menu(
                        entry.prompt.id,
                        point(bounds.left(), top.max(bounds.top())),
                        window,
                        cx,
                    );
                }
            }));
        if let Some(status) = self.system_prompts.status() {
            return list.child(
                div()
                    .debug_selector(|| EMPTY_SELECTOR.to_owned())
                    .text_color(cx.theme().muted_foreground)
                    .child(status.to_owned()),
            );
        }
        list.child(
            v_virtual_list(
                cx.entity(),
                "library-system-prompt-rows",
                Rc::new(vec![size(width, ROW_HEIGHT); count]),
                move |library, visible, _, cx| {
                    visible
                        .filter_map(|position| library.system_prompt_row(position, layout, cx))
                        .collect()
                },
            )
            .track_scroll(&self.system_prompts.scroll),
        )
    }

    fn system_prompt_row(
        &self,
        position: usize,
        layout: Layout,
        cx: &Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let entry = self.system_prompts.at(position)?;
        let id = entry.prompt.id;
        let selector = format!("library-system-prompt-{id}");
        let selected = self.system_prompts.cursor == Some(position);
        Some(
            v_flex()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector)
                .role(Role::ListBoxOption)
                .aria_label(entry.prompt.name.clone())
                .aria_selected(selected)
                .w_full()
                .h(ROW_HEIGHT)
                .px_2()
                .justify_center()
                .rounded(cx.theme().radius)
                .cursor_pointer()
                .map(|row| theme::focus_ring(row, selected, cx))
                .when(selected, |row| row.bg(cx.theme().accent))
                .hover(|row| row.bg(cx.theme().accent))
                .child(div().truncate().child(entry.prompt.name.clone()))
                .on_click(cx.listener(move |library, event: &ClickEvent, window, cx| {
                    library.system_prompts.select(Some(position), cx);
                    window.focus(&library.system_prompts.focus, cx);
                    if layout == Layout::Narrow || event.click_count() == 2 {
                        library.open_system_prompt_row(layout, window, cx);
                    }
                    cx.notify();
                }))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |library, event: &MouseDownEvent, window, cx| {
                        window.prevent_default();
                        cx.stop_propagation();
                        library.show_system_prompt_menu(id, event.position, window, cx);
                    }),
                ),
        )
    }

    pub(super) fn system_prompt_detail(
        &self,
        layout: Layout,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<Vec<gpui::AnyElement>> {
        let entry = self.system_prompts.selected()?;
        let id = entry.prompt.id;
        let mut contents = Vec::new();
        if layout == Layout::Narrow {
            contents.push(self.detail_back(cx).into_any_element());
        }
        contents.extend([
            detail_panel::heading(&entry.prompt.name).into_any_element(),
            div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(usage_label(entry.usage))
                .into_any_element(),
            detail_panel::body_text(self.system_prompts.markdown.as_ref(), "No body", window, cx)
                .into_any_element(),
        ]);
        let edit = "library-system-prompt-edit";
        let duplicate = "library-system-prompt-duplicate";
        let delete = "library-system-prompt-delete";
        let actions = detail_panel::footer()
            .child(marked(
                edit,
                labelled_button(edit, None, "Edit…", None)
                    .secondary()
                    .on_click(cx.listener(move |library, _, window, cx| {
                        library.edit_system_prompt(id, window, cx)
                    })),
            ))
            .child(marked(
                duplicate,
                labelled_button(duplicate, None, "Duplicate", None)
                    .secondary()
                    .on_click(cx.listener(move |library, _, window, cx| {
                        library.duplicate_system_prompt(id, window, cx)
                    })),
            ))
            .when(!entry.prompt.builtin, |actions| {
                actions.child(marked(
                    delete,
                    labelled_button(delete, Some(IconName::Trash), "Delete", None)
                        .ghost()
                        .on_click(cx.listener(move |library, _, window, cx| {
                            library.delete_system_prompt(id, window, cx)
                        })),
                ))
            });
        Some(vec![
            detail_panel::scrolled(
                format!("library-system-prompt-scroll-{id}").into(),
                contents,
            )
            .into_any_element(),
            actions.into_any_element(),
        ])
    }
}
