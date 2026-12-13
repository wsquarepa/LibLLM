//! The docked banner about the Server template: the loaded model's chat template matches an
//! instruct preset other than the one in use, is closest to one, or matches none. The owner
//! decides what it says and acts on its buttons.

use std::ops::Range;

use adamantine_app::server_template::{Suggestion, TemplateSuggestion};
use gpui::{
    Context, Div, FontWeight, HighlightStyle, ParentElement as _, SharedString, Styled as _,
    StyledText,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::h_flex;

use super::dock::{BANNER_GAP, banner, banner_button};
use super::{
    ChatView, ChatViewEvent, TEMPLATE_COMPARE_SELECTOR, TEMPLATE_DISMISS_SELECTOR,
    TEMPLATE_OPEN_PRESETS_SELECTOR, TEMPLATE_SWITCH_SELECTOR,
};

const COMPARE_LABEL: &str = "Compare";
const DISMISS_LABEL: &str = "Dismiss";
const OPEN_PRESETS_LABEL: &str = "Open instruct presets";

/// A button of the Server template banner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TemplateBannerAction {
    /// Make the suggested preset the instruct default.
    Switch,
    /// Open the suggested preset's editor.
    Compare,
    /// Remember the template so it is not offered again.
    Dismiss,
    /// Open the Library at the instruct presets.
    OpenInstructPresets,
}

/// What the banner says about `suggestion`, with the ranges of the preset names it sets in bold.
fn sentence(suggestion: &TemplateSuggestion) -> (String, Vec<Range<usize>>) {
    let mut text = String::from("The loaded model's chat template ");
    let mut bold = Vec::new();
    let mut push_bold = |text: &mut String, name: &str| {
        let start = text.len();
        text.push_str(name);
        bold.push(start..text.len());
    };
    match &suggestion.suggestion {
        Suggestion::Confident { name, .. } => {
            text.push_str("matches ");
            push_bold(&mut text, name);
        }
        Suggestion::BestGuess { name, percent, .. } => {
            text.push_str("is closest to ");
            push_bold(&mut text, name);
            text.push_str(&format!(" ({percent}% similar)"));
        }
        Suggestion::NoMatch => {
            text.push_str("matches no instruct preset.");
            return (text, bold);
        }
    }
    text.push_str("; you are using ");
    push_bold(&mut text, &suggestion.current);
    text.push('.');
    (text, bold)
}

impl ChatView {
    /// Shows `suggestion` in the docked banner of the open session, or of the next one shown;
    /// `None` takes the banner away.
    pub(crate) fn show_template_suggestion(
        &mut self,
        suggestion: Option<TemplateSuggestion>,
        cx: &mut Context<Self>,
    ) {
        self.template_suggestion = suggestion;
        cx.notify();
    }

    /// The suggestion the banner shows, or would show once a session is open.
    pub(crate) fn template_suggestion(&self) -> Option<&TemplateSuggestion> {
        self.template_suggestion.as_ref()
    }

    /// What the Server template banner says, while a session is open to show it on.
    pub fn template_banner(&self) -> Option<String> {
        self.open.session.as_ref()?;
        self.template_suggestion
            .as_ref()
            .map(|suggestion| sentence(suggestion).0)
    }

    pub(super) fn template_banner_element(&self, cx: &mut Context<Self>) -> Option<Div> {
        self.open.session.as_ref()?;
        let suggestion = self.template_suggestion.as_ref()?;
        let (text, bold) = sentence(suggestion);
        let style = HighlightStyle {
            font_weight: Some(FontWeight::BOLD),
            ..HighlightStyle::default()
        };
        let title =
            StyledText::new(text).with_highlights(bold.into_iter().map(|range| (range, style)));
        let action =
            |action| cx.listener(move |_, _, _, cx| cx.emit(ChatViewEvent::Template(action)));
        let switch_to = |name: &str| {
            banner_button(
                TEMPLATE_SWITCH_SELECTOR,
                SharedString::from(format!("Switch to {name}")),
            )
            .on_click(action(TemplateBannerAction::Switch))
        };
        // Only a confident match is the primary action: the app never steers toward a guess.
        let switch = match &suggestion.suggestion {
            Suggestion::Confident { name, .. } => Some(switch_to(name).primary()),
            Suggestion::BestGuess { name, .. } => Some(switch_to(name).outline()),
            Suggestion::NoMatch => None,
        };
        let compare = matches!(suggestion.suggestion, Suggestion::BestGuess { .. }).then(|| {
            banner_button(TEMPLATE_COMPARE_SELECTOR, COMPARE_LABEL)
                .outline()
                .on_click(action(TemplateBannerAction::Compare))
        });
        let open_presets = matches!(suggestion.suggestion, Suggestion::NoMatch).then(|| {
            banner_button(TEMPLATE_OPEN_PRESETS_SELECTOR, OPEN_PRESETS_LABEL)
                .outline()
                .on_click(action(TemplateBannerAction::OpenInstructPresets))
        });
        let dismiss = banner_button(TEMPLATE_DISMISS_SELECTOR, DISMISS_LABEL)
            .outline()
            .on_click(action(TemplateBannerAction::Dismiss));
        Some(
            banner(title, None, cx).child(
                h_flex()
                    .gap(BANNER_GAP)
                    .children(switch)
                    .children(compare)
                    .children(open_presets)
                    .child(dismiss),
            ),
        )
    }
}
