//! What the header over a message says: who it is from, whose portrait goes with the name, and
//! when it was sent.

use std::collections::BTreeMap;

use adamantine_core::character::CharacterId;
use adamantine_core::persona::PersonaId;
use adamantine_core::session::{Role, Session};
use adamantine_core::text::error_chain;
use adamantine_storage::DbError;
use adamantine_storage::db::Database;
use chrono::{DateTime, Local, TimeZone};

use crate::prompt::{RoleNames, character_display_name, persona_name};

/// The name a message of `role` goes by when nobody is known to have written it: a message from
/// a session's user who has no persona, a reply no character is known to have written, or a
/// system or summary message, which nobody writes.
pub fn role_name(role: Role) -> &'static str {
    match role {
        Role::User => "User",
        Role::Assistant => "Assistant",
        Role::System => "System",
        Role::Summary => "Summary",
    }
}

/// Whose stored picture is a message's portrait.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PortraitOf<'a> {
    Character(&'a CharacterId),
    Persona(&'a PersonaId),
}

/// Who one message is from. A portrait of nobody is drawn from the name alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Author<'a> {
    pub name: &'a str,
    pub portrait: Option<PortraitOf<'a>>,
}

/// A stored character or persona, by id and the name it gives.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Member<Id> {
    id: Id,
    name: String,
}

/// The names behind a session's message headers. The default knows nobody, so every message is
/// named by its role.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MessageAuthors {
    persona: Option<Member<PersonaId>>,
    /// The solo character.
    character: Option<Member<CharacterId>>,
    /// The names of the characters that messages record as their speaker.
    speakers: BTreeMap<CharacterId, String>,
}

impl MessageAuthors {
    /// The authors of `session`'s messages, on every branch. A card that no longer exists is
    /// named by its slug and a persona that no longer exists as the unnamed user. Errors when a
    /// card or persona exists but cannot be read.
    pub fn of(session: &Session, db: Option<&Database>) -> Result<Self, DbError> {
        let persona = match session.persona.as_ref() {
            Some(id) => Some(Member {
                id: id.clone(),
                name: persona_name(session, db)?,
            }),
            None => None,
        };
        let character = match session.character.as_ref() {
            Some(id) => Some(Member {
                id: id.clone(),
                name: character_display_name(id, db)?,
            }),
            None => None,
        };
        let mut speakers = BTreeMap::new();
        for node in session.tree.nodes() {
            if let Some(id) = node.message.speaker.as_ref()
                && !speakers.contains_key(id)
            {
                speakers.insert(id.clone(), character_display_name(id, db)?);
            }
        }
        Ok(Self {
            persona,
            character,
            speakers,
        })
    }

    /// The names that fill `{{char}}` and `{{user}}`, as [`RoleNames::of`] reads them, from the
    /// names read here: `None` for a session with no character.
    pub fn role_names(&self) -> Option<RoleNames> {
        let character = self.character.as_ref()?;
        let user = self
            .persona
            .as_ref()
            .map_or(role_name(Role::User), |persona| persona.name.as_str());
        Some(RoleNames::new(&character.name, user))
    }

    /// Who a message of `role` is from. `speaker` is the character a reply records as having
    /// written it, which a group chat's replies do; without one a reply is the solo
    /// character's.
    pub fn author<'a>(&'a self, role: Role, speaker: Option<&'a CharacterId>) -> Author<'a> {
        let unknown = |name| Author {
            name,
            portrait: None,
        };
        match role {
            Role::User => self.persona.as_ref().map_or_else(
                || unknown(role_name(role)),
                |persona| Author {
                    name: &persona.name,
                    portrait: Some(PortraitOf::Persona(&persona.id)),
                },
            ),
            Role::Assistant => match speaker {
                Some(id) => Author {
                    name: self.speakers.get(id).map_or(id.as_slug(), String::as_str),
                    portrait: Some(PortraitOf::Character(id)),
                },
                None => self.character.as_ref().map_or_else(
                    || unknown(role_name(role)),
                    |character| Author {
                        name: &character.name,
                        portrait: Some(PortraitOf::Character(&character.id)),
                    },
                ),
            },
            Role::System | Role::Summary => unknown(role_name(role)),
        }
    }
}

/// When a message stored with the RFC 3339 `timestamp` was sent, in local time: the time of day
/// for one sent today, and the date before it otherwise. A timestamp that cannot be read is
/// logged and shown as stored.
pub fn sent_label(timestamp: &str) -> String {
    sent_label_at(timestamp, &Local::now()).unwrap_or_else(|error| {
        tracing::debug!(timestamp, error = %error_chain(&error), "message_header.unparseable_timestamp");
        timestamp.to_owned()
    })
}

fn sent_label_at<Tz>(timestamp: &str, now: &DateTime<Tz>) -> Result<String, chrono::ParseError>
where
    Tz: TimeZone,
    Tz::Offset: std::fmt::Display,
{
    let sent = DateTime::parse_from_rfc3339(timestamp)?.with_timezone(&now.timezone());
    let format = if sent.date_naive() == now.date_naive() {
        "%H:%M"
    } else {
        "%Y-%m-%d %H:%M"
    };
    Ok(sent.format(format).to_string())
}

#[cfg(test)]
mod tests {
    use chrono::FixedOffset;

    use super::*;
    use adamantine_core::character::CharacterId;

    fn two_hours_east(timestamp: &str) -> DateTime<FixedOffset> {
        DateTime::parse_from_rfc3339(timestamp)
            .unwrap()
            .with_timezone(&FixedOffset::east_opt(2 * 60 * 60).unwrap())
    }

    #[test]
    fn a_message_sent_today_shows_its_local_time_and_an_older_one_its_date_too() {
        let now = two_hours_east("2026-03-04T20:00:00Z");

        assert_eq!(
            sent_label_at("2026-03-04T07:05:00Z", &now).unwrap(),
            "09:05"
        );
        assert_eq!(
            sent_label_at("2026-03-03T07:05:00Z", &now).unwrap(),
            "2026-03-03 09:05"
        );
    }

    #[test]
    fn today_is_the_local_day_and_not_the_day_in_utc() {
        let now = two_hours_east("2026-03-04T01:00:00Z");

        assert_eq!(
            sent_label_at("2026-03-03T23:30:00Z", &now).unwrap(),
            "01:30"
        );
    }

    #[test]
    fn a_timestamp_that_cannot_be_read_is_shown_as_stored() {
        assert_eq!(sent_label("yesterday"), "yesterday");
    }

    #[test]
    fn a_session_with_nobody_names_each_message_by_its_role() {
        let authors = MessageAuthors::of(&Session::default(), None).unwrap();

        for (role, name) in [
            (Role::User, "User"),
            (Role::Assistant, "Assistant"),
            (Role::System, "System"),
            (Role::Summary, "Summary"),
        ] {
            assert_eq!(
                authors.author(role, None),
                Author {
                    name,
                    portrait: None
                }
            );
        }
    }

    #[test]
    fn a_recorded_speaker_is_the_author_of_a_reply_rather_than_the_solo_character() {
        let session = Session {
            character: Some(CharacterId::from_slug("ada")),
            ..Session::default()
        };
        let authors = MessageAuthors::of(&session, None).unwrap();

        assert_eq!(
            authors.author(Role::Assistant, Some(&CharacterId::from_slug("bob"))),
            Author {
                name: "bob",
                portrait: Some(PortraitOf::Character(&CharacterId::from_slug("bob")))
            }
        );
        assert_eq!(
            authors.author(Role::Assistant, None),
            Author {
                name: "ada",
                portrait: Some(PortraitOf::Character(&CharacterId::from_slug("ada")))
            }
        );
    }
}
