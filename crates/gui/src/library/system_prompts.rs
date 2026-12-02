//! The System prompts Library rows, selection, and actions.

use adamantine_app::system_prompts::{PromptEntry, copy_name};
use gpui::{
    App, AppContext as _, ClickEvent, Context, Div, Entity, FocusHandle, Pixels, Point,
    ScrollStrategy, Stateful, Window, div, prelude::*, px,
};
use gpui_component::text::TextViewState;
use gpui_component::{ActiveTheme as _, VirtualListScrollHandle};
use uuid::Uuid;

use super::detail::marked;
use super::row_list::{RowList, menu_item, row_frame};
use super::system_prompt_editor::{Draft, EditorDraft, SystemPromptEditorStart};
use super::{
    Arrival, DuplicateItem, Kind, Layout, Library, LibraryEvent, NewItem, name_matches, usage_label,
};
use crate::confirm;
use crate::detail_panel;
use crate::dialog_controls::labelled_button;
use crate::keyboard::{CursorDirection, cursor_index};
use crate::markdown::prepare;
use crate::row_menu::RowMenu;
use gpui_component::button::ButtonVariants as _;
use gpui_kit_assets::IconName;

const ROW_HEIGHT: Pixels = px(36.);

#[derive(Clone)]
pub(crate) enum SystemPromptRequest {
    Save {
        id: Option<Uuid>,
        name: String,
        content: String,
    },
    Delete(Uuid),
}

/// What a delete confirmation says: the prompt, and what happens to the sessions that link it.
fn deletion_consequence(name: &str, sessions: usize) -> String {
    let moved = match sessions {
        0 => "",
        1 => "; it moves to Assistant or Roleplay",
        _ => "; they move to Assistant or Roleplay",
    };
    format!("Delete “{name}”? {}{moved}", usage_label(sessions))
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

    pub(super) fn editor_draft(&self, start: SystemPromptEditorStart) -> Option<EditorDraft> {
        let find = |id| self.entries().iter().find(|entry| entry.prompt.id == id);
        match start {
            SystemPromptEditorStart::New => Some(EditorDraft::unsaved(Draft::default())),
            SystemPromptEditorStart::Stored(id) => {
                let entry = find(id)?;
                Some(EditorDraft {
                    draft: entry.prompt.clone().into(),
                    builtin: entry.prompt.builtin,
                    usage: Some(entry.usage),
                })
            }
            SystemPromptEditorStart::Duplicate(id) => {
                let entry = find(id)?;
                let name = copy_name(
                    &entry.prompt.name,
                    self.entries().iter().map(|entry| &entry.prompt),
                );
                Some(EditorDraft::unsaved(Draft {
                    id: None,
                    name,
                    content: entry.prompt.content.clone(),
                }))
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
            deletion_consequence(&entry.prompt.name, entry.usage),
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
        let item = menu_item(id, cx);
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
        RowList {
            id: "library-system-prompt-list",
            rows_id: "library-system-prompt-rows",
            focus: &self.system_prompts.focus,
            scroll: &self.system_prompts.scroll,
            count: self.system_prompts.filtered.len(),
            status: self.system_prompts.status().map(Into::into),
            row_height: |_, _| ROW_HEIGHT,
            row: Self::system_prompt_row,
            selection: |library| {
                let prompts = &library.system_prompts;
                Some((prompts.cursor?, prompts.selected()?.prompt.id))
            },
            move_cursor: Self::move_system_prompt_cursor,
            open: Self::open_system_prompt_row,
            rename: Self::rename_system_prompt,
            delete: Self::delete_system_prompt,
            show_menu: Self::show_system_prompt_menu,
        }
        .render(self, width, layout, cx)
        .on_action(cx.listener(|library, _: &NewItem, window, cx| {
            library.new_system_prompt(window, cx);
        }))
        .on_action(cx.listener(|library, _: &DuplicateItem, window, cx| {
            if let Some(entry) = library.system_prompts.selected() {
                library.duplicate_system_prompt(entry.prompt.id, window, cx);
            }
        }))
    }

    fn system_prompt_row(
        &self,
        position: usize,
        layout: Layout,
        cx: &Context<Self>,
    ) -> Option<Stateful<Div>> {
        let entry = self.system_prompts.at(position)?;
        let id = entry.prompt.id;
        let selector = format!("library-system-prompt-{id}");
        let selected = self.system_prompts.cursor == Some(position);
        Some(
            row_frame(
                selector,
                entry.prompt.name.clone(),
                ROW_HEIGHT,
                selected,
                id,
                Self::show_system_prompt_menu,
                cx,
            )
            .child(div().truncate().child(entry.prompt.name.clone()))
            .on_click(cx.listener(move |library, event: &ClickEvent, window, cx| {
                library.system_prompts.select(Some(position), cx);
                window.focus(&library.system_prompts.focus, cx);
                if layout == Layout::Narrow || event.click_count() == 2 {
                    library.open_system_prompt_row(layout, window, cx);
                }
                cx.notify();
            })),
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

#[cfg(test)]
mod tests {
    use super::deletion_consequence;

    #[test]
    fn a_delete_confirmation_counts_the_sessions_and_says_where_they_move() {
        assert_eq!(
            [0, 1, 2].map(|count| deletion_consequence("Muse", count)),
            [
                "Delete “Muse”? Used by no sessions",
                "Delete “Muse”? Used by 1 session; it moves to Assistant or Roleplay",
                "Delete “Muse”? Used by 2 sessions; they move to Assistant or Roleplay",
            ]
        );
    }
}
