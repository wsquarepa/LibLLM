//! The System prompts Library rows, selection, and actions.

use adamantine_app::system_prompts::{PromptEntry, copy_name};
use gpui::{
    App, AppContext as _, ClickEvent, Context, Div, Entity, Pixels, Point, Stateful, Window, div,
    prelude::*, px,
};
use gpui_component::ActiveTheme as _;
use gpui_component::text::TextViewState;
use uuid::Uuid;

use super::detail::marked;
use super::editing::open_once_stored;
use super::editor::EditorId;
use super::row_list::{Row, RowList, RowListView, menu_item, row_frame};
use super::system_prompt_editor::{
    EditorDraft, SystemPromptDraft, SystemPromptEditor, SystemPromptEditorStart,
};
use super::{Arrival, Kind, Layout, Library, LibraryEvent, usage_label};
use crate::confirm;
use crate::detail_panel;
use crate::dialog_controls::labelled_button;
use crate::keyboard::CursorDirection;
use crate::markdown::prepare;
use gpui_component::button::ButtonVariants as _;
use gpui_kit_assets::IconName;

const ROW_HEIGHT: Pixels = px(36.);

#[derive(Clone, PartialEq)]
pub(crate) enum SystemPromptRequest {
    Save(EditorId, SystemPromptDraft),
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

impl Row for PromptEntry {
    fn id(&self) -> Uuid {
        self.prompt.id
    }

    fn name(&self) -> &str {
        &self.prompt.name
    }
}

pub(super) struct SystemPromptList {
    pub(super) rows: RowList<PromptEntry>,
    /// The selected prompt's body, rendered as the cursor moves to it.
    markdown: Option<Entity<TextViewState>>,
    pub(super) deleting: bool,
}

impl SystemPromptList {
    pub(super) fn new(cx: &mut App) -> Self {
        Self {
            rows: RowList::new(cx),
            markdown: None,
            deleting: false,
        }
    }

    fn entries(&self) -> &[PromptEntry] {
        self.rows.all()
    }

    fn find(&self, id: Uuid) -> Option<&PromptEntry> {
        self.rows.get(id)
    }

    /// Renders the body of the prompt now at the cursor. Every change of the cursor or of the
    /// listed prompts calls this.
    fn render_selected(&mut self, cx: &mut App) {
        self.markdown = self
            .rows
            .selected()
            .filter(|entry| !entry.prompt.content.is_empty())
            .map(|entry| {
                cx.new(|cx| TextViewState::markdown(&prepare(&entry.prompt.content).markdown, cx))
            });
    }

    pub(super) fn editor_draft(&self, start: SystemPromptEditorStart) -> Option<EditorDraft> {
        match start {
            SystemPromptEditorStart::New => {
                Some(EditorDraft::unsaved(SystemPromptDraft::default()))
            }
            SystemPromptEditorStart::Stored(id) => {
                let entry = self.find(id)?;
                Some(EditorDraft {
                    draft: entry.prompt.clone().into(),
                    builtin: entry.prompt.builtin,
                    usage: Some(entry.usage),
                })
            }
            SystemPromptEditorStart::Duplicate(id) => {
                let entry = self.find(id)?;
                let name = copy_name(
                    &entry.prompt.name,
                    self.entries().iter().map(|entry| &entry.prompt),
                );
                Some(EditorDraft::unsaved(SystemPromptDraft {
                    id: None,
                    name,
                    content: entry.prompt.content.clone(),
                }))
            }
        }
    }
}

/// Opens the editor `start` asks for from a row of the list, as [`open_once_stored`] says.
fn open_listed(start: SystemPromptEditorStart, cx: &mut Context<Library>) {
    open_once_stored(cx, move |library, window, cx| {
        library
            .open_system_prompt_draft(start, Arrival::List, None, window, cx)
            .ok();
    });
}

impl Library {
    /// Shows the stored prompts, or why they could not be read.
    pub(crate) fn show_system_prompts(
        &mut self,
        result: anyhow::Result<Vec<PromptEntry>>,
        cx: &mut Context<Self>,
    ) {
        let list = &mut self.system_prompts;
        list.rows
            .relist(result.map_err(|error| format!("{error:#}")));
        list.render_selected(cx);
        self.leave_empty_detail_view();
        cx.notify();
    }

    pub(super) fn filter_system_prompts(&mut self, query: String, cx: &mut Context<Self>) {
        let list = &mut self.system_prompts;
        list.rows.close_menu(cx);
        list.rows.filter(query);
        list.render_selected(cx);
        self.leave_empty_detail_view();
        cx.notify();
    }

    /// Leaves the narrow layout's details when no prompt is left at the cursor to show.
    fn leave_empty_detail_view(&mut self) {
        if self.detail_view
            && self.kind == Kind::SystemPrompt
            && self.system_prompts.rows.selected().is_none()
        {
            self.detail_view = false;
        }
    }

    fn move_system_prompt_cursor(&mut self, direction: CursorDirection, cx: &mut Context<Self>) {
        let list = &mut self.system_prompts;
        if list.rows.step(direction).is_some() {
            list.render_selected(cx);
            cx.notify();
        }
    }

    pub(super) fn select_system_prompt(&mut self, id: Uuid, cx: &mut Context<Self>) {
        let list = &mut self.system_prompts;
        list.rows.select_id(id);
        list.render_selected(cx);
        cx.notify();
    }

    /// Answers `editor`, whose draft was stored as prompt `id` and reads `stored`, as
    /// [`Self::saved`] does, then tells whoever asked for the prompt from outside the Library.
    pub(crate) fn system_prompt_saved(
        &mut self,
        editor: EditorId,
        id: Uuid,
        stored: SystemPromptDraft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let on_saved = self
            .editor::<SystemPromptEditor>()
            .filter(|_| self.holds_editor(editor))
            .and_then(|form| form.read(cx).on_saved.clone());
        self.saved::<SystemPromptEditor>(
            editor,
            SystemPromptDraft {
                id: Some(id),
                ..stored
            },
            |library, _, cx| library.select_system_prompt(id, cx),
            window,
            cx,
        );
        if let Some(on_saved) = on_saved {
            window.defer(cx, move |window, cx| on_saved(id, window, cx));
        }
    }

    pub(super) fn new_system_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_system_prompt_draft(
            SystemPromptEditorStart::New,
            Arrival::List,
            None,
            window,
            cx,
        )
        .ok();
    }

    fn edit_system_prompt(&mut self, id: Uuid, _: &mut Window, cx: &mut Context<Self>) {
        open_listed(SystemPromptEditorStart::Stored(id), cx);
    }

    fn rename_system_prompt(&mut self, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .system_prompts
            .find(id)
            .is_some_and(|entry| !entry.prompt.builtin)
        {
            self.edit_system_prompt(id, window, cx);
        }
    }

    pub(super) fn duplicate_system_prompt(
        &mut self,
        id: Uuid,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        open_listed(SystemPromptEditorStart::Duplicate(id), cx);
    }

    fn delete_system_prompt(&mut self, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        if self.system_prompts.deleting {
            return;
        }
        let Some(entry) = self
            .system_prompts
            .find(id)
            .filter(|entry| !entry.prompt.builtin)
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
        let Some(entry) = self.system_prompts.rows.selected() else {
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
        let Some(builtin) = self
            .system_prompts
            .find(id)
            .map(|entry| entry.prompt.builtin)
        else {
            return;
        };
        self.system_prompts.rows.close_menu(cx);
        self.select_system_prompt(id, cx);
        window.focus(&self.system_prompts.rows.focus, cx);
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
            .rows
            .open_menu(id, at, items, window, cx);
        cx.notify();
    }

    pub(super) fn system_prompt_rows(
        &self,
        width: Pixels,
        layout: Layout,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        RowListView {
            id: "library-system-prompt-list",
            rows_id: "library-system-prompt-rows",
            list: &self.system_prompts.rows,
            kind: "system prompts",
            row_height: |_, _| ROW_HEIGHT,
            row: Self::system_prompt_row,
            move_cursor: Self::move_system_prompt_cursor,
            open: Self::open_system_prompt_row,
            rename: Self::rename_system_prompt,
            delete: Self::delete_system_prompt,
            show_menu: Self::show_system_prompt_menu,
            state: |library| &library.system_prompts.rows,
        }
        .render(self, width, layout, cx)
    }

    fn system_prompt_row(
        &self,
        position: usize,
        layout: Layout,
        cx: &Context<Self>,
    ) -> Option<Stateful<Div>> {
        let entry = self.system_prompts.rows.at(position)?;
        let id = entry.prompt.id;
        let selector = format!("library-system-prompt-{id}");
        let selected = self.system_prompts.rows.cursor == Some(position);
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
                library.select_system_prompt(id, cx);
                window.focus(&library.system_prompts.rows.focus, cx);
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
        let entry = self.system_prompts.rows.selected()?;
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
            detail_panel::body_text(
                self.system_prompts.markdown.as_ref(),
                "No body",
                &self.code_copy(cx),
                window,
                cx,
            )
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
