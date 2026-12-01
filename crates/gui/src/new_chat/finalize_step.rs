//! Step 3: the sampling preset, with Default preselected, and the summary of what finishing
//! creates.

use std::ops::Range;

use adamantine_core::sampling::{DEFAULT_SAMPLING_PRESET_ID, SamplingPreset};
use gpui::{
    App, Context, FocusHandle, Focusable as _, FontWeight, HighlightStyle, Pixels, StyledText,
    Subscription, Window, div, prelude::*, px,
};
use gpui_component::select::Select;
use gpui_component::{ActiveTheme as _, Icon, Sizable as _, v_flex};
use gpui_kit_assets::IconName as ExtraIcon;
use uuid::Uuid;

use super::{NewChatWizard, WIZARD_PRESET_SELECTOR, new_chat_preset_selector};
use crate::detail_panel::section_label;
use crate::dialog_controls::{CONTROL_ICON_SIZE, CONTROL_SIZE};
use crate::settings_modal::choices::{Choice, ChoiceSelect, choice_select, show_choice};

const PRESET_LABEL: &str = "Sampling preset";
const PADDING: Pixels = px(20.);
const LABEL_GAP: Pixels = px(8.);
const SELECT_WIDTH: Pixels = px(240.);
/// From the select's outer edge to its icon.
const SELECT_ICON_LEFT: Pixels = px(10.);
const SELECT_ICON_GAP: Pixels = px(8.);
/// The select draws a border of this width outside its padding.
const SELECT_BORDER: Pixels = px(1.);

/// What a run of the summary names, which decides how it stands out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Emphasis {
    Plain,
    Character,
    Persona,
}

/// The footer's account of the chat, for the character and persona named, in runs.
fn summary_runs<'a>(character: &'a str, persona: Option<&'a str>) -> Vec<(&'a str, Emphasis)> {
    let mut runs = vec![
        ("Creating a session with ", Emphasis::Plain),
        (character, Emphasis::Character),
    ];
    match persona {
        Some(persona) => runs.extend([(" as ", Emphasis::Plain), (persona, Emphasis::Persona)]),
        None => runs.push((" without a persona", Emphasis::Plain)),
    }
    runs
}

/// The footer's account of the chat as plain text.
pub(super) fn summary(character: &str, persona: Option<&str>) -> String {
    summary_runs(character, persona)
        .into_iter()
        .map(|(text, _)| text)
        .collect()
}

/// [`summary`] with the names in it standing out.
pub(super) fn styled_summary(character: &str, persona: Option<&str>, cx: &App) -> StyledText {
    let mut text = String::new();
    let mut highlights: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
    for (run, emphasis) in summary_runs(character, persona) {
        let start = text.len();
        text.push_str(run);
        let color = match emphasis {
            Emphasis::Plain => continue,
            Emphasis::Character => cx.theme().foreground,
            Emphasis::Persona => cx.theme().link,
        };
        let style = HighlightStyle {
            color: Some(color),
            font_weight: Some(FontWeight::SEMIBOLD),
            ..HighlightStyle::default()
        };
        highlights.push((start..text.len(), style));
    }
    StyledText::new(text).with_highlights(highlights)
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
        let select = Select::new(&self.finalize.select)
            .accessibility_label(PRESET_LABEL)
            .text_base()
            .h(CONTROL_SIZE)
            // Room for the icon, which the select has no slot for.
            .pl(SELECT_ICON_LEFT + CONTROL_ICON_SIZE + SELECT_ICON_GAP - SELECT_BORDER);
        let icon = div()
            .absolute()
            .top((CONTROL_SIZE - CONTROL_ICON_SIZE) / 2.)
            .left(SELECT_ICON_LEFT)
            .child(
                Icon::new(ExtraIcon::SlidersHorizontal)
                    .with_size(CONTROL_ICON_SIZE)
                    .text_color(cx.theme().muted_foreground),
            );
        v_flex()
            .size_full()
            .p(PADDING)
            .items_start()
            .gap(LABEL_GAP)
            .child(section_label("SAMPLING PRESET", cx))
            .child(
                div()
                    .debug_selector(|| WIZARD_PRESET_SELECTOR.to_owned())
                    .relative()
                    .w(SELECT_WIDTH)
                    .h(CONTROL_SIZE)
                    .child(select)
                    .child(icon),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{Emphasis, summary_runs};

    #[test]
    fn the_summary_makes_the_names_stand_out_and_says_when_there_is_no_persona() {
        assert_eq!(
            summary_runs("Mira", Some("Wanderer")),
            [
                ("Creating a session with ", Emphasis::Plain),
                ("Mira", Emphasis::Character),
                (" as ", Emphasis::Plain),
                ("Wanderer", Emphasis::Persona),
            ]
        );
        assert_eq!(
            summary_runs("Mira", None),
            [
                ("Creating a session with ", Emphasis::Plain),
                ("Mira", Emphasis::Character),
                (" without a persona", Emphasis::Plain),
            ]
        );
    }
}
