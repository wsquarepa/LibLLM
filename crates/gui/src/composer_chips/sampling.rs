//! The Sampling preset chip's menu: a row per preset with its Edit and Duplicate actions, and
//! "+ New preset…" below them. Each action is also a key that works on the highlighted row.

use adamantine_core::sampling::{SamplingParams, SamplingPreset};
use gpui::{
    AnyElement, App, Context, Entity, InteractiveElement as _, ParentElement as _, Pixels,
    Styled as _, WeakEntity, Window, actions, div, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::command::{CommandItem, CommandState};
use gpui_component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use uuid::Uuid;

use super::{CHECKED_CHOICE_SELECTOR, ChipEvent, ComposerChips};
use crate::keyboard::{CHIP_ROW_ACTION_CONTEXT, SAMPLING_MENU_CONTEXT};

pub const SAMPLING_NEW_SELECTOR: &str = "sampling-new";
/// Wide enough for a row's summary and its two actions.
pub(super) const MENU_WIDTH: Pixels = px(420.);

actions!(sampling_menu, [EditPreset, DuplicatePreset, NewPreset]);

/// Names a sampling preset's menu entry so headless tests can click it.
pub fn sampling_option_selector(id: Uuid) -> String {
    format!("sampling-option-{id}")
}

/// Names a preset's Edit action in the menu.
pub fn sampling_edit_selector(id: Uuid) -> String {
    format!("sampling-edit-{id}")
}

/// Names a preset's Duplicate action in the menu.
pub fn sampling_duplicate_selector(id: Uuid) -> String {
    format!("sampling-duplicate-{id}")
}

/// The sampling presets on offer and the one the open session links to.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SamplingChoices {
    pub presets: Vec<SamplingPreset>,
    /// `None` while no session is open.
    pub active: Option<Uuid>,
}

impl SamplingChoices {
    pub(super) fn active_preset(&self) -> Option<&SamplingPreset> {
        let active = self.active?;
        self.presets.iter().find(|preset| preset.id == active)
    }
}

/// One line naming the parameters that most change what a preset generates.
pub(crate) fn summary(params: &SamplingParams) -> String {
    format!(
        "Temp {} \u{b7} Top P {} \u{b7} Top K {} \u{b7} Min P {}",
        params.temperature, params.top_p, params.top_k, params.min_p
    )
}

/// One entry per preset, in order, with the session's preset checked.
pub(super) fn items(
    choices: &SamplingChoices,
    chips: &WeakEntity<ComposerChips>,
) -> Vec<CommandItem> {
    choices
        .presets
        .iter()
        .map(|preset| {
            let checked = choices.active == Some(preset.id);
            item(preset.clone(), checked, chips.clone())
        })
        .collect()
}

fn item(preset: SamplingPreset, checked: bool, chips: WeakEntity<ComposerChips>) -> CommandItem {
    CommandItem::new()
        .label(preset.name.clone())
        .checked(checked)
        .child(move |_, cx| {
            let selector = sampling_option_selector(preset.id);
            let described = v_flex()
                .debug_selector(move || selector)
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .truncate()
                        .when(checked, |name| {
                            name.debug_selector(|| CHECKED_CHOICE_SELECTOR.to_owned())
                        })
                        .child(preset.name.clone()),
                )
                .child(
                    div()
                        .truncate()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(summary(&preset.params)),
                );
            h_flex()
                .flex_1()
                .min_w_0()
                .gap_1()
                .child(described)
                .child(row_action(
                    sampling_edit_selector(preset.id),
                    "Edit",
                    &preset.name,
                    ChipEvent::EditSamplingPreset(preset.id),
                    chips.clone(),
                ))
                .child(row_action(
                    sampling_duplicate_selector(preset.id),
                    "Duplicate",
                    &preset.name,
                    ChipEvent::DuplicateSamplingPreset(preset.id),
                    chips.clone(),
                ))
        })
}

fn row_action(
    selector: String,
    verb: &'static str,
    preset_name: &str,
    event: ChipEvent,
    chips: WeakEntity<ComposerChips>,
) -> impl IntoElement + use<> {
    let id = gpui::SharedString::from(selector.clone());
    div()
        // The menu would take Enter on a focused button as choosing the highlighted row.
        .key_context(CHIP_ROW_ACTION_CONTEXT)
        .debug_selector(move || selector)
        .child(
            Button::new(id)
                .xsmall()
                .ghost()
                .label(verb)
                .accessibility_label(format!("{verb} {preset_name}"))
                .on_click(move |_, window, cx| {
                    // The row under the button would choose its preset.
                    cx.stop_propagation();
                    manage(&chips, event.clone(), window, cx);
                }),
        )
}

fn manage(chips: &WeakEntity<ComposerChips>, event: ChipEvent, window: &mut Window, cx: &mut App) {
    chips
        .update(cx, |chips, cx| chips.leave_menu_for(event, window, cx))
        .ok();
}

/// Adds the menu's own actions around its list.
pub(super) fn menu(
    list: AnyElement,
    state: &Entity<CommandState>,
    chips: &WeakEntity<ComposerChips>,
) -> impl IntoElement + use<> {
    let highlighted = |event: fn(Uuid) -> ChipEvent| {
        let state = state.clone();
        let chips = chips.clone();
        move |window: &mut Window, cx: &mut App| {
            let row = state.read(cx).selected_index().map(|index| index.row);
            let preset = chips
                .update(cx, |chips, _| row.and_then(|row| chips.preset_at(row)))
                .ok()
                .flatten();
            if let Some(preset) = preset {
                manage(&chips, event(preset), window, cx);
            }
        }
    };
    let edit = highlighted(ChipEvent::EditSamplingPreset);
    let duplicate = highlighted(ChipEvent::DuplicateSamplingPreset);
    let creating = chips.clone();
    let clicked = chips.clone();
    v_flex()
        .key_context(SAMPLING_MENU_CONTEXT)
        .on_action(move |_: &EditPreset, window, cx| edit(window, cx))
        .on_action(move |_: &DuplicatePreset, window, cx| duplicate(window, cx))
        .on_action(move |_: &NewPreset, window, cx| {
            manage(&creating, ChipEvent::NewSamplingPreset, window, cx);
        })
        .gap_1()
        .child(list)
        .child(
            div()
                .debug_selector(|| SAMPLING_NEW_SELECTOR.to_owned())
                .w_full()
                .child(
                    Button::new(SAMPLING_NEW_SELECTOR)
                        .w_full()
                        .small()
                        .ghost()
                        .label("+ New preset\u{2026}")
                        .on_click(move |_, window, cx| {
                            manage(&clicked, ChipEvent::NewSamplingPreset, window, cx);
                        }),
                ),
        )
}

impl ComposerChips {
    /// The preset in row `row` of the unfiltered menu.
    pub(super) fn preset_at(&self, row: usize) -> Option<Uuid> {
        Some(self.sampling.as_ref()?.presets.get(row)?.id)
    }

    /// Closes the menu and reports an action that leads away from it.
    fn leave_menu_for(&mut self, event: ChipEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.close_menu(window, cx);
        cx.emit(event);
    }
}

#[cfg(test)]
mod tests {
    use adamantine_core::sampling::SamplingParams;

    use super::summary;

    #[test]
    fn the_summary_names_the_main_parameters_on_one_line() {
        assert_eq!(
            summary(&SamplingParams::default()),
            "Temp 0.8 \u{b7} Top P 0.95 \u{b7} Top K 40 \u{b7} Min P 0.05"
        );
    }
}
