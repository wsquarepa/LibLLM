//! The form of the selected entry: Title, Keys and Secondary keys, Content with its token count
//! and Expand, the switches, Depth and Order.

use adamantine_core::worldinfo::Entry;
use adamantine_protocol::tokenizer::HeuristicTokenizer;
use gpui::{
    AnyElement, AppContext as _, Context, Role, SharedString, Window, div, prelude::*, relative,
};
use gpui_component::button::Button;
use gpui_component::input::{Input, Textarea, TextareaState};
use gpui_component::switch::Switch;
use gpui_component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};

use super::{
    DraftError, ENTRY_CASE_SELECTOR, ENTRY_CONSTANT_SELECTOR, ENTRY_CONTENT_SELECTOR,
    ENTRY_DEPTH_ERROR_SELECTOR, ENTRY_DEPTH_SELECTOR, ENTRY_ENABLED_SELECTOR,
    ENTRY_EXPAND_SELECTOR, ENTRY_HINT_SELECTOR, ENTRY_ORDER_ERROR_SELECTOR, ENTRY_ORDER_SELECTOR,
    ENTRY_SELECTIVE_SELECTOR, ENTRY_TITLE_SELECTOR, EntryForm, WorldBookEditor, key_selectors,
};
use crate::chip_field::ChipField;
use crate::library::detail::marked;
use crate::library::world_book_draft::never_activates_hint;

/// The rows the content field shows at rest, growing from the first to the last with its text.
pub(super) const COLLAPSED_ROWS: (usize, usize) = (3, 8);
/// The rows it holds to when it fills the editor: the field takes the editor's height and
/// scrolls its text, never growing past the editor however long the text is.
pub(super) const EXPANDED_ROWS: (usize, usize) = (COLLAPSED_ROWS.0, COLLAPSED_ROWS.0);

/// Which of an entry's switches a click flips.
#[derive(Clone, Copy)]
pub(super) enum Flag {
    Enabled,
    Constant,
    Selective,
    CaseSensitive,
}

impl Flag {
    pub(super) fn set(self, entry: &mut Entry, on: bool) {
        match self {
            Self::Enabled => entry.enabled = on,
            Self::Constant => entry.constant = on,
            Self::Selective => entry.selective = on,
            Self::CaseSensitive => entry.case_sensitive = on,
        }
    }

    fn get(self, entry: &Entry) -> bool {
        match self {
            Self::Enabled => entry.enabled,
            Self::Constant => entry.constant,
            Self::Selective => entry.selective,
            Self::CaseSensitive => entry.case_sensitive,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Enabled => "Enabled",
            Self::Constant => "Constant",
            Self::Selective => "Selective",
            Self::CaseSensitive => "Case-sensitive",
        }
    }

    fn selector(self) -> &'static str {
        match self {
            Self::Enabled => ENTRY_ENABLED_SELECTOR,
            Self::Constant => ENTRY_CONSTANT_SELECTOR,
            Self::Selective => ENTRY_SELECTIVE_SELECTOR,
            Self::CaseSensitive => ENTRY_CASE_SELECTOR,
        }
    }
}

/// An estimate of the tokens `text` takes, which is what a live count under a field can afford;
/// the model's own tokenizer is only reachable through the server.
pub(super) fn token_line(text: &str) -> String {
    format!("~{} tokens", HeuristicTokenizer::standard().count(text, 0))
}

impl EntryForm {
    pub(super) fn new(window: &mut Window, cx: &mut Context<WorldBookEditor>) -> Self {
        let (keys, secondary) = key_selectors();
        let (min, max) = COLLAPSED_ROWS;
        Self {
            title: cx.new(|cx| gpui_component::input::InputState::new(window, cx)),
            keys: cx.new(|cx| ChipField::new("Key", "Keys", keys, window, cx)),
            secondary: cx.new(|cx| ChipField::new("Key", "Secondary keys", secondary, window, cx)),
            content: cx.new(|cx| TextareaState::new(window, cx).auto_grow(min, max)),
            depth: cx.new(|cx| gpui_component::input::InputState::new(window, cx)),
            order: cx.new(|cx| gpui_component::input::InputState::new(window, cx)),
            depth_error: None,
            order_error: None,
            focus: cx.focus_handle(),
        }
    }
}

impl WorldBookEditor {
    /// Shows the selected entry's values in the form's inputs.
    pub(super) fn load_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.form.depth_error = None;
        self.form.order_error = None;
        self.expanded = false;
        let Some(entry) = self.selected_data().cloned() else {
            return;
        };
        self.form.title.update(cx, |title, cx| {
            title.set_value(entry.title.clone(), window, cx)
        });
        self.form
            .keys
            .update(cx, |keys, cx| keys.set_chips(&entry.keys, window, cx));
        self.form.secondary.update(cx, |secondary, cx| {
            secondary.set_chips(&entry.secondary_keys, window, cx);
        });
        let (min, max) = COLLAPSED_ROWS;
        self.form.content.update(cx, |content, cx| {
            content.set_auto_grow(min, max, cx);
            content.set_value(entry.content.clone(), window, cx);
        });
        self.form.depth.update(cx, |depth, cx| {
            depth.set_value(entry.depth.to_string(), window, cx)
        });
        self.form.order.update(cx, |order, cx| {
            order.set_value(entry.order.to_string(), window, cx)
        });
    }

    fn labelled(label: &'static str, field: impl IntoElement) -> impl IntoElement {
        v_flex()
            .gap_1()
            .child(div().text_sm().child(label))
            .child(field)
    }

    fn switch(&self, flag: Flag, entry: &Entry, cx: &Context<Self>) -> impl IntoElement {
        marked(
            flag.selector(),
            Switch::new(flag.selector())
                .checked(flag.get(entry))
                .label(flag.label())
                .on_click(cx.listener(move |editor, on: &bool, _, cx| {
                    editor.set_flag(flag, *on, cx);
                })),
        )
    }

    /// The error under a number field, named by `selector`, which also keeps its accessibility
    /// node apart from the other field's.
    fn field_error(
        error: Option<DraftError>,
        selector: &'static str,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        error.map(|error| {
            div()
                .id(selector)
                .debug_selector(|| selector.to_owned())
                .role(Role::Alert)
                .text_sm()
                .text_color(cx.theme().danger)
                .child(error.to_string())
                .into_any_element()
        })
    }

    fn content_field(&self, cx: &Context<Self>) -> impl IntoElement {
        let tokens = token_line(&self.form.content.read(cx).value());
        let label = if self.expanded { "Collapse" } else { "Expand" };
        let filling = self.expanded;
        v_flex()
            .gap_1()
            .when(filling, |field| field.flex_1().min_h_0())
            .child(
                h_flex()
                    .justify_between()
                    .child(div().text_sm().child("Content"))
                    .child(marked(
                        ENTRY_EXPAND_SELECTOR,
                        Button::new(ENTRY_EXPAND_SELECTOR)
                            .small()
                            .label(label)
                            .on_click(cx.listener(|editor, _, window, cx| {
                                editor.toggle_expanded(window, cx);
                            })),
                    )),
            )
            .child(
                div()
                    .debug_selector(|| ENTRY_CONTENT_SELECTOR.to_owned())
                    .when(filling, |slot| slot.flex_1().min_h_0())
                    .child(
                        Textarea::new(&self.form.content)
                            .aria_label("Content")
                            .when(filling, |field| field.h(relative(1.))),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(tokens),
            )
    }

    /// The content field alone, filling the editor.
    pub(super) fn expanded_content(&self, cx: &Context<Self>) -> impl IntoElement {
        v_flex().flex_1().min_h_0().child(self.content_field(cx))
    }

    /// The form of the selected entry, or what stands in its place without one.
    pub(super) fn form_column(&self, cx: &Context<Self>) -> impl IntoElement {
        let column = v_flex()
            .id("world-book-entry-form")
            .track_focus(&self.form.focus)
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_y_scroll()
            .gap_3();
        let Some(entry) = self.selected_data() else {
            return column.children(
                self.form_placeholder()
                    .map(|text| div().text_color(cx.theme().muted_foreground).child(text)),
            );
        };
        let hint = never_activates_hint(entry);
        column
            .child(Self::labelled(
                "Title",
                div()
                    .debug_selector(|| ENTRY_TITLE_SELECTOR.to_owned())
                    .child(Input::new(&self.form.title).aria_label("Title")),
            ))
            .child(self.form.keys.clone())
            .when(entry.selective, |form| {
                form.child(self.form.secondary.clone())
            })
            .child(self.content_field(cx))
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_4()
                    .child(self.switch(Flag::Enabled, entry, cx))
                    .child(self.switch(Flag::Constant, entry, cx))
                    .child(self.switch(Flag::Selective, entry, cx))
                    .child(self.switch(Flag::CaseSensitive, entry, cx)),
            )
            .child(
                h_flex()
                    .gap_4()
                    .child(Self::labelled(
                        "Depth",
                        div()
                            .debug_selector(|| ENTRY_DEPTH_SELECTOR.to_owned())
                            .child(Input::new(&self.form.depth).aria_label("Depth")),
                    ))
                    .child(Self::labelled(
                        "Order",
                        div()
                            .debug_selector(|| ENTRY_ORDER_SELECTOR.to_owned())
                            .child(Input::new(&self.form.order).aria_label("Order")),
                    )),
            )
            .children(Self::field_error(
                self.form.depth_error,
                ENTRY_DEPTH_ERROR_SELECTOR,
                cx,
            ))
            .children(Self::field_error(
                self.form.order_error,
                ENTRY_ORDER_ERROR_SELECTOR,
                cx,
            ))
            .children(hint.map(|hint| {
                div()
                    .id("world-book-entry-hint")
                    .debug_selector(|| ENTRY_HINT_SELECTOR.to_owned())
                    .role(Role::Status)
                    .text_sm()
                    .text_color(cx.theme().warning)
                    .child(SharedString::from(hint))
            }))
    }
}
