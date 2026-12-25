//! The detail panel beside a card grid: the object at the cursor with its picture, chat count,
//! Change picture, About and first message.

use adamantine_app::characters::LibraryEntry;
use adamantine_app::message_header::role_name;
use adamantine_app::prompt::RoleNames;
use adamantine_core::session::Role;
use gpui::{
    AnyElement, AppContext as _, ClickEvent, Context, Div, Entity, Window, div, prelude::*, px,
};
use gpui_component::text::TextViewState;
use gpui_component::{ActiveTheme as _, Disableable as _, h_flex};
use gpui_kit_assets::IconName;

use super::{
    CHANGE_PICTURE_SELECTOR, CardKind, FIRST_MESSAGE_SELECTOR, Library, PICTURE_ERROR_SELECTOR,
    usage_label,
};
use crate::detail_panel::{self, CodeCopy, IdentityShape, section_label};
use crate::dialog_controls::labelled_button;
use crate::feedback_line::{Tone, beside, feedback_line};
use crate::markdown::prepare;
use crate::portrait::{Face, PortraitId};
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
            Self::Character => "About",
            Self::Persona => "Description",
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
            contents.push(section_label("First message", cx).into_any_element());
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
            .child(usage_label(entry.chat_count as usize));
        let change_picture = labelled_button(
            CHANGE_PICTURE_SELECTOR,
            Some(IconName::Image),
            "Change picture\u{2026}",
            None,
        );
        let change_picture = h_flex().child(
            detail_panel::button_look(change_picture, cx)
                .disabled(self.changing_picture)
                // The second click of a double click on a card can land here.
                .on_click(cx.listener(|library, click: &ClickEvent, _, cx| {
                    if click.click_count() <= 1 {
                        library.change_picture(cx);
                    }
                })),
        );
        detail_panel::identity(
            IDENTITY,
            &entry.name,
            Face::Of(picture),
            vec![chats.into_any_element(), change_picture.into_any_element()],
            cx,
        )
        .items_start()
    }
}
