//! Step 3: the sampling preset, with Default preselected, and the summary of what finishing
//! creates.

use adamantine_core::sampling::{DEFAULT_SAMPLING_PRESET_ID, SamplingPreset};
use gpui::{App, Context, FocusHandle, Focusable as _, Subscription, Window, div, prelude::*};
use gpui_component::select::Select;
use gpui_component::{ActiveTheme as _, StyledExt as _, v_flex};
use uuid::Uuid;

use super::{NewChatWizard, WIZARD_PRESET_SELECTOR, new_chat_preset_selector};
use crate::composer_chips::sampling_summary;
use crate::settings_modal::choices::{Choice, ChoiceSelect, choice_select, show_choice};

const PRESET_LABEL: &str = "Sampling preset";

/// The footer's account of the chat, for the character and persona named.
pub(super) fn summary(character: &str, persona: Option<&str>) -> String {
    match persona {
        Some(persona) => format!("Creating a chat with {character} as {persona}"),
        None => format!("Creating a chat with {character} without a persona"),
    }
}

pub(super) struct FinalizeStep {
    select: ChoiceSelect<Uuid>,
    chosen: Uuid,
    _select_subscription: Subscription,
}

impl FinalizeStep {
    pub(super) fn new(window: &mut Window, cx: &mut Context<NewChatWizard>) -> Self {
        let (select, subscription) =
            choice_select(Vec::new(), window, cx, |wizard, preset, _, cx| {
                wizard.finalize.chosen = preset;
                cx.notify();
            });
        Self {
            select,
            chosen: DEFAULT_SAMPLING_PRESET_ID,
            _select_subscription: subscription,
        }
    }

    pub(super) fn load(&mut self, presets: &[SamplingPreset], window: &mut Window, cx: &mut App) {
        let options: Vec<_> = presets
            .iter()
            .map(|preset| {
                Choice::new(
                    preset.id,
                    preset.name.clone(),
                    new_chat_preset_selector(preset.id),
                )
            })
            .collect();
        self.select
            .update(cx, |select, cx| select.set_items(options, window, cx));
        show_choice(&self.select, &self.chosen, window, cx);
    }

    pub(super) fn focus(&self, cx: &App) -> FocusHandle {
        self.select.read(cx).focus_handle(cx)
    }
}

impl NewChatWizard {
    /// The sampling preset the new chat will use.
    pub fn sampling_preset(&self) -> Uuid {
        self.finalize.chosen
    }

    pub(super) fn finalize_body(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let parameters = self
            .loaded()
            .and_then(|offer| {
                offer
                    .presets
                    .iter()
                    .find(|preset| preset.id == self.finalize.chosen)
            })
            .map(|preset| sampling_summary(&preset.params));
        v_flex()
            .gap_2()
            .child(div().font_semibold().child(PRESET_LABEL))
            .child(
                div()
                    .debug_selector(|| WIZARD_PRESET_SELECTOR.to_owned())
                    .w_full()
                    .child(Select::new(&self.finalize.select).accessibility_label(PRESET_LABEL)),
            )
            .children(parameters.map(|parameters| {
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(parameters)
            }))
    }
}
