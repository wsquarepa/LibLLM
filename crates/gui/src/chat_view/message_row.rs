//! Stored message rows and the streaming reply in the chat pane.

use adamantine_core::session::Role;
use gpui::{
    App, Context, Div, ElementId, Entity, InteractiveElement as _, IntoElement as _, MouseButton,
    MouseDownEvent, ParentElement as _, Pixels, StatefulInteractiveElement as _, Styled as _,
    Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::collapsible::Collapsible;
use gpui_component::input::Textarea;
use gpui_component::text::{TextView, TextViewState};
use gpui_component::{
    ActiveTheme as _, Selectable as _, Sizable as _, StyledExt as _, h_flex, v_flex,
};

use super::{
    ChatMessage, ChatView, DRAFT_BODY_SELECTOR, DRAFT_REASONING_BODY_SELECTOR,
    DRAFT_REASONING_TOGGLE_SELECTOR, DRAFT_SELECTOR, EDIT_SAVE_SELECTOR, EDITOR_SELECTOR,
    MessageHeader, author_selector, body_selector, header_portrait_selector, message_selector,
    raw_selector, reasoning_body_selector, reasoning_toggle_selector, thought_label,
    timestamp_selector,
};
use crate::links::open_link;
use crate::portrait::portrait;
use crate::theme;

const HEADER_PORTRAIT_WIDTH: Pixels = px(28.);

fn role_label(role: Role) -> &'static str {
    match role {
        Role::User => "User",
        Role::Assistant => "Assistant",
        Role::System => "System",
        Role::Summary => "Summary",
    }
}

/// Holds a text field of a row, where a right-click belongs to the text and opens no row menu.
fn text_field_area() -> Div {
    div().on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
}

/// The portrait, then the name with the timestamp beside it. The user's own header is the mirror
/// image, ending at the right.
fn header_line(index: usize, role: Role, header: MessageHeader, cx: &App) -> Div {
    let MessageHeader {
        name,
        sent_at,
        picture,
    } = header;
    h_flex()
        .gap_2()
        .when(role == Role::User, |line| line.flex_row_reverse())
        .child(
            div()
                .flex_shrink_0()
                .debug_selector(|| header_portrait_selector(index))
                .child(portrait(&name, picture, HEADER_PORTRAIT_WIDTH)),
        )
        .child(
            div()
                .min_w_0()
                .debug_selector(|| author_selector(index))
                .text_sm()
                .font_semibold()
                .child(name),
        )
        .when_some(sent_at, |line, sent_at| {
            line.child(
                div()
                    .flex_shrink_0()
                    .debug_selector(|| timestamp_selector(index))
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(sent_at),
            )
        })
}

impl ChatView {
    fn row_label(role: Role, header: &MessageHeader) -> String {
        format!("{} message by {}", role_label(role), header.name)
    }

    /// What every message row is, stored or still streaming: an article under its header that
    /// takes the keyboard focus and notices the pointer. A reply has the same element id in both
    /// states, so a button focused while it streams stays focused once it is stored.
    fn row_frame(
        &self,
        index: usize,
        role: Role,
        selector: String,
        cx: &Context<Self>,
    ) -> gpui::Stateful<Div> {
        let header = self.message_header(index, cx);
        v_flex()
            .id(("chat-message", index))
            .flex_shrink_0()
            .role(gpui::Role::Article)
            .when_some(header.as_ref(), |row, header| {
                row.aria_label(Self::row_label(role, header))
            })
            .track_focus(&self.message_focus[index])
            .map(|element| theme::focus_ring(element, false, cx))
            .focus(|style| theme::focus_ring(style, true, cx))
            .rounded(cx.theme().radius)
            .p_1()
            .gap_1()
            .on_hover(cx.listener(move |view, hovered: &bool, _, cx| {
                view.hover_row(index, *hovered, cx);
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |view, event: &MouseDownEvent, window, cx| {
                    // Stopping here also keeps the row's own mouse-down focus from taking the
                    // focus back from the menu, so the row is focused first, by hand.
                    cx.stop_propagation();
                    // A right-click can reach the previous frame's listeners after a session
                    // switch cleared the rows, so a row that is gone is ignored.
                    let Some(focus) = view.message_focus.get(index) else {
                        return;
                    };
                    window.focus(focus, cx);
                    view.open_message_menu(index, event.position, window, cx);
                }),
            )
            .debug_selector(move || selector)
            .when_some(header, |row, header| {
                row.child(header_line(index, role, header, cx))
            })
    }

    pub(super) fn stored_row(
        &self,
        index: usize,
        message: &ChatMessage,
        body_state: &Entity<TextViewState>,
        window: &Window,
        cx: &Context<Self>,
    ) -> gpui::Stateful<Div> {
        let reasoning_open = self.is_reasoning_open(index);
        let editing_here = self
            .editing
            .as_ref()
            .filter(|editing| message.node_id == Some(editing.node_id));
        let body = match editing_here {
            Some(editing) => text_field_area()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .debug_selector(|| EDITOR_SELECTOR.to_owned())
                        .child(Textarea::new(&editing.state).aria_label("Edit message")),
                )
                .child(
                    div()
                        .debug_selector(|| EDIT_SAVE_SELECTOR.to_owned())
                        .child(
                            Button::new(("chat-edit-save", index))
                                .label("Save")
                                .xsmall()
                                .on_click(cx.listener(|view, _, window, cx| {
                                    view.commit_edit(window, cx);
                                })),
                        ),
                )
                .into_any_element(),
            None => match self.raw_state(index) {
                Some(raw) => text_field_area()
                    .debug_selector(|| raw_selector(index))
                    .font_family(cx.theme().mono_font_family.clone())
                    .child(
                        Textarea::new(raw)
                            .aria_label("Stored message text")
                            .readonly(true),
                    )
                    .into_any_element(),
                None => div()
                    .debug_selector(|| body_selector(index))
                    .child(
                        TextView::new(body_state)
                            .map(|text| {
                                theme::focus_ring(
                                    text,
                                    body_state.read(cx).focus_handle().is_focused(window),
                                    cx,
                                )
                            })
                            .on_link_click(open_link),
                    )
                    .into_any_element(),
            },
        };
        let row = self
            .row_frame(index, message.role, message_selector(index), cx)
            .when_some(message.reasoning.clone(), |row, reasoning| {
                row.child(Self::reasoning_section(
                    ("chat-reasoning", index),
                    self.reasoning_label(index).unwrap_or_default(),
                    reasoning,
                    reasoning_open,
                    (
                        reasoning_toggle_selector(index),
                        reasoning_body_selector(index),
                    ),
                    move |view, _, cx| view.toggle_reasoning(index, cx),
                    cx,
                ))
            })
            .child(body)
            .child(
                self.action_row(index, window, cx)
                    .when(message.role == Role::User, |actions| actions.justify_end()),
            );
        self.with_message_keys(row, index, window, cx)
    }

    /// The collapsible reasoning section, a toggle reading `label` that shows `text` while
    /// `open`. `toggle` runs when the label is clicked.
    fn reasoning_section(
        id: impl Into<ElementId>,
        label: String,
        text: String,
        open: bool,
        selectors: (String, String),
        toggle: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &Context<Self>,
    ) -> Collapsible {
        let (toggle_selector, body_selector) = selectors;
        Collapsible::new()
            .open(open)
            .child(
                div().debug_selector(|| toggle_selector).child(
                    Button::new(id)
                        .label(label)
                        .ghost()
                        .xsmall()
                        .selected(open)
                        .on_click(cx.listener(move |view, _, window, cx| toggle(view, window, cx))),
                ),
            )
            .content(
                div()
                    .debug_selector(|| body_selector)
                    .ml_2()
                    .pl_3()
                    .border_l_1()
                    .border_color(cx.theme().border)
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(text),
            )
    }

    pub(super) fn streaming_row(&self, window: &Window, cx: &Context<Self>) -> gpui::Stateful<Div> {
        let index = self.messages().len();
        let reasoning = self
            .draft_shown
            .as_ref()
            .and_then(|draft| draft.reasoning.clone());
        let reasoning = reasoning.map(|reasoning| {
            Self::reasoning_section(
                ("chat-reasoning", index),
                thought_label(None),
                reasoning,
                self.is_draft_reasoning_open(),
                (
                    DRAFT_REASONING_TOGGLE_SELECTOR.to_owned(),
                    DRAFT_REASONING_BODY_SELECTOR.to_owned(),
                ),
                |view, _, cx| view.toggle_draft_reasoning(cx),
                cx,
            )
        });
        let row = self
            .row_frame(index, Role::Assistant, DRAFT_SELECTOR.to_owned(), cx)
            .when_some(reasoning, |row, reasoning| row.child(reasoning))
            .child(
                div()
                    .debug_selector(|| DRAFT_BODY_SELECTOR.to_owned())
                    .child(
                        TextView::new(&self.draft_body)
                            .map(|text| {
                                theme::focus_ring(
                                    text,
                                    self.draft_body.read(cx).focus_handle().is_focused(window),
                                    cx,
                                )
                            })
                            .on_link_click(open_link),
                    ),
            )
            .child(self.action_row(index, window, cx));
        self.with_message_keys(row, index, window, cx)
    }
}
