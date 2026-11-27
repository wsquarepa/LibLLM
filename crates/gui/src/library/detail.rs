//! The selected object's details: portrait, name, chat count, About and first message.

use adamantine_app::characters::LibraryEntry;
use gpui::{
    AppContext as _, Context, Entity, Pixels, Role, SharedString, Window, div, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::text::{TextView, TextViewState};
use gpui_component::{ActiveTheme as _, Disableable as _, StyledExt as _, v_flex};

use super::{
    BACK_SELECTOR, CHANGE_PICTURE_SELECTOR, DETAIL_SELECTOR, FIRST_MESSAGE_SELECTOR, Library,
    PICTURE_ERROR_SELECTOR, chat_count_label,
};
use crate::links::open_link;
use crate::portrait::portrait;
use crate::theme;

const PORTRAIT_WIDTH: Pixels = px(128.);
const NO_DESCRIPTION: &str = "No description";

/// The rendered markdown of the selected object, parsed when the selection changes.
#[derive(Default)]
pub(super) struct DetailText {
    about: Option<Entity<TextViewState>>,
    first_message: Option<Entity<TextViewState>>,
}

impl DetailText {
    pub(super) fn of(entry: Option<&LibraryEntry>, cx: &mut Context<Library>) -> Self {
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

fn written(text: Option<&str>) -> Option<&str> {
    text.filter(|text| !text.trim().is_empty())
}

/// Markdown from an imported card, so its links are opened only as the chat opens them.
fn markdown(state: &Entity<TextViewState>, window: &Window, cx: &Context<Library>) -> TextView {
    TextView::new(state)
        .map(|text| theme::focus_ring(text, state.read(cx).focus_handle().is_focused(window), cx))
        .on_link_click(open_link)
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

    /// The detail panel, empty without a selection. As a view of its own it starts with Back.
    pub(super) fn detail(
        &self,
        own_view: bool,
        window: &Window,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let panel = v_flex().size_full().track_focus(&self.detail_focus);
        let Some(entry) = self.selected() else {
            return panel;
        };
        let picture = self.picture(self.kind, &entry.slug).cloned();
        let heading = |text: &'static str| div().font_semibold().child(text);
        panel.child(
            div()
                .debug_selector(|| DETAIL_SELECTOR.to_owned())
                .size_full()
                .child(
                    v_flex()
                        .items_start()
                        .gap_2()
                        .when(own_view, |detail| {
                            detail.child(
                                div().debug_selector(|| BACK_SELECTOR.to_owned()).child(
                                    Button::new("library-back")
                                        .ghost()
                                        .label("Back")
                                        .track_focus(&self.back_focus)
                                        .on_click(cx.listener(|library, _, window, cx| {
                                            library.close_detail_view(window, cx);
                                        })),
                                ),
                            )
                        })
                        .child(portrait(&entry.name, picture, PORTRAIT_WIDTH))
                        .child(
                            div()
                                .debug_selector(|| CHANGE_PICTURE_SELECTOR.to_owned())
                                .child(
                                    Button::new("library-change-picture")
                                        .outline()
                                        .label("Change picture")
                                        .disabled(self.changing_picture)
                                        .on_click(cx.listener(|library, _, _, cx| {
                                            library.change_picture(cx);
                                        })),
                                ),
                        )
                        .when_some(self.picture_error(), |detail, error| {
                            detail.child(
                                div()
                                    .id("library-picture-error")
                                    .debug_selector(|| PICTURE_ERROR_SELECTOR.to_owned())
                                    .role(Role::Alert)
                                    .w_full()
                                    .text_sm()
                                    .text_color(cx.theme().danger)
                                    .child(error.to_owned()),
                            )
                        })
                        .child(div().text_lg().font_semibold().child(entry.name.clone()))
                        .child(
                            div()
                                .text_color(cx.theme().muted_foreground)
                                .child(chat_count_label(entry.chat_count)),
                        )
                        .child(heading("About"))
                        .map(|detail| match &self.detail_text.about {
                            Some(about) => {
                                detail.child(div().w_full().child(markdown(about, window, cx)))
                            }
                            None => detail.child(NO_DESCRIPTION),
                        })
                        .when_some(
                            self.detail_text.first_message.as_ref(),
                            |detail, message| {
                                detail.child(heading("First message")).child(
                                    div()
                                        .debug_selector(|| FIRST_MESSAGE_SELECTOR.to_owned())
                                        .w_full()
                                        .child(markdown(message, window, cx)),
                                )
                            },
                        ),
                )
                .overflow_y_scrollbar()
                // Without its own id every object would share one scroll position.
                .id(SharedString::from(format!(
                    "library-detail-scroll-{}-{}",
                    self.kind.key(),
                    entry.slug
                ))),
        )
    }
}
