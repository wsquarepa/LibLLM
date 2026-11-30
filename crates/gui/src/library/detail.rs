//! The detail panel beside a card grid: the object at the cursor with its picture, chat count,
//! About, first message and actions.

use adamantine_app::characters::LibraryEntry;
use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, Hsla, Pixels, Role, SharedString,
    Window, div, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::text::TextViewState;
use gpui_component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _, h_flex};
use gpui_kit_assets::IconName;

use super::{
    BACK_SELECTOR, CARD_DELETE_SELECTOR, CARD_DUPLICATE_SELECTOR, CARD_EDIT_SELECTOR,
    CHANGE_PICTURE_SELECTOR, FIRST_MESSAGE_SELECTOR, Library, PICTURE_ERROR_SELECTOR,
    chat_count_label,
};
use crate::detail_panel::{self, IdentityShape, section_label};
use crate::dialog_controls::{CONTROL_SIZE, labelled_button};
use crate::theme::type_scale::{SECONDARY_SIZE, SUPPORTING_SIZE};

const IDENTITY: IdentityShape = IdentityShape {
    picture_width: px(80.),
    picture_radius: px(13.),
    gap: px(12.),
    line_gap: px(6.),
};
const ACTION_ICON_SIZE: Pixels = px(16.);
pub(crate) const NO_DESCRIPTION: &str = "No description";
// The Library has no editor for Characters or Personas yet, so their actions are drawn switched
// off. Give them behaviour here once it has one.
const EDIT_UNAVAILABLE: &str = "Editing here is not available yet";
const DUPLICATE_UNAVAILABLE: &str = "Duplicating here is not available yet";
const DELETE_UNAVAILABLE: &str = "Deleting here is not available yet";

/// The rendered markdown of the selected object, parsed when the selection changes.
#[derive(Default)]
pub(crate) struct DetailText {
    pub(crate) about: Option<Entity<TextViewState>>,
    pub(crate) first_message: Option<Entity<TextViewState>>,
}

impl DetailText {
    pub(crate) fn of<V: 'static>(entry: Option<&LibraryEntry>, cx: &mut Context<V>) -> Self {
        let Some(entry) = entry else {
            return Self::default();
        };
        let about = written(entry.about.as_deref()).map(str::to_owned);
        let first_message = written(entry.first_message.as_deref()).map(str::to_owned);
        let mut markdown = |text: String| cx.new(|cx| TextViewState::markdown(&text, cx));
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

pub(super) fn edit_button(id: &'static str) -> Button {
    labelled_button(id, Some(IconName::Pencil), "Edit\u{2026}", None).secondary()
}

/// A square button named `name` that holds only `icon`, drawn in `color`. Without a colour the
/// icon takes the button's, which is how a switched-off button looks switched off.
fn icon_button(
    id: &'static str,
    icon: IconName,
    color: Option<Hsla>,
    name: &'static str,
) -> Button {
    Button::new(id)
        .size(CONTROL_SIZE)
        .p_0()
        // A child rather than `icon`, which resizes the icon to the button.
        .child(
            Icon::new(icon)
                .with_size(ACTION_ICON_SIZE)
                .when_some(color, |icon, color| icon.text_color(color)),
        )
        .accessibility_label(name)
}

pub(super) fn duplicate_button(id: &'static str, enabled: bool, cx: &App) -> Button {
    let color = enabled.then(|| cx.theme().muted_foreground);
    icon_button(id, IconName::Copy, color, "Duplicate")
        .secondary()
        .disabled(!enabled)
}

pub(super) fn delete_button(id: &'static str, enabled: bool, cx: &App) -> Button {
    let color = enabled.then(|| cx.theme().danger);
    icon_button(id, IconName::Trash, color, "Delete")
        .ghost()
        .disabled(!enabled)
}

/// The actions at the bottom of a panel, with Delete held apart from the others.
pub(super) fn actions(edit: Div, duplicate: Div, delete: Div) -> Div {
    detail_panel::footer()
        .child(edit)
        .child(duplicate)
        .child(div().flex_1())
        .child(delete)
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

    /// What the panel holds for the card at the cursor: its details, and below them its
    /// actions. `None` without a card there. As a view of its own the details start with Back.
    pub(super) fn card_detail(
        &self,
        own_view: bool,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<[AnyElement; 2]> {
        let entry = self.selected()?;
        let mut contents = Vec::new();
        if own_view {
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
        contents.push(section_label("ABOUT", cx).into_any_element());
        contents.push(
            detail_panel::body_text(self.detail_text.about.as_ref(), NO_DESCRIPTION, window, cx)
                .into_any_element(),
        );
        if let Some(message) = &self.detail_text.first_message {
            contents.push(section_label("FIRST MESSAGE", cx).into_any_element());
            contents.push(
                detail_panel::markdown_text(message, window, cx)
                    .debug_selector(|| FIRST_MESSAGE_SELECTOR.to_owned())
                    .text_color(cx.theme().muted_foreground)
                    .into_any_element(),
            );
        }
        // Without its own id every object would share one scroll position.
        let id = format!("library-detail-scroll-{}-{}", self.kind.key(), entry.slug);
        Some([
            detail_panel::scrolled(SharedString::from(id), contents).into_any_element(),
            card_actions(cx).into_any_element(),
        ])
    }

    fn card_identity(&self, entry: &LibraryEntry, cx: &Context<Self>) -> Div {
        let picture = self.picture(self.kind, &entry.slug).cloned();
        let chats = div()
            .text_size(SECONDARY_SIZE)
            .text_color(cx.theme().muted_foreground)
            .child(chat_count_label(entry.chat_count));
        let change_picture = h_flex().child(marked(
            CHANGE_PICTURE_SELECTOR,
            labelled_button(
                "library-change-picture",
                Some(IconName::Image),
                "Change picture",
                None,
            )
            .secondary()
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

fn card_actions(cx: &App) -> Div {
    actions(
        marked(
            CARD_EDIT_SELECTOR,
            edit_button(CARD_EDIT_SELECTOR)
                .disabled(true)
                .tooltip(EDIT_UNAVAILABLE),
        ),
        marked(
            CARD_DUPLICATE_SELECTOR,
            duplicate_button(CARD_DUPLICATE_SELECTOR, false, cx).tooltip(DUPLICATE_UNAVAILABLE),
        ),
        marked(
            CARD_DELETE_SELECTOR,
            delete_button(CARD_DELETE_SELECTOR, false, cx).tooltip(DELETE_UNAVAILABLE),
        ),
    )
}
