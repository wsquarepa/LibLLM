//! Stored message rows and the streaming reply in the chat pane.

use adamantine_app::branches::Direction;
use adamantine_core::session::Role;
use gpui::{
    Context, Div, ElementId, Entity, InteractiveElement as _, IntoElement as _, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::collapsible::Collapsible;
use gpui_component::input::Textarea;
use gpui_component::text::{TextView, TextViewState};
use gpui_component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _, StyledExt as _, h_flex,
    v_flex,
};

use super::{
    ChatMessage, ChatView, DRAFT_BODY_SELECTOR, DRAFT_REASONING_BODY_SELECTOR,
    DRAFT_REASONING_TOGGLE_SELECTOR, DRAFT_SELECTOR, EDIT_SAVE_SELECTOR, EDITOR_SELECTOR,
    body_selector, branch_indicator_selector, copy_selector, edit_selector, message_selector,
    next_selector, previous_selector, raw_selector, raw_toggle_selector, reasoning_body_selector,
    reasoning_toggle_selector, retry_row_selector, thought_label,
};
use crate::links::open_link;
use crate::theme;

fn role_label(role: Role) -> &'static str {
    match role {
        Role::User => "User",
        Role::Assistant => "Assistant",
        Role::System => "System",
        Role::Summary => "Summary",
    }
}

impl ChatView {
    fn message_label(&self, role: Role) -> String {
        let author = self
            .shown
            .as_ref()
            .and_then(|shown| shown.names.as_ref())
            .map(|names| match role {
                Role::User => names.fill("{{user}}"),
                Role::Assistant => names.fill("{{char}}"),
                Role::System | Role::Summary => role_label(role).to_owned(),
            })
            .unwrap_or_else(|| role_label(role).to_owned());
        format!("{} message by {author}", role_label(role))
    }

    pub(super) fn stored_row(
        &self,
        index: usize,
        message: &ChatMessage,
        body_state: &Entity<TextViewState>,
        window: &Window,
        cx: &Context<Self>,
    ) -> gpui::Stateful<Div> {
        let idle = self.generation.is_none();
        let connected = self.context.is_some();
        let stored = message.node_id.is_some();
        let raw_shown = self.raw_state(index).is_some();
        let reasoning_open = self.is_reasoning_open(index);
        let editing_here = self
            .editing
            .as_ref()
            .filter(|editing| message.node_id == Some(editing.node_id));
        let body = match editing_here {
            Some(editing) => v_flex()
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
                Some(raw) => div()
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
        let focus_next =
            self.branch_target == Some(index) && message.sibling_index + 1 < message.sibling_count;
        let focus_previous = self.branch_target == Some(index) && !focus_next;
        let branch = message.branch_label().map(|label| {
            h_flex()
                .gap_1()
                .items_center()
                .child(
                    div().debug_selector(|| previous_selector(index)).child(
                        Button::new(("chat-previous", index))
                            .label("<")
                            .ghost()
                            .xsmall()
                            .when(focus_previous, |button| {
                                button.track_focus(&self.branch_focus)
                            })
                            .accessibility_label("Previous branch")
                            .tooltip("Previous branch")
                            .disabled(!idle || message.sibling_index == 0)
                            .on_click(cx.listener(move |view, _, _, cx| {
                                view.switch_branch(index, Direction::Previous, cx);
                            })),
                    ),
                )
                .child(
                    div()
                        .debug_selector(|| branch_indicator_selector(index))
                        .text_xs()
                        .child(label),
                )
                .child(
                    div().debug_selector(|| next_selector(index)).child(
                        Button::new(("chat-next", index))
                            .label(">")
                            .ghost()
                            .xsmall()
                            .when(focus_next, |button| button.track_focus(&self.branch_focus))
                            .accessibility_label("Next branch")
                            .tooltip("Next branch")
                            .disabled(!idle || message.sibling_index + 1 >= message.sibling_count)
                            .on_click(cx.listener(move |view, _, _, cx| {
                                view.switch_branch(index, Direction::Next, cx);
                            })),
                    ),
                )
        });
        let actions = h_flex()
            .gap_1()
            .when(message.role == Role::Assistant, |actions| {
                actions.child(
                    div().debug_selector(|| retry_row_selector(index)).child(
                        Button::new(("chat-row-retry", index))
                            .label("Retry")
                            .ghost()
                            .xsmall()
                            .disabled(!connected)
                            .on_click(cx.listener(move |view, _, window, cx| {
                                view.retry_message(index, window, cx);
                            })),
                    ),
                )
            })
            .child(
                div().debug_selector(|| edit_selector(index)).child(
                    Button::new(("chat-row-edit", index))
                        .label("Edit")
                        .ghost()
                        .xsmall()
                        .disabled(!connected)
                        .on_click(cx.listener(move |view, _, window, cx| {
                            view.open_editor(index, window, cx);
                        })),
                ),
            )
            .child(
                div().debug_selector(|| raw_toggle_selector(index)).child(
                    Button::new(("chat-row-raw", index))
                        .label("Raw")
                        .ghost()
                        .xsmall()
                        .selected(raw_shown)
                        .on_click(cx.listener(move |view, _, window, cx| {
                            view.toggle_raw(index, window, cx);
                        })),
                ),
            )
            .child(
                div().debug_selector(|| copy_selector(index)).child(
                    Button::new(("chat-row-copy", index))
                        .label("Copy")
                        .ghost()
                        .xsmall()
                        .on_click(cx.listener(move |view, _, _, cx| view.copy_message(index, cx))),
                ),
            );
        let row = v_flex()
            .id(("chat-message", index))
            .flex_shrink_0()
            .role(gpui::Role::Article)
            .aria_label(self.message_label(message.role))
            .track_focus(&self.message_focus[index])
            .map(|element| theme::focus_ring(element, false, cx))
            .focus(|style| theme::focus_ring(style, true, cx))
            .rounded(cx.theme().radius)
            .p_1()
            .debug_selector(|| message_selector(index))
            .gap_1()
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .text_color(cx.theme().muted_foreground)
                            .child(role_label(message.role)),
                    )
                    .when_some(branch, |header, branch| header.child(branch))
                    .child(div().flex_1())
                    .when(stored, |header| header.child(actions)),
            )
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
            .child(body);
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
        let reasoning = self
            .draft_shown
            .as_ref()
            .and_then(|draft| draft.reasoning.clone());
        let reasoning = reasoning.map(|reasoning| {
            Self::reasoning_section(
                "chat-draft-reasoning",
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
        v_flex()
            .id("streaming-message")
            .flex_shrink_0()
            .role(gpui::Role::Article)
            .aria_label(self.message_label(Role::Assistant))
            .debug_selector(|| DRAFT_SELECTOR.to_owned())
            .gap_1()
            .child(
                div()
                    .text_xs()
                    .font_semibold()
                    .text_color(cx.theme().muted_foreground)
                    .child(role_label(Role::Assistant)),
            )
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
    }
}
