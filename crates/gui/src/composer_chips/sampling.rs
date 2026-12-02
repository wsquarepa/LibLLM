//! The Sampling preset chip's menu: a row per preset with its Edit and Duplicate actions, and
//! "New preset…" below them. Each action is also a key that works on the highlighted row.

use adamantine_core::sampling::{SamplingParams, SamplingPreset};
use gpui::{
    AnyElement, App, Context, Div, InteractiveElement as _, ParentElement as _, Pixels,
    SharedString, StatefulInteractiveElement as _, Styled as _, WeakEntity, Window, actions, div,
    prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::tooltip::Tooltip;
use gpui_component::{ActiveTheme as _, Icon, IconName, StyledExt as _, h_flex};
use gpui_kit_assets::IconName as ExtraIcon;
use uuid::Uuid;

use super::menu::{ICON_SIZE, MenuRow, RowInfo};
use super::{ChipEvent, ComposerChips, NAME_LINE_HEIGHT, row_text};
use crate::keyboard::{CHIP_ROW_ACTION_CONTEXT, SAMPLING_MENU_CONTEXT};

pub const SAMPLING_NEW_SELECTOR: &str = "sampling-new";
const ACTION_SIZE: Pixels = px(26.);
const DIVIDER_HEIGHT: Pixels = px(1.);
const NEW_ROW_HEIGHT: Pixels = px(35.);
const NEW_ROW_PADDING: Pixels = px(8.);
const NEW_ROW_GAP: Pixels = px(8.);
const NEW_PRESET_LABEL: &str = "New preset\u{2026}";
/// How many of the parameters that filter tokens a summary has room for beside the temperature.
const SUMMARY_FILTERS: usize = 2;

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

/// Min P lets every token through at this value.
const MIN_P_OFF: f64 = 0.;
/// Top P lets every token through at this value.
const TOP_P_OFF: f64 = 1.;

/// One line naming the temperature and the first of Min P, Top P and Top K that are on. A
/// filter is off at the value that lets every token through.
///
/// Values show two decimals. A filter that is on but would show its off value in two decimals
/// (Min P 0.004 as `0.00`, Top P 0.996 as `1.00`) shows three, and one that would still show
/// its off value in three shows the nearest three-decimal value on its side of off (Min P 0.0001
/// as `0.001`), so a filter that is on never reads as off.
pub(crate) fn summary(params: &SamplingParams) -> String {
    let filters = [
        (params.min_p > MIN_P_OFF)
            .then(|| format!("min-p {}", filter_value(params.min_p, MIN_P_OFF))),
        (params.top_p < TOP_P_OFF)
            .then(|| format!("top-p {}", filter_value(params.top_p, TOP_P_OFF))),
        (params.top_k > 0).then(|| format!("top-k {}", params.top_k)),
    ];
    std::iter::once(format!("temp {:.2}", params.temperature))
        .chain(filters.into_iter().flatten().take(SUMMARY_FILTERS))
        .collect::<Vec<_>>()
        .join(" \u{b7} ")
}

/// `value`, a filter that is on, in the decimals [`summary`] gives it so it never reads as `off`.
fn filter_value(value: f64, off: f64) -> String {
    let two = format!("{value:.2}");
    if two != format!("{off:.2}") {
        return two;
    }
    let three = format!("{value:.3}");
    if three != format!("{off:.3}") {
        return three;
    }
    let step = if value > off { 0.001 } else { -0.001 };
    format!("{:.3}", off + step)
}

pub(super) fn info(preset: &SamplingPreset) -> RowInfo {
    RowInfo {
        label: preset.name.clone().into(),
        pickable: true,
    }
}

/// One row per preset, in order, with the session's preset checked.
pub(super) fn rows(
    choices: &SamplingChoices,
    chips: &WeakEntity<ComposerChips>,
    cx: &App,
) -> Vec<MenuRow> {
    choices
        .presets
        .iter()
        .map(|preset| MenuRow {
            info: info(preset),
            checked: choices.active == Some(preset.id),
            selector: sampling_option_selector(preset.id),
            content: vec![
                row_text(
                    preset.name.clone().into(),
                    Some(summary(&preset.params).into()),
                    cx,
                )
                .into_any_element(),
                row_action(
                    sampling_edit_selector(preset.id),
                    "Edit",
                    ExtraIcon::Pencil,
                    &preset.name,
                    ChipEvent::EditSamplingPreset(preset.id),
                    chips.clone(),
                    cx,
                ),
                row_action(
                    sampling_duplicate_selector(preset.id),
                    "Duplicate",
                    IconName::Copy,
                    &preset.name,
                    ChipEvent::DuplicateSamplingPreset(preset.id),
                    chips.clone(),
                    cx,
                ),
            ],
        })
        .collect()
}

fn row_action(
    selector: String,
    verb: &'static str,
    icon: impl Into<Icon>,
    preset_name: &str,
    event: ChipEvent,
    chips: WeakEntity<ComposerChips>,
    cx: &App,
) -> AnyElement {
    let id = SharedString::from(selector.clone());
    div()
        .id(SharedString::from(format!("{selector}-tooltip")))
        // The menu would take Enter on a focused button as choosing the highlighted row.
        .key_context(CHIP_ROW_ACTION_CONTEXT)
        .debug_selector(move || selector)
        .flex_shrink_0()
        // The button's own tooltip would leave tests nothing to find.
        .tooltip(move |window, cx| {
            Tooltip::element(move |_, _| div().debug_selector(move || verb.to_owned()).child(verb))
                .build(window, cx)
        })
        .child(
            Button::new(id)
                .ghost()
                .size(ACTION_SIZE)
                .p_0()
                .child(
                    icon.into()
                        .size(ICON_SIZE)
                        .text_color(cx.theme().muted_foreground),
                )
                .accessibility_label(format!("{verb} {preset_name}"))
                .on_click(move |_, window, cx| {
                    // The row under the button would choose its preset.
                    cx.stop_propagation();
                    manage(&chips, event.clone(), window, cx);
                }),
        )
        .into_any_element()
}

fn manage(chips: &WeakEntity<ComposerChips>, event: ChipEvent, window: &mut Window, cx: &mut App) {
    chips
        .update(cx, |chips, cx| chips.leave_menu_for(event, window, cx))
        .ok();
}

/// The divider and the "New preset…" row under the presets.
pub(super) fn below_rows(chips: &WeakEntity<ComposerChips>, cx: &App) -> Vec<AnyElement> {
    let chips = chips.clone();
    let divider = div()
        .h(DIVIDER_HEIGHT)
        .flex_shrink_0()
        .bg(cx.theme().border);
    let new_preset = div()
        // As on a row's actions, Enter belongs to the focused button.
        .key_context(CHIP_ROW_ACTION_CONTEXT)
        .debug_selector(|| SAMPLING_NEW_SELECTOR.to_owned())
        .child(
            Button::new(SAMPLING_NEW_SELECTOR)
                .ghost()
                .w_full()
                .h(NEW_ROW_HEIGHT)
                .p(NEW_ROW_PADDING)
                .accessibility_label(NEW_PRESET_LABEL)
                .child(
                    h_flex()
                        .w_full()
                        .gap(NEW_ROW_GAP)
                        .child(
                            Icon::new(IconName::Plus)
                                .size(ICON_SIZE)
                                .text_color(cx.theme().foreground),
                        )
                        .child(
                            div()
                                .text_size(cx.theme().font_size)
                                .line_height(NAME_LINE_HEIGHT)
                                .font_medium()
                                .child(NEW_PRESET_LABEL),
                        ),
                )
                .on_click(move |_, window, cx| {
                    manage(&chips, ChipEvent::NewSamplingPreset, window, cx);
                }),
        );
    vec![divider.into_any_element(), new_preset.into_any_element()]
}

/// Adds the keys that manage the presets to the menu.
pub(super) fn with_actions(
    menu: Div,
    chips: &WeakEntity<ComposerChips>,
) -> impl IntoElement + use<> {
    let highlighted = |event: fn(Uuid) -> ChipEvent| {
        let chips = chips.clone();
        move |window: &mut Window, cx: &mut App| {
            let preset = chips
                .update(cx, |chips, _| chips.highlighted_preset())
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
    div()
        .key_context(SAMPLING_MENU_CONTEXT)
        .on_action(move |_: &EditPreset, window, cx| edit(window, cx))
        .on_action(move |_: &DuplicatePreset, window, cx| duplicate(window, cx))
        .on_action(move |_: &NewPreset, window, cx| {
            manage(&creating, ChipEvent::NewSamplingPreset, window, cx);
        })
        .child(menu)
}

impl ComposerChips {
    /// The preset in row `row` of the menu.
    pub(super) fn preset_at(&self, row: usize) -> Option<Uuid> {
        Some(self.sampling.as_ref()?.presets.get(row)?.id)
    }

    fn highlighted_preset(&self) -> Option<Uuid> {
        self.preset_at(self.menu.as_ref()?.state.highlighted?)
    }

    /// Closes the menu and reports an action that leads away from it.
    pub(super) fn leave_menu_for(
        &mut self,
        event: ChipEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_menu(window, cx);
        cx.emit(event);
    }
}

#[cfg(test)]
mod tests {
    use adamantine_core::sampling::SamplingParams;

    use super::summary;

    fn params(temperature: f64, min_p: f64, top_p: f64, top_k: i64) -> SamplingParams {
        SamplingParams {
            temperature,
            min_p,
            top_p,
            top_k,
            ..SamplingParams::default()
        }
    }

    #[test]
    fn the_summary_names_temperature_and_up_to_two_filters_that_are_on() {
        for (params, expected) in [
            (
                params(1.1, 0.05, 1.0, 40),
                "temp 1.10 \u{b7} min-p 0.05 \u{b7} top-k 40",
            ),
            (
                SamplingParams::default(),
                "temp 0.80 \u{b7} min-p 0.05 \u{b7} top-p 0.95",
            ),
            (params(0.3, 0.0, 0.9, 0), "temp 0.30 \u{b7} top-p 0.90"),
            (params(1.4, 0.1, 1.0, -1), "temp 1.40 \u{b7} min-p 0.10"),
            (params(0.0, 0.0, 1.0, 0), "temp 0.00"),
        ] {
            assert_eq!(summary(&params), expected);
        }
    }

    #[test]
    fn a_filter_that_is_on_never_shows_its_off_value() {
        for (params, expected) in [
            (params(0.8, 0.004, 1.0, 0), "temp 0.80 \u{b7} min-p 0.004"),
            (params(0.8, 0.0001, 1.0, 0), "temp 0.80 \u{b7} min-p 0.001"),
            (params(0.8, 0.0, 0.996, 0), "temp 0.80 \u{b7} top-p 0.996"),
            (params(0.8, 0.0, 0.9999, 0), "temp 0.80 \u{b7} top-p 0.999"),
            (
                params(0.8, 0.006, 0.994, 0),
                "temp 0.80 \u{b7} min-p 0.01 \u{b7} top-p 0.99",
            ),
        ] {
            assert_eq!(summary(&params), expected);
        }
    }
}
