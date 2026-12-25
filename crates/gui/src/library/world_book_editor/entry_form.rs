//! The form of the selected entry: Title, Keys, Secondary keys with their Selective switch,
//! Content with a token estimate when filled and Expand, the other switches, Depth and Order.

use adamantine_core::worldinfo::Entry;
use gpui::{
    AppContext as _, Context, Div, Pixels, ScrollHandle, SharedString, Window, div, prelude::*, px,
};
use gpui_component::input::{Input, InputState};
use gpui_component::switch::Switch;
use gpui_component::{ActiveTheme as _, h_flex, v_flex};

use super::{
    DraftError, ENTRY_CASE_SELECTOR, ENTRY_CONSTANT_SELECTOR, ENTRY_CONTENT_SELECTOR,
    ENTRY_DEPTH_ERROR_SELECTOR, ENTRY_DEPTH_SELECTOR, ENTRY_ENABLED_SELECTOR,
    ENTRY_EXPAND_SELECTOR, ENTRY_HINT_SELECTOR, ENTRY_ORDER_ERROR_SELECTOR, ENTRY_ORDER_SELECTOR,
    ENTRY_SELECTIVE_SELECTOR, ENTRY_TITLE_SELECTOR, EditorEntry, EntryForm, Unparsed,
    WorldBookEditor, key_selectors,
};
use crate::chip_field::ChipField;
use crate::dialog_controls::{field_label, page, scrolled_into_view};
use crate::feedback_line::{Tone, feedback_line, kept_line, kept_two_lines};
use crate::library::world_book_draft::never_activates_hint;
use crate::library::{GAP, PADDING};
use crate::long_text::{LongTextField, LongTextSelectors};
use crate::tooltip::tooltipped;

const CONTENT_SELECTORS: LongTextSelectors =
    LongTextSelectors::new(ENTRY_CONTENT_SELECTOR, ENTRY_EXPAND_SELECTOR);

/// Shows an Order of up to six digits whole.
const NUMBER_WIDTH: Pixels = px(96.);
const DEPTH_HELP: &str = "Searches this many recent messages for the keys, and inserts the entry \
     that many messages from the end. 0 searches none and inserts at the very top.";
const ORDER_HELP: &str = "Lower numbers come first";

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

    /// What the switch does, where its label does not say.
    fn tooltip(self) -> Option<&'static str> {
        match self {
            Self::Enabled | Self::CaseSensitive => None,
            Self::Constant => Some("Always included, no key needed"),
            Self::Selective => Some("Also needs every secondary key, when there are any"),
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
            title: cx.new(|cx| InputState::new(window, cx)),
            keys: cx.new(|cx| ChipField::new("Key", "Keys", keys, window, cx)),
            secondary: cx.new(|cx| ChipField::new("Key", "Secondary keys", secondary, window, cx)),
            content: cx
                .new(|cx| LongTextField::new("", "Content", CONTENT_SELECTORS, None, window, cx)),
            depth: cx.new(|cx| InputState::new(window, cx)),
            order: cx.new(|cx| InputState::new(window, cx)),
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            reveal: None,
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
            secondary.set_disabled(!entry.selective, cx);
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
        v_flex().gap_1().child(field_label(label)).child(field)
    }

    fn switch(&self, flag: Flag, entry: &Entry, cx: &Context<Self>) -> impl IntoElement {
        tooltipped(
            flag.selector(),
            flag.tooltip().map(SharedString::from),
            Switch::new(flag.selector())
                .checked(flag.get(entry))
                .label(flag.label())
                .on_click(cx.listener(move |editor, on: &bool, _, cx| {
                    editor.set_flag(flag, *on, cx);
                })),
        )
    }

    /// The form of the selected entry, or what stands in its place without one.
    pub(super) fn form_column(&self, cx: &Context<Self>) -> Div {
        let fields = v_flex()
            .track_focus(&self.form.focus)
            .p(PADDING)
            .gap(GAP)
            .map(|column| self.fields(column, cx));
        page("world-book-entry-form", &self.form.scroll, fields)
    }

    fn fields(&self, column: Div, cx: &Context<Self>) -> Div {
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
            .child(Self::labelled("Keys", self.form.keys.clone()))
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        h_flex()
                            .gap_4()
                            .child(
                                field_label("Secondary keys").when(!entry.selective, |label| {
                                    label.text_color(cx.theme().muted_foreground)
                                }),
                            )
                            .child(self.switch(Flag::Selective, entry, cx)),
                    )
                    .child(self.form.secondary.clone()),
            )
            .child(self.form.content.clone())
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_4()
                    .child(self.switch(Flag::Enabled, entry, cx))
                    .child(self.switch(Flag::Constant, entry, cx))
                    .child(self.switch(Flag::CaseSensitive, entry, cx)),
            )
            .child(
                h_flex()
                    .gap_4()
                    .child(tooltipped(
                        "world-book-entry-depth-field",
                        Some(DEPTH_HELP.into()),
                        Self::labelled(
                            "Depth",
                            div()
                                .debug_selector(|| ENTRY_DEPTH_SELECTOR.to_owned())
                                .w(NUMBER_WIDTH)
                                .child(Input::new(&self.form.depth).aria_label("Depth")),
                        ),
                    ))
                    .child(tooltipped(
                        "world-book-entry-order-field",
                        Some(ORDER_HELP.into()),
                        Self::labelled(
                            "Order",
                            div()
                                .debug_selector(|| ENTRY_ORDER_SELECTOR.to_owned())
                                .w(NUMBER_WIDTH)
                                .child(Input::new(&self.form.order).aria_label("Order")),
                        ),
                    )),
            )
            // A room each, so that a message that comes or goes moves none of the others.
            .child(
                v_flex()
                    .gap_1()
                    .child(kept_two_lines(hint.map(|hint| {
                        feedback_line(ENTRY_HINT_SELECTOR, "Never activates", hint, Tone::Warning)
                            .two_lines()
                    })))
                    .child(self.number_error(DraftError::Depth, unparsed, cx))
                    .child(self.number_error(DraftError::Order, unparsed, cx)),
            )
    }

    /// The room below the numbers for what is wrong with `number`.
    fn number_error(&self, number: DraftError, unparsed: &Unparsed, cx: &Context<Self>) -> Div {
        let (selector, label, text) = match number {
            DraftError::Depth => (ENTRY_DEPTH_ERROR_SELECTOR, "Depth", &unparsed.depth),
            DraftError::Order => (ENTRY_ORDER_ERROR_SELECTOR, "Order", &unparsed.order),
        };
        let line = kept_line(
            text.is_some()
                .then(|| feedback_line(selector, label, number.to_string(), Tone::Failed)),
        );
        if self.form.reveal != Some(number) {
            return line;
        }
        let editor = cx.entity();
        scrolled_into_view(line, &self.form.scroll, move |cx| {
            editor.update(cx, |editor, cx| {
                editor.form.reveal = None;
                cx.notify();
            });
        })
    }
}
