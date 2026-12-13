//! The Sampling preset chip's menu: a row per preset with its Edit and Duplicate actions, and
//! "New preset…" below them.

use adamantine_core::sampling::{SamplingParams, SamplingPreset};
use uuid::Uuid;

use super::ChipEvent;
use super::menu::{Check, Footer, Menu, NewRow, Row, RowAction, SecondLine};

pub const SAMPLING_NEW_SELECTOR: &str = "sampling-new";
/// How many of the parameters that filter tokens a summary has room for beside the temperature.
const SUMMARY_FILTERS: usize = 2;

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

/// One row per preset, in order, with the session's preset checked. The presets are few enough to
/// go without a filter.
pub(super) fn menu(choices: &SamplingChoices) -> Menu {
    let row = |preset: &SamplingPreset| Row {
        selector: sampling_option_selector(preset.id),
        label: preset.name.clone().into(),
        second: Some(SecondLine::Text(summary(&preset.params).into())),
        check: Check::when(choices.active == Some(preset.id)),
        pick: Some(ChipEvent::SamplingPreset(preset.id)),
        edit: Some(RowAction {
            button: Some(sampling_edit_selector(preset.id)),
            event: ChipEvent::EditSamplingPreset(preset.id),
        }),
        duplicate: Some(RowAction {
            button: Some(sampling_duplicate_selector(preset.id)),
            event: ChipEvent::DuplicateSamplingPreset(preset.id),
        }),
        ..Row::default()
    };
    Menu {
        heading: "SAMPLING PRESET",
        filter: None,
        multi_select: false,
        rows: choices.presets.iter().map(row).collect(),
        new: Some(NewRow {
            selector: SAMPLING_NEW_SELECTOR,
            label: "New preset\u{2026}",
            event: ChipEvent::NewSamplingPreset,
        }),
        footer: Footer::None,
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
