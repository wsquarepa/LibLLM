//! The form of the selected entry: Title, Keys and Secondary keys, Content with its token count
//! and Expand, the switches, Depth and Order.

use adamantine_core::worldinfo::Entry;
use gpui::{AnyElement, AppContext as _, Context, Role, SharedString, Window, div, prelude::*};
use gpui_component::input::Input;
use gpui_component::switch::Switch;
use gpui_component::{ActiveTheme as _, h_flex, v_flex};

use super::{
    DraftError, ENTRY_CASE_SELECTOR, ENTRY_CONSTANT_SELECTOR, ENTRY_CONTENT_SELECTOR,
    ENTRY_DEPTH_ERROR_SELECTOR, ENTRY_DEPTH_SELECTOR, ENTRY_ENABLED_SELECTOR,
    ENTRY_EXPAND_SELECTOR, ENTRY_HINT_SELECTOR, ENTRY_ORDER_ERROR_SELECTOR, ENTRY_ORDER_SELECTOR,
    ENTRY_SELECTIVE_SELECTOR, ENTRY_TITLE_SELECTOR, EditorEntry, EntryForm, WorldBookEditor,
    key_selectors,
};
use crate::chip_field::ChipField;
use crate::library::detail::marked;
use crate::library::world_book_draft::never_activates_hint;
use crate::long_text::{LongTextField, LongTextSelectors};

const CONTENT_SELECTORS: LongTextSelectors = LongTextSelectors {
    field: ENTRY_CONTENT_SELECTOR,
    expand: ENTRY_EXPAND_SELECTOR,
};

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

impl EntryForm {
    pub(super) fn new(window: &mut Window, cx: &mut Context<WorldBookEditor>) -> Self {
        let (keys, secondary) = key_selectors();
        Self {
            title: cx.new(|cx| gpui_component::input::InputState::new(window, cx)),
            keys: cx.new(|cx| ChipField::new("Key", "Keys", keys, window, cx)),
            secondary: cx.new(|cx| ChipField::new("Key", "Secondary keys", secondary, window, cx)),
            content: cx
                .new(|cx| LongTextField::new("", "Content", CONTENT_SELECTORS, None, window, cx)),
            depth: cx.new(|cx| gpui_component::input::InputState::new(window, cx)),
            order: cx.new(|cx| gpui_component::input::InputState::new(window, cx)),
            focus: cx.focus_handle(),
        }
    }
}

impl WorldBookEditor {
    /// Shows the selected entry's values in the form's inputs, with the Depth or Order text it
    /// holds that is not a number in place of that number.
    pub(super) fn load_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(shown) = self.selected.and_then(|index| self.entries.get(index)) else {
            return;
        };
        let entry = shown.data.clone();
        let depth = shown
            .unparsed
            .depth
            .clone()
            .unwrap_or_else(|| entry.depth.to_string());
        let order = shown
            .unparsed
            .order
            .clone()
            .unwrap_or_else(|| entry.order.to_string());
        self.form.title.update(cx, |title, cx| {
            title.set_value(entry.title.clone(), window, cx)
        });
        self.form
            .keys
            .update(cx, |keys, cx| keys.set_chips(&entry.keys, window, cx));
        self.form.secondary.update(cx, |secondary, cx| {
            secondary.set_chips(&entry.secondary_keys, window, cx);
        });
        self.form
            .content
            .update(cx, |content, cx| content.show(&entry.content, window, cx));
        self.form
            .depth
            .update(cx, |field, cx| field.set_value(depth, window, cx));
        self.form
            .order
            .update(cx, |field, cx| field.set_value(order, window, cx));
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

    /// The content field alone, filling the editor.
    pub(super) fn expanded_content(&self) -> impl IntoElement {
        v_flex().flex_1().min_h_0().child(self.form.content.clone())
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
        let Some(EditorEntry {
            data: entry,
            unparsed,
            ..
        }) = self.selected.and_then(|index| self.entries.get(index))
        else {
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
            .child(self.form.content.clone())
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
                unparsed.depth.is_some().then_some(DraftError::Depth),
                ENTRY_DEPTH_ERROR_SELECTOR,
                cx,
            ))
            .children(Self::field_error(
                unparsed.order.is_some().then_some(DraftError::Order),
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
