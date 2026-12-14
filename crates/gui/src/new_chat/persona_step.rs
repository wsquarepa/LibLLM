//! Step 2: "No persona" and the stored personas to choose one from, with the config's default
//! preselected.

use adamantine_app::characters::LibraryEntry;
use adamantine_core::persona::PersonaId;
use gpui::{App, AppContext as _, Context, Entity, SharedString, Subscription, Window};

use super::NewChatWizard;
use super::picker::{CardId, CardPicker, PickerWords};
use crate::library::{CardKind, portrait_entries};
use crate::portrait::PortraitId;

const WORDS: PickerWords = PickerWords {
    kind: CardKind::Persona,
    search: "Search personas",
    description: "PERSONA",
    this_card: "This persona",
    nothing_listed: "No persona to show",
};
pub(super) const WITHOUT_LABEL: &str = "No persona";
pub(super) const WITHOUT_DESCRIPTION: &str = "The session starts without a persona.";

/// The persona chosen for the new chat.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PersonaPick {
    /// Nothing yet, because the default one cannot be used.
    Undecided,
    /// The chat has no persona.
    Without,
    Persona(PersonaId),
}

impl PersonaPick {
    /// The card picked, if one is.
    fn card(&self) -> Option<CardId> {
        match self {
            Self::Undecided => None,
            Self::Without => Some(None),
            Self::Persona(id) => Some(Some(PortraitId::Persona(id.clone()))),
        }
    }
}

/// What to say when the config's `default_persona` names no stored persona.
pub(crate) fn missing_default_persona(default: &PersonaId) -> String {
    format!(
        "default_persona \"{default}\" in config.toml names no stored persona; \
         import it or change the setting"
    )
}

/// What the step starts on: the default persona, or none without a default. A default that is
/// not stored, whose `name` is then `None`, or that cannot be read for the reason in `problem`
/// leaves the choice open and says why.
fn preselected(
    default: Option<&PersonaId>,
    name: Option<&str>,
    problem: Option<&str>,
) -> (PersonaPick, Option<SharedString>) {
    let problem = match (default, name, problem) {
        (None, _, _) => return (PersonaPick::Without, None),
        (Some(default), Some(_), None) => return (PersonaPick::Persona(default.clone()), None),
        (Some(default), None, _) => missing_default_persona(default),
        (Some(_), Some(name), Some(problem)) => {
            format!("The default persona \"{name}\" cannot be read: {problem}")
        }
    };
    (PersonaPick::Undecided, Some(problem.into()))
}

pub(super) struct PersonaStep {
    pub(super) picker: Entity<CardPicker>,
    default: Option<PersonaId>,
    pub(super) pick: PersonaPick,
    /// Why the default persona is not preselected, until another choice is made.
    pub(super) problem: Option<SharedString>,
    _picked: Subscription,
}

impl PersonaStep {
    pub(super) fn new(
        default: Option<PersonaId>,
        window: &mut Window,
        cx: &mut Context<NewChatWizard>,
    ) -> Self {
        let mark = default.clone().map(PortraitId::Persona);
        let picker = cx.new(|cx| CardPicker::new(&WORDS, mark, window, cx));
        let picked = cx.subscribe(&picker, NewChatWizard::picker_event);
        Self {
            picker,
            default,
            pick: PersonaPick::Undecided,
            problem: None,
            _picked: picked,
        }
    }

    /// Picks the default persona of those listed.
    pub(super) fn preselect(&mut self, cx: &mut Context<NewChatWizard>) {
        let card = self.default.clone().map(PortraitId::Persona);
        let picker = self.picker.read(cx);
        let name = picker.card(&card).map(|card| card.name.as_str());
        let (pick, problem) = preselected(self.default.as_ref(), name, picker.problem(&card));
        self.problem = problem;
        self.show_pick(pick, cx);
    }

    /// Picks `pick`, as the user did.
    pub(super) fn choose(&mut self, pick: PersonaPick, cx: &mut Context<NewChatWizard>) {
        self.problem = None;
        self.show_pick(pick, cx);
    }

    fn show_pick(&mut self, pick: PersonaPick, cx: &mut Context<NewChatWizard>) {
        let card = pick.card();
        self.pick = pick;
        self.picker.update(cx, |picker, cx| {
            picker.show_chosen(card.clone().into_iter().collect(), card, cx);
        });
        cx.notify();
    }

    /// Lists "No persona" and then `personas`, which the store holds by now. A picked persona that
    /// is gone leaves the choice open.
    pub(super) fn list(
        &mut self,
        personas: Vec<LibraryEntry<PersonaId>>,
        cx: &mut Context<NewChatWizard>,
    ) {
        let picked_is_gone = match &self.pick {
            PersonaPick::Persona(id) => !personas.iter().any(|persona| persona.id == *id),
            PersonaPick::Undecided | PersonaPick::Without => false,
        };
        let without = LibraryEntry {
            id: None,
            name: WITHOUT_LABEL.to_owned(),
            chat_count: 0,
            about: None,
            first_message: None,
            picture_key: None,
        };
        let cards = std::iter::once(without)
            .chain(portrait_entries(personas))
            .collect();
        self.picker.update(cx, |picker, cx| picker.list(cards, cx));
        if picked_is_gone {
            self.show_pick(PersonaPick::Undecided, cx);
        }
    }

    /// The name of the chosen persona, or `None` without one.
    pub(super) fn chosen_name<'a>(&self, cx: &'a App) -> Option<&'a str> {
        let chosen = self.pick.card()?;
        chosen.as_ref()?;
        let card = self.picker.read(cx).card(&chosen)?;
        Some(&card.name)
    }
}

impl NewChatWizard {
    pub fn persona(&self) -> &PersonaPick {
        &self.persona.pick
    }
}

#[cfg(test)]
mod tests {
    use adamantine_core::persona::PersonaId;

    use super::{PersonaPick, preselected};

    #[test]
    fn only_a_readable_default_is_preselected_and_any_other_default_says_why() {
        let ada = PersonaId::generate();

        assert_eq!(
            preselected(None, Some("No persona"), None),
            (PersonaPick::Without, None)
        );
        assert_eq!(
            preselected(Some(&ada), Some("Ada"), None),
            (PersonaPick::Persona(ada.clone()), None)
        );
        let (pick, problem) = preselected(Some(&ada), Some("Ada"), Some("bad text"));
        assert_eq!(pick, PersonaPick::Undecided);
        assert_eq!(
            problem.as_deref(),
            Some("The default persona \"Ada\" cannot be read: bad text")
        );
        let (pick, problem) = preselected(Some(&ada), None, None);
        assert_eq!(pick, PersonaPick::Undecided);
        assert!(problem.is_some_and(|problem| problem.contains(&ada.to_string())));
    }
}
