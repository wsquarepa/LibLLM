//! Step 3: the sampling preset, with Default preselected, for a group its
//! [`GroupSettings`], and the summary of what finishing creates.

use std::borrow::Cow;
use std::ops::Range;

use adamantine_core::sampling::{DEFAULT_SAMPLING_PRESET_ID, SamplingPreset};
use gpui::{
    App, AppContext as _, Context, Div, Entity, FocusHandle, Focusable as _, FontWeight,
    HighlightStyle, Pixels, ScrollHandle, SharedString, StyledText, Subscription, Window, div,
    prelude::*, px,
};
use gpui_component::select::Select;
use gpui_component::{ActiveTheme as _, Icon, Sizable as _, v_flex};
use gpui_kit_assets::IconName as ExtraIcon;
use uuid::Uuid;

use super::{
    NewChatWizard, WIZARD_NEW_PRESET_SELECTOR, WIZARD_PRESET_SELECTOR, WizardEvent,
    new_chat_preset_selector,
};
use crate::detail_panel::section_label;
use crate::dialog_controls::{CONTROL_ICON_SIZE, CONTROL_SIZE, page, room};
use crate::group_settings::GroupSettings;
use crate::settings_modal::choices::{Choice, ChoiceSelect, choice_select, show_choice};

const PRESET_LABEL: &str = "Sampling preset";
const NEW_PRESET_LABEL: &str = "New preset\u{2026}";
const PADDING: Pixels = px(20.);
const LABEL_GAP: Pixels = px(8.);
/// Between the preset and a group's settings.
const SECTION_GAP: Pixels = px(16.);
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
    Cast,
    Persona,
}

/// Who the new chat is with.
#[derive(Clone, Copy, Debug)]
pub(super) enum Subject<'a> {
    Character(&'a str),
    Group { members: usize },
}

/// The footer's account of the chat, for its subject and the persona named, in runs.
fn summary_runs<'a>(
    subject: Subject<'a>,
    persona: Option<&'a str>,
) -> Vec<(Cow<'a, str>, Emphasis)> {
    let (opening, cast) = match subject {
        Subject::Character(name) => ("Creating a session with ", Cow::from(name)),
        Subject::Group { members } => (
            "Creating a group chat with ",
            Cow::from(format!("{members} characters")),
        ),
    };
    let mut runs = vec![(opening.into(), Emphasis::Plain), (cast, Emphasis::Cast)];
    match persona {
        Some(persona) => runs.extend([
            (" as ".into(), Emphasis::Plain),
            (persona.into(), Emphasis::Persona),
        ]),
        None => runs.push((" without a persona".into(), Emphasis::Plain)),
    }
    runs
}

/// The footer's account of the chat as plain text.
pub(super) fn summary(subject: Subject<'_>, persona: Option<&str>) -> String {
    summary_runs(subject, persona)
        .into_iter()
        .map(|(text, _)| text)
        .collect()
}

/// [`summary`] with the names in it standing out.
pub(super) fn styled_summary(subject: Subject<'_>, persona: Option<&str>, cx: &App) -> StyledText {
    let mut text = String::new();
    let mut highlights: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
    for (run, emphasis) in summary_runs(subject, persona) {
        let start = text.len();
        text.push_str(&run);
        let color = match emphasis {
            Emphasis::Plain => continue,
            Emphasis::Cast => cx.theme().foreground,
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

/// An option of the preset select: a stored preset, or the editor for a new one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PresetOption {
    Preset(Uuid),
    New,
}

pub(super) struct FinalizeStep {
    select: ChoiceSelect<PresetOption>,
    chosen: Uuid,
    /// Why the presets cannot be listed, until they are.
    pub(super) problem: Option<SharedString>,
    group: Entity<GroupSettings>,
    scroll: ScrollHandle,
    _subscriptions: [Subscription; 2],
}

impl FinalizeStep {
    pub(super) fn new(window: &mut Window, cx: &mut Context<NewChatWizard>) -> Self {
        let (select, subscription) =
            choice_select(Vec::new(), window, cx, |wizard, option, window, cx| {
                match option {
                    PresetOption::Preset(preset) => wizard.finalize.chosen = preset,
                    PresetOption::New => {
                        // The select keeps showing the chosen preset until a new one is saved.
                        let chosen = PresetOption::Preset(wizard.finalize.chosen);
                        show_choice(&wizard.finalize.select, &chosen, window, cx);
                        cx.emit(WizardEvent::NewSamplingPreset);
                    }
                }
                cx.notify();
            });
        let group = cx.new(|cx| GroupSettings::new(window, cx));
        // The step lays itself out around the settings, whose Scenario field can expand.
        let group_changed = cx.observe(&group, |_, _, cx| cx.notify());
        Self {
            select,
            chosen: DEFAULT_SAMPLING_PRESET_ID,
            problem: None,
            group,
            scroll: ScrollHandle::new(),
            _subscriptions: [subscription, group_changed],
        }
    }

    /// Lists `presets` followed by the option that opens the editor for a new one, and shows the
    /// chosen preset, which is Default once the one chosen is no longer stored.
    pub(super) fn load(&mut self, presets: &[SamplingPreset], window: &mut Window, cx: &mut App) {
        self.problem = None;
        if !presets.iter().any(|preset| preset.id == self.chosen) {
            self.chosen = DEFAULT_SAMPLING_PRESET_ID;
        }
        let options: Vec<_> = presets
            .iter()
            .map(|preset| {
                Choice::new(
                    PresetOption::Preset(preset.id),
                    preset.name.clone(),
                    new_chat_preset_selector(preset.id),
                )
            })
            .chain([Choice::new(
                PresetOption::New,
                NEW_PRESET_LABEL,
                WIZARD_NEW_PRESET_SELECTOR,
            )])
            .collect();
        self.select
            .update(cx, |select, cx| select.set_items(options, window, cx));
        self.choose(self.chosen, window, cx);
    }

    /// Says why the presets cannot be listed, which leaves the option for a new one.
    pub(super) fn fail(&mut self, reason: String, window: &mut Window, cx: &mut App) {
        self.load(&[], window, cx);
        self.problem = Some(reason.into());
    }

    /// Shows the preset `id` as the chosen one.
    pub(super) fn choose(&mut self, id: Uuid, window: &mut Window, cx: &mut App) {
        self.chosen = id;
        show_choice(&self.select, &PresetOption::Preset(id), window, cx);
    }

    fn focus(&self, cx: &App) -> FocusHandle {
        self.select.read(cx).focus_handle(cx)
    }
}

impl NewChatWizard {
    /// The sampling preset the new chat will use.
    pub fn sampling_preset(&self) -> Uuid {
        self.finalize.chosen
    }

    /// The settings of the group being created, which the step shows once two or more
    /// characters are chosen.
    pub fn group_settings(&self) -> &Entity<GroupSettings> {
        &self.finalize.group
    }

    /// Whether the group's Scenario field is expanded over the rest of the step.
    fn scenario_expanded(&self, cx: &App) -> bool {
        self.character.cast.is_group() && self.finalize.group.read(cx).is_expanded(cx)
    }

    /// The control the step starts on.
    pub(super) fn finalize_focus(&self, cx: &App) -> FocusHandle {
        if self.scenario_expanded(cx) {
            self.finalize.group.read(cx).scenario_focus(cx)
        } else {
            self.finalize.focus(cx)
        }
    }

    /// Gives the group's settings the chosen characters, which the step is about to show.
    pub(super) fn prepare_finalize(&mut self, cx: &mut Context<Self>) {
        let cast = &self.character.cast;
        if !cast.is_group() {
            return;
        }
        self.finalize
            .group
            .update(cx, |group, cx| group.set_members(cast.members(), cx));
    }

    fn preset_section(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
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
            .flex_shrink_0()
            .items_start()
            .gap(LABEL_GAP)
            .child(section_label(PRESET_LABEL, cx))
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

    pub(super) fn finalize_body(&self, cx: &Context<Self>) -> Div {
        let group = self
            .character
            .cast
            .is_group()
            .then(|| self.finalize.group.clone());
        if self.scenario_expanded(cx) {
            return room().p(PADDING).children(group);
        }
        let content = v_flex()
            .p(PADDING)
            .gap(SECTION_GAP)
            .child(self.preset_section(cx))
            .children(group);
        page("new-chat-finalize", &self.finalize.scroll, content)
    }
}

#[cfg(test)]
mod tests {
    use super::{Emphasis, Subject, summary_runs};

    #[test]
    fn the_summary_makes_the_names_stand_out_and_says_when_there_is_no_persona() {
        assert_eq!(
            summary_runs(Subject::Character("Mira"), Some("Wanderer")),
            [
                ("Creating a session with ".into(), Emphasis::Plain),
                ("Mira".into(), Emphasis::Cast),
                (" as ".into(), Emphasis::Plain),
                ("Wanderer".into(), Emphasis::Persona),
            ]
        );
        assert_eq!(
            summary_runs(Subject::Group { members: 3 }, None),
            [
                ("Creating a group chat with ".into(), Emphasis::Plain),
                ("3 characters".into(), Emphasis::Cast),
                (" without a persona".into(), Emphasis::Plain),
            ]
        );
    }
}
