//! The grey column of kinds, in labelled groups, each with how many objects of it are stored.

use gpui::{Context, Pixels, Role, Window, div, prelude::*, px};
use gpui_component::{ActiveTheme as _, StyledExt as _, h_flex, v_flex};

use super::{Kind, Library, LibraryEvent, rail_count_selector, rail_selector};
use crate::detail_panel::section_label;
use crate::keyboard::{
    CursorDirection, LIBRARY_RAIL_CONTEXT, NextItem, PreviousItem, cursor_index,
};
use crate::theme;
use crate::theme::type_scale::{BASE_LINE_HEIGHT, SECONDARY_SIZE};

pub(super) const WIDTH: Pixels = px(180.);
const PADDING: Pixels = px(12.);
const GAP: Pixels = px(2.);
/// Above a group's label, except the first group's.
const GROUP_SPACING: Pixels = px(14.);
const GROUP_LABEL_PADDING_BOTTOM: Pixels = px(4.);
const GROUP_LABEL_LINE_HEIGHT: Pixels = px(15.);
const ENTRY_PADDING_X: Pixels = px(10.);
const ENTRY_PADDING_Y: Pixels = px(7.);

/// The rail's groups and their kinds, top to bottom.
const GROUPS: [(&str, &[Kind]); 4] = [
    (
        "Session content",
        &[
            Kind::Character,
            Kind::Persona,
            Kind::WorldBook,
            Kind::SystemPrompt,
        ],
    ),
    (
        "Generation",
        &[
            Kind::SamplingPreset,
            Kind::InstructPreset,
            Kind::ContextPreset,
            Kind::ReasoningPreset,
        ],
    ),
    ("Text", &[Kind::RegexRule, Kind::Macro]),
    ("Appearance", &[Kind::Theme]),
];

fn entries() -> impl Iterator<Item = (usize, Kind)> {
    GROUPS
        .iter()
        .flat_map(|(_, kinds)| std::iter::once(None).chain(kinds.iter().copied().map(Some)))
        .enumerate()
        .filter_map(|(index, kind)| Some((index, kind?)))
}

impl Library {
    /// The accessible labels of the rail's kinds, in order.
    pub fn rail_labels(&self) -> Vec<String> {
        entries().map(|(_, kind)| self.rail_label(kind)).collect()
    }

    fn rail_label(&self, kind: Kind) -> String {
        match self.stored_count(kind) {
            Some(count) => format!("{}, {count}", kind.label()),
            None => kind.label().to_owned(),
        }
    }

    fn move_kind(
        &mut self,
        direction: CursorDirection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let kinds: Vec<Kind> = entries().map(|(_, kind)| kind).collect();
        let current = kinds.iter().position(|kind| *kind == self.browser.kind);
        if let Some(index) = cursor_index(current, kinds.len(), direction) {
            self.choose_kind(kinds[index], window, cx);
        }
    }

    fn choose_kind(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        if kind != self.browser.kind {
            cx.emit(LibraryEvent::SectionChosen);
        }
        self.switch_kind(kind, window, cx);
    }

    pub(super) fn reveal_kind(&self, kind: Kind) {
        if let Some((index, _)) = entries().find(|(_, entry)| *entry == kind) {
            self.rail_scroll.scroll_to_item(index);
        }
    }

    /// The rail, with `corner` rounding the corner it shares with the dialog.
    pub(super) fn rail(&self, corner: Pixels, cx: &Context<Self>) -> impl IntoElement + use<> {
        let list = v_flex()
            .id("library-rail")
            .key_context(LIBRARY_RAIL_CONTEXT)
            .track_focus(&self.rail_focus)
            .role(Role::ListBox)
            .aria_label("Library kinds")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.rail_scroll)
            .gap(GAP)
            // The reserved focus outline hangs outside the entries so they keep their place.
            .m(-theme::FOCUS_RING_WIDTH)
            .map(|rail| theme::focus_ring(rail, false, cx))
            .focus_visible(|style| theme::focus_ring(style, true, cx))
            .on_action(cx.listener(|library, _: &PreviousItem, window, cx| {
                library.move_kind(CursorDirection::Previous, window, cx);
            }))
            .on_action(cx.listener(|library, _: &NextItem, window, cx| {
                library.move_kind(CursorDirection::Next, window, cx);
            }))
            .children(
                GROUPS
                    .iter()
                    .enumerate()
                    .flat_map(|(index, (group, kinds))| {
                        let label = section_label(group, cx)
                            .pl(ENTRY_PADDING_X)
                            .pb(GROUP_LABEL_PADDING_BOTTOM)
                            .when(index > 0, |label| label.pt(GROUP_SPACING))
                            .line_height(GROUP_LABEL_LINE_HEIGHT)
                            .into_any_element();
                        std::iter::once(label).chain(
                            kinds
                                .iter()
                                .map(|kind| self.rail_entry(*kind, cx).into_any_element()),
                        )
                    }),
            );
        v_flex()
            .w(WIDTH)
            .h_full()
            .flex_shrink_0()
            .p(PADDING)
            .bg(cx.theme().sidebar)
            .border_r_1()
            .border_color(cx.theme().border)
            .rounded_bl(corner)
            .child(list)
    }

    fn rail_entry(&self, kind: Kind, cx: &Context<Self>) -> impl IntoElement + use<> {
        let fill = cx.theme().sidebar_accent;
        let selected = kind == self.browser.kind;
        h_flex()
            .id(kind.key())
            .debug_selector(move || rail_selector(kind))
            .role(Role::ListBoxOption)
            .aria_label(self.rail_label(kind))
            .aria_selected(selected)
            .items_start()
            .justify_between()
            .px(ENTRY_PADDING_X)
            .py(ENTRY_PADDING_Y)
            .rounded(cx.theme().radius)
            .cursor_pointer()
            .map(|entry| {
                if selected {
                    entry.font_medium().bg(fill)
                } else {
                    entry.hover(move |entry| entry.bg(fill.opacity(0.5)))
                }
            })
            .child(
                div()
                    .text_base()
                    .line_height(BASE_LINE_HEIGHT)
                    .child(kind.label()),
            )
            .children(self.stored_count(kind).map(|count| {
                div()
                    .debug_selector(move || rail_count_selector(kind))
                    .font_normal()
                    .text_size(SECONDARY_SIZE)
                    .text_color(cx.theme().muted_foreground)
                    .child(count.to_string())
            }))
            .on_click(cx.listener(move |library, _, window, cx| {
                library.choose_kind(kind, window, cx);
                window.focus(&library.rail_focus, cx);
            }))
    }
}
