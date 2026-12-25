//! The Sampling preset chip's menu: a row per preset with its Edit and Duplicate actions, and
//! "New preset…" below them.

use adamantine_app::sampling_parameters::summary;
use adamantine_core::sampling::SamplingPreset;
use uuid::Uuid;

use super::ChipEvent;
use super::menu::{Check, Footer, Menu, NewRow, Row, RowAction};

pub const SAMPLING_NEW_SELECTOR: &str = "sampling-new";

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

/// One row per preset, in order, with the session's preset checked. The presets are few enough to
/// go without a filter.
pub(super) fn menu(choices: &SamplingChoices) -> Menu {
    let row = |preset: &SamplingPreset| Row {
        selector: sampling_option_selector(preset.id),
        label: preset.name.clone().into(),
        second: Some(summary(&preset.params).into()),
        check: Check::when(choices.active == Some(preset.id)),
        pick: Some(ChipEvent::SamplingPreset(preset.id)),
        edit: Some(RowAction {
            button: sampling_edit_selector(preset.id),
            event: ChipEvent::EditSamplingPreset(preset.id),
        }),
        duplicate: Some(RowAction {
            button: sampling_duplicate_selector(preset.id),
            event: ChipEvent::DuplicateSamplingPreset(preset.id),
        }),
        ..Row::default()
    };
    Menu {
        heading: "Sampling preset",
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
