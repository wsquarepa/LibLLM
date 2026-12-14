//! What can be done with the object at the cursor. Each kind supplies one list of `Action`s,
//! which its row menu, the buttons under its details and its keys all run.

use std::rc::Rc;

use gpui::{Context, Div, SharedString, Stateful, Window, prelude::*};
use gpui_component::button::ButtonVariants as _;
use gpui_component::menu::PopupMenuItem;
use gpui_component::{ActiveTheme as _, Disableable as _, Icon};
use gpui_kit_assets::IconName;

use super::cards::card_actions;
use super::grid::CardGridHost as _;
use super::request::{ItemId, LibraryRequest, RowItem};
use super::{Kind, Library, LibraryEvent, OpenFromRow};
use crate::detail_panel;
use crate::dialog_controls::{icon_button, labelled_button};
use crate::tooltip::tooltipped;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    Edit,
    Rename,
    New,
    Duplicate,
    Export,
    Restore,
    ShowInFolder,
    Delete,
}

/// How the bar under the details draws an action.
enum Look {
    Text,
    IconAndText(IconName),
    /// Named by its tooltip.
    Icon(IconName),
}

impl Act {
    fn label(self) -> &'static str {
        match self {
            Self::Edit => "Edit\u{2026}",
            Self::Rename => "Rename",
            Self::New => "New",
            Self::Duplicate => "Duplicate",
            Self::Export => "Export\u{2026}",
            Self::Restore => "Restore built-in",
            Self::ShowInFolder => "Show in folder",
            Self::Delete => "Delete",
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Edit => "edit",
            Self::Rename => "rename",
            Self::New => "new",
            Self::Duplicate => "duplicate",
            Self::Export => "export",
            Self::Restore => "restore",
            Self::ShowInFolder => "show-in-folder",
            Self::Delete => "delete",
        }
    }

    /// How an object of `kind` offers the action under its details, or `None` when only its menu
    /// does.
    fn look(self, kind: Kind) -> Option<Look> {
        Some(match (self, kind) {
            (Self::Rename | Self::New, _) => return None,
            (Self::Edit | Self::Duplicate, Kind::SystemPrompt | Kind::Theme) => Look::Text,
            (Self::Edit, _) => Look::IconAndText(IconName::Pencil),
            (Self::Duplicate, Kind::Character | Kind::Persona) => Look::IconAndText(IconName::Copy),
            (Self::Duplicate, _) => Look::Icon(IconName::Copy),
            (Self::Export, Kind::InstructPreset | Kind::ContextPreset | Kind::ReasoningPreset) => {
                Look::Icon(IconName::Upload)
            }
            (Self::Export, _) => Look::IconAndText(IconName::Upload),
            (Self::Restore, _) => Look::IconAndText(IconName::RotateCcw),
            (Self::ShowInFolder, _) => Look::IconAndText(IconName::FolderOpen),
            (Self::Delete, Kind::Character | Kind::Persona | Kind::SystemPrompt | Kind::Theme) => {
                Look::IconAndText(IconName::Trash)
            }
            (Self::Delete, _) => Look::Icon(IconName::Trash),
        })
    }
}

/// Names the button of `act` under the details of an object of `kind` so headless tests can find
/// it.
pub fn action_selector(kind: Kind, act: Act) -> String {
    format!("library-{}-{}", kind.key(), act.key())
}

/// An [`Act`] on one object.
pub(super) struct Action {
    pub(super) act: Act,
    /// Why the object does not allow it.
    pub(super) refused: Option<SharedString>,
    run: OpenFromRow,
}

impl Action {
    pub(super) fn runs(
        act: Act,
        run: impl Fn(&mut Library, &mut Window, &mut Context<Library>) + 'static,
    ) -> Self {
        Self {
            act,
            refused: None,
            run: Rc::new(run),
        }
    }

    pub(super) fn asks(act: Act, event: impl Into<LibraryEvent>) -> Self {
        let event = event.into();
        Self::runs(act, move |_, _, cx| cx.emit(event.clone()))
    }

    /// Opens an editor with `open`, which fills it from the rows, once they show every change
    /// asked for before: a draft of a row that a change under way replaces would put the old one
    /// back.
    pub(super) fn opens(
        act: Act,
        open: impl Fn(&mut Library, &mut Window, &mut Context<Library>) + 'static,
    ) -> Self {
        Self::asks(act, LibraryEvent::OnceStored(Rc::new(open)))
    }

    pub(super) fn renames(item: RowItem) -> Self {
        Self::runs(Act::Rename, move |library, window, cx| {
            library.begin_rename(item, window, cx);
        })
    }

    pub(super) fn deletes(item: ItemId) -> Self {
        Self::asks(Act::Delete, LibraryRequest::Delete(item))
    }

    pub(super) fn unless(self, refused: Option<SharedString>) -> Self {
        Self { refused, ..self }
    }

    fn menu_item(self, cx: &Context<Library>) -> PopupMenuItem {
        let library = cx.weak_entity();
        PopupMenuItem::new(self.act.label())
            .disabled(self.refused.is_some())
            .on_click(move |_, window, cx| {
                library
                    .update(cx, |library, cx| library.perform(&self, window, cx))
                    .ok();
            })
    }

    fn button(self, kind: Kind, look: Look, cx: &Context<Library>) -> Stateful<Div> {
        let label = self.act.label();
        let id = SharedString::from(action_selector(kind, self.act));
        let refused = self.refused.clone();
        let labelled = |icon| (labelled_button(id.clone(), icon, label, None), None);
        let (button, tooltip) = match look {
            Look::Text => labelled(None),
            Look::IconAndText(icon) => labelled(Some(icon)),
            Look::Icon(icon) => {
                let colour = match self.act {
                    Act::Delete => cx.theme().danger,
                    _ => cx.theme().muted_foreground,
                };
                // A disabled button keeps its own colour, which is how it looks switched off.
                let icon = Icon::new(icon).when(refused.is_none(), |icon| icon.text_color(colour));
                let tooltip = refused.clone().unwrap_or_else(|| label.into());
                (icon_button(id.clone(), icon, label), Some(tooltip))
            }
        };
        let plain = self.act == Act::Delete && kind != Kind::Theme;
        let button = button
            .map(|button| {
                if plain {
                    button.ghost()
                } else {
                    button.secondary()
                }
            })
            .disabled(refused.is_some())
            .on_click(cx.listener(move |library, _, window, cx| {
                library.perform(&self, window, cx);
            }));
        tooltipped(id, tooltip, button)
    }
}

impl Library {
    /// What can be done with the object at the cursor.
    fn actions(&self) -> Vec<Action> {
        match self.browser.kind.cards() {
            Some(_) => self.cursor_card().map(|card| card_actions(&card.id)),
            None => self.browser.selected().map(|item| item.actions()),
        }
        .unwrap_or_default()
    }

    pub(super) fn action(&self, act: Act) -> Option<Action> {
        self.actions().into_iter().find(|action| action.act == act)
    }

    pub(super) fn perform(&mut self, action: &Action, window: &mut Window, cx: &mut Context<Self>) {
        if !self.holds_editor_or_import() {
            (action.run)(self, window, cx);
        }
    }

    /// Does `act` with the object at the cursor, as its key asks, or says why the object does not
    /// allow it.
    pub(super) fn act(&mut self, act: Act, window: &mut Window, cx: &mut Context<Self>) {
        let Some(action) = self.action(act) else {
            return;
        };
        if let Some(reason) = &action.refused {
            self.browser.note = Some(reason.clone());
            cx.notify();
        } else {
            self.perform(&action, window, cx);
        }
    }

    /// The menu of the object at the cursor.
    pub(super) fn menu_items(&self, cx: &Context<Self>) -> Vec<PopupMenuItem> {
        self.actions()
            .into_iter()
            .map(|action| action.menu_item(cx))
            .collect()
    }

    /// The buttons under the details of the object at the cursor. One it does not allow is left
    /// out, except a sampling preset's, which is drawn switched off.
    pub(super) fn action_bar(&self, cx: &Context<Self>) -> Div {
        let kind = self.browser.kind;
        // Delete is held apart from the other actions.
        let apart = !matches!(kind, Kind::SystemPrompt | Kind::Theme);
        let buttons = self
            .actions()
            .into_iter()
            .filter(|action| action.refused.is_none() || kind == Kind::SamplingPreset)
            .filter_map(|action| Some((action.act.look(kind)?, action)));
        let (delete, others): (Vec<_>, Vec<_>) =
            buttons.partition(|(_, action)| action.act == Act::Delete);
        let draw = |(look, action): (Look, Action)| action.button(kind, look, cx);
        detail_panel::footer()
            .children(others.into_iter().map(draw))
            .children(
                delete
                    .into_iter()
                    .map(|delete| draw(delete).when(apart, |delete| delete.ml_auto())),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_draws_export_with_the_upload_icon() {
        for kind in [
            Kind::WorldBook,
            Kind::InstructPreset,
            Kind::ContextPreset,
            Kind::ReasoningPreset,
            Kind::Macro,
            Kind::Theme,
        ] {
            let icon = match Act::Export.look(kind) {
                Some(Look::IconAndText(icon) | Look::Icon(icon)) => Some(icon),
                Some(Look::Text) | None => None,
            };
            assert_eq!(icon, Some(IconName::Upload), "{kind:?}");
        }
    }
}
