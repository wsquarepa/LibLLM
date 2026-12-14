//! The detail panel beside a card grid: the object at the cursor with its picture, chat count,
//! Change picture, About and first message.

use adamantine_app::characters::LibraryEntry;
use adamantine_app::message_header::role_name;
use adamantine_app::prompt::RoleNames;
use adamantine_core::session::Role;
use gpui::{AnyElement, AppContext as _, Context, Div, Entity, Window, div, prelude::*, px};
use gpui_component::button::{Button, ButtonCustomVariant, ButtonVariants as _};
use gpui_component::text::TextViewState;
use gpui_component::{ActiveTheme as _, Disableable as _, h_flex};
use gpui_kit_assets::IconName;

use super::{
    BACK_SELECTOR, CHANGE_PICTURE_SELECTOR, CardKind, FIRST_MESSAGE_SELECTOR, Library,
    PICTURE_ERROR_SELECTOR, chat_count_label,
};
use crate::detail_panel::{self, CodeCopy, IdentityShape, section_label};
use crate::dialog_controls::labelled_button;
use crate::feedback_line::{Tone, beside, feedback_line};
use crate::markdown::prepare;
use crate::portrait::PortraitId;
use crate::theme::type_scale::SECONDARY_SIZE;

const IDENTITY: IdentityShape = IdentityShape {
    picture_width: px(80.),
    picture_radius: px(13.),
    gap: px(12.),
    line_gap: px(6.),
};

impl CardKind {
    /// The heading over the text the detail panel shows of a card, as the card's editor names it.
    pub(crate) fn text_heading(self) -> &'static str {
        match self {
            Self::Character => "ABOUT",
            Self::Persona => "DESCRIPTION",
        }
    }

    /// What stands under [`Self::text_heading`] for a card without that text.
    pub(crate) fn no_text(self) -> &'static str {
        match self {
            Self::Character => "No About text",
            Self::Persona => "No description",
        }
    }

    /// The names that fill `{{char}}` and `{{user}}` in the texts of the card named `name`, as in a
    /// session with it and nobody else.
    fn names(self, name: &str) -> RoleNames {
        match self {
            Self::Character => RoleNames::new(name, role_name(Role::User)),
            Self::Persona => RoleNames::without_character(name),
        }
    }
}

/// The rendered markdown of the selected card, parsed when the selection changes and prepared as a
/// chat message is, names filled in, so that a tag shown as written wraps in the narrow panel.
#[derive(Default)]
pub(crate) struct DetailText {
    pub(crate) about: Option<Entity<TextViewState>>,
    pub(crate) first_message: Option<Entity<TextViewState>>,
}

impl DetailText {
    pub(crate) fn of<V: 'static, Id>(
        card: Option<(CardKind, &LibraryEntry<Id>)>,
        cx: &mut Context<V>,
    ) -> Self {
        let Some((kind, entry)) = card else {
            return Self::default();
        };
        let names = kind.names(&entry.name);
        let mut markdown = |text: &str| {
            let markdown = prepare(&names.fill(text)).markdown;
            cx.new(|cx| TextViewState::markdown(&markdown, cx))
        };
        Self {
            about: written(entry.about.as_deref()).map(&mut markdown),
            first_message: written(entry.first_message.as_deref()).map(&mut markdown),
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
        let (kind, entry) = self.described()?;
        let about = written(entry.about.as_deref()).unwrap_or(kind.no_text());
        Some(about.to_owned())
    }

    /// The card at the cursor, with its kind.
    pub(super) fn described(&self) -> Option<(CardKind, &LibraryEntry<PortraitId>)> {
        self.browser.kind.cards().zip(self.selected())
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

    /// The details of the card at the cursor, `entry` of `kind`.
    pub(super) fn card_details(
        &self,
        kind: CardKind,
        entry: &LibraryEntry<PortraitId>,
        window: &Window,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let mut contents = Vec::new();
        contents.push(self.card_identity(entry, cx).into_any_element());
        let code_copy = self.code_copy(cx);
        let picture_error = self.picture_error().map(|error| {
            feedback_line(
                PICTURE_ERROR_SELECTOR,
                "Change picture",
                error.to_owned(),
                Tone::Failed,
            )
        });
        contents
            .push(beside(section_label(kind.text_heading(), cx), picture_error).into_any_element());
        contents.push(
            detail_panel::body_text(
                self.detail_text.about.as_ref(),
                kind.no_text(),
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
        contents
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
        let change_picture = h_flex().child(
            labelled_button(
                CHANGE_PICTURE_SELECTOR,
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
        );
        detail_panel::identity(
            IDENTITY,
            &entry.name,
            picture,
            vec![chats.into_any_element(), change_picture.into_any_element()],
        )
        .items_start()
    }
}
