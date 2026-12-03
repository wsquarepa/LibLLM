//! The detail panel beside a card grid: the object at the cursor with its picture, chat count,
//! Change picture, About and first message.

use adamantine_app::characters::LibraryEntry;
use gpui::{
    AnyElement, AppContext as _, Context, Div, Entity, Role, SharedString, Window, div, prelude::*,
    px,
};
use gpui_component::button::{Button, ButtonCustomVariant, ButtonVariants as _};
use gpui_component::text::TextViewState;
use gpui_component::{ActiveTheme as _, Disableable as _, h_flex};
use gpui_kit_assets::IconName;

use super::{
    BACK_SELECTOR, CHANGE_PICTURE_SELECTOR, CHARACTER_DELETE_SELECTOR,
    CHARACTER_DUPLICATE_SELECTOR, CHARACTER_EDIT_SELECTOR, FIRST_MESSAGE_SELECTOR, Kind, Layout,
    Library, PERSONA_DELETE_SELECTOR, PERSONA_DUPLICATE_SELECTOR, PERSONA_EDIT_SELECTOR,
    PICTURE_ERROR_SELECTOR, chat_count_label,
};
use crate::detail_panel::{self, CodeCopy, IdentityShape, section_label};
use crate::dialog_controls::labelled_button;
use crate::markdown::prepare;
use crate::portrait::PortraitId;
use crate::theme::type_scale::{SECONDARY_SIZE, SUPPORTING_SIZE};

const IDENTITY: IdentityShape = IdentityShape {
    picture_width: px(80.),
    picture_radius: px(13.),
    gap: px(12.),
    line_gap: px(6.),
};
pub(crate) const NO_DESCRIPTION: &str = "No description";

/// The selectors of a card kind's actions under its details.
struct CardActions {
    edit: &'static str,
    duplicate: &'static str,
    delete: &'static str,
}

/// The rendered markdown of the selected object, parsed when the selection changes and prepared
/// as a chat message is, so that a tag shown as written wraps in the narrow panel.
#[derive(Default)]
pub(crate) struct DetailText {
    pub(crate) about: Option<Entity<TextViewState>>,
    pub(crate) first_message: Option<Entity<TextViewState>>,
}

impl DetailText {
    pub(crate) fn of<V: 'static, Id>(
        entry: Option<&LibraryEntry<Id>>,
        cx: &mut Context<V>,
    ) -> Self {
        let Some(entry) = entry else {
            return Self::default();
        };
        let about = written(entry.about.as_deref()).map(str::to_owned);
        let first_message = written(entry.first_message.as_deref()).map(str::to_owned);
        let mut markdown =
            |text: String| cx.new(|cx| TextViewState::markdown(&prepare(&text).markdown, cx));
        Self {
            about: about.map(&mut markdown),
            first_message: first_message.map(&mut markdown),
        }
    }
}

pub(crate) fn written(text: Option<&str>) -> Option<&str> {
    text.filter(|text| !text.trim().is_empty())
}

/// Names `element` so headless tests can find it.
pub(super) fn marked(selector: &'static str, element: impl IntoElement) -> Div {
    div()
        .debug_selector(move || selector.to_owned())
        .child(element)
}

impl Library {
    /// The About text the detail panel shows for the selected object, as written.
    pub fn about(&self) -> Option<String> {
        self.selected().map(|entry| {
            written(entry.about.as_deref())
                .unwrap_or(NO_DESCRIPTION)
                .to_owned()
        })
    }

    /// The Copy over the code blocks of the detail panel.
    pub(super) fn code_copy(&self, cx: &Context<Self>) -> CodeCopy {
        CodeCopy::new(
            self.code_copied.as_ref(),
            |library| &mut library.code_copied,
            cx,
        )
    }

    /// The way out of the details shown as a view of their own.
    pub(super) fn detail_back(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        // The row keeps the button at its own width in a panel that stretches what it stacks.
        h_flex().child(marked(
            BACK_SELECTOR,
            Button::new("library-back")
                .ghost()
                .label("Back")
                .track_focus(&self.back_focus)
                .on_click(cx.listener(|library, _, window, cx| {
                    library.close_detail_view(window, cx);
                })),
        ))
    }

    /// What the panel holds for the card at the cursor: its details, and below a character's or
    /// persona's its actions. `None` without a card there. In the narrow layout, a view of its
    /// own, the details start with Back.
    pub(super) fn card_detail(
        &self,
        layout: Layout,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<Vec<AnyElement>> {
        let entry = self.selected()?;
        let mut contents = Vec::new();
        if layout == Layout::Narrow {
            contents.push(self.detail_back(cx).into_any_element());
        }
        contents.push(self.card_identity(entry, cx).into_any_element());
        if let Some(error) = self.picture_error() {
            contents.push(
                div()
                    .id("library-picture-error")
                    .debug_selector(|| PICTURE_ERROR_SELECTOR.to_owned())
                    .role(Role::Alert)
                    .w_full()
                    .text_size(SUPPORTING_SIZE)
                    .text_color(cx.theme().danger)
                    .child(error.to_owned())
                    .into_any_element(),
            );
        }
        let code_copy = self.code_copy(cx);
        contents.push(section_label("ABOUT", cx).into_any_element());
        contents.push(
            detail_panel::body_text(
                self.detail_text.about.as_ref(),
                NO_DESCRIPTION,
                &code_copy,
                window,
                cx,
            )
            .into_any_element(),
        );
        if let Some(message) = &self.detail_text.first_message {
            contents.push(section_label("FIRST MESSAGE", cx).into_any_element());
            contents.push(
                detail_panel::markdown_text(message, &code_copy, window, cx)
                    .debug_selector(|| FIRST_MESSAGE_SELECTOR.to_owned())
                    .text_color(cx.theme().muted_foreground)
                    .into_any_element(),
            );
        }
        // Without its own id every object would share one scroll position.
        let id = format!(
            "library-detail-scroll-{}-{}",
            self.kind.key(),
            entry.id.uuid()
        );
        let details = detail_panel::scrolled(SharedString::from(id), contents).into_any_element();
        let actions = match self.kind {
            Kind::Character => Some(CardActions {
                edit: CHARACTER_EDIT_SELECTOR,
                duplicate: CHARACTER_DUPLICATE_SELECTOR,
                delete: CHARACTER_DELETE_SELECTOR,
            }),
            Kind::Persona => Some(CardActions {
                edit: PERSONA_EDIT_SELECTOR,
                duplicate: PERSONA_DUPLICATE_SELECTOR,
                delete: PERSONA_DELETE_SELECTOR,
            }),
            _ => None,
        };
        Some(match actions {
            Some(actions) => {
                vec![details, self.card_actions(actions, cx).into_any_element()]
            }
            None => vec![details],
        })
    }

    /// The actions under a character's or a persona's details, named by `actions`: Edit… and
    /// Duplicate, and Delete held apart from them.
    fn card_actions(&self, actions: CardActions, cx: &Context<Self>) -> Div {
        let edit = labelled_button(actions.edit, Some(IconName::Pencil), "Edit\u{2026}", None)
            .secondary()
            .on_click(cx.listener(|library, _, _, cx| library.edit_card_at_cursor(cx)));
        let duplicate = labelled_button(actions.duplicate, Some(IconName::Copy), "Duplicate", None)
            .secondary()
            .on_click(cx.listener(|library, _, _, cx| library.duplicate_card_at_cursor(cx)));
        let delete = labelled_button(actions.delete, Some(IconName::Trash), "Delete", None)
            .ghost()
            .on_click(cx.listener(|library, _, _, cx| library.delete_card_at_cursor(cx)));
        detail_panel::footer()
            .child(marked(actions.edit, edit))
            .child(marked(actions.duplicate, duplicate))
            .child(h_flex().flex_1())
            .child(marked(actions.delete, delete))
    }

    fn card_identity(&self, entry: &LibraryEntry<PortraitId>, cx: &Context<Self>) -> Div {
        let picture = self.picture(&entry.id).cloned();
        let chats = div()
            .text_size(SECONDARY_SIZE)
            .text_color(cx.theme().muted_foreground)
            .child(chat_count_label(entry.chat_count));
        let theme = cx.theme();
        // The panel is filled with the secondary button's own colour in the dark theme, so the
        // button takes the window's background, which stands apart from the panel in both.
        let fill = ButtonCustomVariant::new(cx)
            .color(theme.background)
            .foreground(theme.foreground)
            .hover(theme.secondary_hover)
            .active(theme.secondary_active);
        let change_picture = h_flex().child(marked(
            CHANGE_PICTURE_SELECTOR,
            labelled_button(
                "library-change-picture",
                Some(IconName::Image),
                "Change picture",
                None,
            )
            .custom(fill)
            .bg(theme.background)
            .border_1()
            .border_color(theme.input)
            .disabled(self.changing_picture)
            .on_click(cx.listener(|library, _, _, cx| library.change_picture(cx))),
        ));
        detail_panel::identity(
            IDENTITY,
            &entry.name,
            picture,
            vec![chats.into_any_element(), change_picture.into_any_element()],
        )
        .items_start()
    }
}
