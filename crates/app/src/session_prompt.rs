//! The system prompt a session links and the author's note it carries, as the Prompt chip offers
//! and changes them.

use adamantine_core::author_note::AuthorNote;
use adamantine_core::character::{CharacterCard, CharacterId};
use adamantine_core::system_block::SystemSlot;
use adamantine_core::system_prompt::{SystemPrompt, built_in_for};
use adamantine_core::text::error_chain;
use adamantine_storage::db::Database;
use thiserror::Error;
use uuid::Uuid;

use crate::prompt::session_card;
use crate::sessions_store::SessionStoreError;

/// What fills the session's system slot, for the line the chip shows when the linked prompt is
/// not what the model reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CardSlot {
    /// The linked prompt, which no card changes.
    Linked,
    /// A group chat, where each speaker's own card may override the linked prompt.
    EachSpeaker,
    /// The one character's card, `id` named `character`, replaces the linked prompt.
    Overridden { id: CharacterId, character: String },
    /// The one character's card, `id` named `character`, uses the linked prompt through
    /// `{{original}}`.
    Extended { id: CharacterId, character: String },
    /// The one character's card exists but cannot be read, so what it does is unknown.
    Unreadable,
}

/// The largest depth an author's note can be inserted at.
pub const MAX_NOTE_DEPTH: u32 = 999;

/// The author's note of the session's character card, as the chip shows it beside the session's
/// own note.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CardNote {
    /// The session has no single card with a note.
    None,
    /// A group chat, where each speaker's own card note is added on that speaker's turn.
    EachSpeaker,
    /// The note of the one character's card, `id`.
    Card { id: CharacterId, note: AuthorNote },
    /// The session's card exists but cannot be read.
    Unreadable,
}

/// Text that is not a depth an author's note can be inserted at.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
#[error("Enter a whole number from 0 to {MAX_NOTE_DEPTH}")]
pub struct InvalidNoteDepth;

/// The depth `text` writes, a whole number from 0 to [`MAX_NOTE_DEPTH`] with surrounding
/// whitespace ignored. Errors with [`InvalidNoteDepth`] for anything else, including a sign, a
/// fraction or no digits.
pub fn parse_note_depth(text: &str) -> Result<u32, InvalidNoteDepth> {
    let text = text.trim();
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(InvalidNoteDepth);
    }
    text.parse::<u32>()
        .ok()
        .filter(|depth| *depth <= MAX_NOTE_DEPTH)
        .ok_or(InvalidNoteDepth)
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
    /// The session's own note, whose text is empty when it has none. Its depth and pin are kept
    /// either way.
    pub note: AuthorNote,
    pub card_note: CardNote,
}

/// How a single character's card `id`, if any, bears on the system slot.
fn card_slot(card: Option<(&CharacterId, &CharacterCard)>) -> CardSlot {
    let Some((id, card)) = card else {
        return CardSlot::Linked;
    };
    let (id, character) = (id.clone(), card.name.clone());
    match SystemSlot::of(Some(card), None) {
        SystemSlot::CardExtends => CardSlot::Extended { id, character },
        SystemSlot::CardOverrides => CardSlot::Overridden { id, character },
        SystemSlot::Linked | SystemSlot::RunOverride => CardSlot::Linked,
    }
}

/// The note of a single character's card `id`, if any.
fn card_note(card: Option<(&CharacterId, &CharacterCard)>) -> CardNote {
    match card {
        Some((
            id,
            CharacterCard {
                author_note: Some(note),
                ..
            },
        )) => CardNote::Card {
            id: id.clone(),
            note: note.clone(),
        },
        _ => CardNote::None,
    }
}

/// The prompts the stored session `session_id` can link, the one it links, and what its card does
/// to the system slot. A card that exists but cannot be read makes the card's slot and note
/// [`CardSlot::Unreadable`] and [`CardNote::Unreadable`], and is logged. Errors with
/// [`SessionStoreError::NotFound`] for an unknown session, and with
/// [`SessionStoreError::Storage`] when the session or a prompt cannot be read.
pub fn choices_for_session(
    db: &Database,
    session_id: &str,
) -> Result<PromptChoices, SessionStoreError> {
    let session = db.load_session_cast(session_id)?;
    let (card, card_note) = if session.is_group() {
        (CardSlot::EachSpeaker, CardNote::EachSpeaker)
    } else {
        match session_card(&session, Some(db)) {
            Ok(card) => {
                let card = session.character.as_ref().zip(card.as_ref());
                (card_slot(card), card_note(card))
            }
            Err(error) => {
                tracing::warn!(session_id, error = %error_chain(&error), "session_prompt.card_unreadable");
                (CardSlot::Unreadable, CardNote::Unreadable)
            }
        }
    };
    Ok(PromptChoices {
        prompts: db.list_system_prompts()?,
        linked: db.session_system_prompt(session_id)?.id,
        built_in: built_in_for(session.character_presence()),
        card,
        note: db.session_author_note(session_id)?,
        card_note,
    })
}

/// Stores the session's author's note: text that is empty or only whitespace is no note, and the
/// depth and pin are kept. Errors with [`SessionStoreError::NotFound`] for an unknown session.
pub fn set_note_for_session(
    db: &Database,
    session_id: &str,
    note: &AuthorNote,
) -> Result<(), SessionStoreError> {
    db.set_session_author_note(session_id, note)?;
    Ok(())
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
    use crate::characters::bind_character;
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

        let id = CharacterId::from_uuid(Uuid::new_v4());

        assert_eq!(card_slot(None), CardSlot::Linked);
        assert_eq!(card_slot(Some((&id, &blank))), CardSlot::Linked);
        assert_eq!(
            card_slot(Some((&id, &extends))),
            CardSlot::Extended {
                id: id.clone(),
                character: "Ada".to_owned()
            }
        );
        assert_eq!(
            card_slot(Some((&id, &overrides))),
            CardSlot::Overridden {
                id,
                character: "Ada".to_owned()
            }
        );
    }

    #[test]
    fn a_depth_is_a_whole_number_from_0_to_999() {
        for (text, expected) in [
            ("0", Ok(0)),
            ("4", Ok(4)),
            (" 12 ", Ok(12)),
            ("007", Ok(7)),
            ("999", Ok(999)),
            ("1000", Err(InvalidNoteDepth)),
            ("99999999999999999999", Err(InvalidNoteDepth)),
            ("", Err(InvalidNoteDepth)),
            ("  ", Err(InvalidNoteDepth)),
            ("-1", Err(InvalidNoteDepth)),
            ("+1", Err(InvalidNoteDepth)),
            ("1.5", Err(InvalidNoteDepth)),
            ("four", Err(InvalidNoteDepth)),
        ] {
            assert_eq!(parse_note_depth(text), expected, "{text:?}");
        }
    }

    #[test]
    fn a_session_reports_its_note_and_what_its_card_adds_to_it() {
        let (_dir, mut db) = database();
        let mut ada = card("");
        ada.author_note = Some(AuthorNote {
            text: "Ada is wry.".to_owned(),
            depth: 2,
            at_top: false,
        });
        let ada_id = db.insert_character(&ada).unwrap();
        db.insert_session("plain", &Session::default(), None)
            .unwrap();
        db.insert_session("solo", &Session::default(), None)
            .unwrap();
        bind_character(&mut db, "solo", &ada_id).unwrap();
        let note = AuthorNote {
            text: "Keep it short.".to_owned(),
            depth: 9,
            at_top: true,
        };
        set_note_for_session(&db, "solo", &note).unwrap();

        let plain = choices_for_session(&db, "plain").unwrap();
        let solo = choices_for_session(&db, "solo").unwrap();

        assert_eq!(plain.note.text, "");
        assert_eq!(
            plain.note.depth,
            adamantine_core::author_note::DEFAULT_DEPTH
        );
        assert_eq!(plain.card_note, CardNote::None);
        assert_eq!(solo.note, note);
        assert_eq!(
            solo.card_note,
            CardNote::Card {
                id: ada_id,
                note: ada.author_note.unwrap()
            }
        );
        assert!(matches!(
            set_note_for_session(&db, "nope", &note),
            Err(SessionStoreError::NotFound { .. })
        ));
    }

    #[test]
    fn a_card_that_cannot_be_read_degrades_only_the_card_line_and_note() {
        let (dir, mut db) = database();
        let ada_id = db.insert_character(&card("Only Ada.")).unwrap();
        db.insert_session("solo", &Session::default(), None)
            .unwrap();
        bind_character(&mut db, "solo", &ada_id).unwrap();
        rusqlite::Connection::open(dir.path().join("data.db"))
            .unwrap()
            .execute(
                "UPDATE characters SET alternate_greetings = 'not json' WHERE id = ?1",
                [ada_id.to_string()],
            )
            .unwrap();

        let solo = choices_for_session(&db, "solo").unwrap();

        assert_eq!(solo.card, CardSlot::Unreadable);
        assert_eq!(solo.card_note, CardNote::Unreadable);
        assert_eq!(solo.linked, ROLEPLAY_SYSTEM_PROMPT_ID);
        assert_eq!(solo.prompts.len(), 2);
    }

    #[test]
    fn a_session_reports_its_link_its_types_built_in_and_its_cards_effect() {
        let (_dir, mut db) = database();
        let ada_id = db.insert_character(&card("Only Ada.")).unwrap();
        let muse = Uuid::new_v4();
        db.insert_system_prompt(muse, "Muse", "Be poetic.").unwrap();
        db.insert_session("plain", &Session::default(), None)
            .unwrap();
        db.insert_session("solo", &Session::default(), None)
            .unwrap();
        bind_character(&mut db, "solo", &ada_id).unwrap();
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
                id: ada_id,
                character: "Ada".to_owned()
            }
        );
        assert!(matches!(
            choices_for_session(&db, "nope"),
            Err(SessionStoreError::NotFound { .. })
        ));
    }
}
