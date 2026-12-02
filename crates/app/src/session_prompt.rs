//! The system prompt a session links, as the Prompt chip offers and changes it.

use adamantine_core::character::CharacterCard;
use adamantine_core::system_block::SystemSlot;
use adamantine_core::system_prompt::{SystemPrompt, built_in_for};
use adamantine_storage::db::Database;
use uuid::Uuid;

use crate::prompt::session_card;
use crate::sessions_store::{SessionStoreError, open_session};

/// What fills the session's system slot, for the line the chip shows when the linked prompt is
/// not what the model reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CardSlot {
    /// The linked prompt, which no card changes.
    Linked,
    /// A group chat, where each speaker's own card may override the linked prompt.
    EachSpeaker,
    /// The one character's card replaces the linked prompt.
    Overridden { character: String },
    /// The one character's card uses the linked prompt through `{{original}}`.
    Extended { character: String },
}

/// The prompts on offer to a session, and where it stands among them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PromptChoices {
    /// Every stored prompt, the built-ins first, then by name.
    pub prompts: Vec<SystemPrompt>,
    /// The prompt the session links.
    pub linked: Uuid,
    /// The built-in of the session's type, which is what a new session of it links.
    pub built_in: Uuid,
    pub card: CardSlot,
}

/// How a single character's `card`, if any, bears on the system slot of a session that is a group
/// when `group` holds.
fn card_slot(group: bool, card: Option<&CharacterCard>) -> CardSlot {
    if group {
        return CardSlot::EachSpeaker;
    }
    let character = || card.map(|card| card.name.clone()).unwrap_or_default();
    match SystemSlot::of(card, None) {
        SystemSlot::CardExtends => CardSlot::Extended {
            character: character(),
        },
        SystemSlot::CardOverrides => CardSlot::Overridden {
            character: character(),
        },
        SystemSlot::Linked | SystemSlot::RunOverride => CardSlot::Linked,
    }
}

/// The prompts the stored session `session_id` can link, the one it links, and what its card does
/// to the system slot. Errors with [`SessionStoreError::NotFound`] for an unknown session, and
/// with [`SessionStoreError::Storage`] when a prompt or the card cannot be read.
pub fn choices_for_session(
    db: &Database,
    session_id: &str,
) -> Result<PromptChoices, SessionStoreError> {
    let session = open_session(db, session_id)?;
    let card = session_card(&session, Some(db))?;
    Ok(PromptChoices {
        prompts: db.list_system_prompts()?,
        linked: db.session_system_prompt(session_id)?.id,
        built_in: built_in_for(session.has_character()),
        card: card_slot(session.is_group(), card.as_ref()),
    })
}

/// Links the stored session to the prompt `prompt_id`. Errors with
/// [`SessionStoreError::NotFound`] for an unknown session, and with
/// [`SessionStoreError::Storage`] for an unknown prompt.
pub fn set_for_session(
    db: &Database,
    session_id: &str,
    prompt_id: Uuid,
) -> Result<(), SessionStoreError> {
    db.set_session_system_prompt(session_id, prompt_id)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use adamantine_core::session::Session;
    use adamantine_core::system_prompt::{ASSISTANT_SYSTEM_PROMPT_ID, ROLEPLAY_SYSTEM_PROMPT_ID};

    use super::*;
    use crate::characters::set_session_character;
    use crate::characters::tests::database;

    fn card(system_prompt: &str) -> CharacterCard {
        CharacterCard {
            name: "Ada".to_owned(),
            system_prompt: system_prompt.to_owned(),
            ..CharacterCard::default()
        }
    }

    #[test]
    fn a_cards_system_prompt_extends_or_overrides_the_slot_only_when_it_has_text() {
        let blank = card(" \n");
        let extends = card("{{original}} Stay Ada.");
        let overrides = card("Only Ada.");

        assert_eq!(card_slot(false, None), CardSlot::Linked);
        assert_eq!(card_slot(false, Some(&blank)), CardSlot::Linked);
        assert_eq!(
            card_slot(false, Some(&extends)),
            CardSlot::Extended {
                character: "Ada".to_owned()
            }
        );
        assert_eq!(
            card_slot(false, Some(&overrides)),
            CardSlot::Overridden {
                character: "Ada".to_owned()
            }
        );
        assert_eq!(card_slot(true, Some(&overrides)), CardSlot::EachSpeaker);
    }

    #[test]
    fn a_session_reports_its_link_its_types_built_in_and_its_cards_effect() {
        let (_dir, mut db) = database();
        db.insert_character("ada", &card("Only Ada.")).unwrap();
        let muse = Uuid::new_v4();
        db.insert_system_prompt(muse, "Muse", "Be poetic.").unwrap();
        db.insert_session("plain", &Session::default()).unwrap();
        db.insert_session("solo", &Session::default()).unwrap();
        set_session_character(&mut db, "solo", Some("ada")).unwrap();
        set_for_session(&db, "plain", muse).unwrap();

        let plain = choices_for_session(&db, "plain").unwrap();
        let solo = choices_for_session(&db, "solo").unwrap();

        assert_eq!(plain.linked, muse);
        assert_eq!(plain.built_in, ASSISTANT_SYSTEM_PROMPT_ID);
        assert_eq!(plain.card, CardSlot::Linked);
        let names: Vec<&str> = plain.prompts.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["Assistant", "Roleplay", "Muse"]);
        assert_eq!(solo.linked, ROLEPLAY_SYSTEM_PROMPT_ID);
        assert_eq!(solo.built_in, ROLEPLAY_SYSTEM_PROMPT_ID);
        assert_eq!(
            solo.card,
            CardSlot::Overridden {
                character: "Ada".to_owned()
            }
        );
        assert!(matches!(
            choices_for_session(&db, "nope"),
            Err(SessionStoreError::NotFound { .. })
        ));
    }
}
