//! The Sampling preset chip's menu rows.

use adamantine_core::sampling::{SamplingParams, SamplingPreset};
use gpui::{InteractiveElement as _, ParentElement as _, Styled as _, div, prelude::*};
use gpui_component::command::CommandItem;
use gpui_component::{ActiveTheme as _, v_flex};
use uuid::Uuid;

use super::CHECKED_CHOICE_SELECTOR;

/// Names a sampling preset's menu entry so headless tests can click it.
pub fn sampling_option_selector(id: Uuid) -> String {
    format!("sampling-option-{id}")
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
pub(super) fn items(choices: &SamplingChoices) -> Vec<CommandItem> {
    choices
        .presets
        .iter()
        .map(|preset| item(preset.clone(), choices.active == Some(preset.id)))
        .collect()
}

fn item(preset: SamplingPreset, checked: bool) -> CommandItem {
    CommandItem::new()
        .label(preset.name.clone())
        .checked(checked)
        .child(move |_, cx| {
            let selector = sampling_option_selector(preset.id);
            v_flex()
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
                )
        })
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
