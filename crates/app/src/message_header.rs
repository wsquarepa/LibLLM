//! What the header over a message says: who it is from, whose portrait goes with the name, and
//! when it was sent.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use adamantine_core::character::CharacterId;
use adamantine_core::persona::PersonaId;
use adamantine_core::session::{Role, Session};
use adamantine_core::text::error_chain;
use adamantine_storage::DbError;
use adamantine_storage::db::{Database, ResolvedCharacter};
use adamantine_storage::search::SearchHit;
use chrono::{DateTime, Local, TimeZone};

use crate::prompt::{RoleNames, persona_name};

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
    /// Whether the solo character is a deleted character, whose name fills no placeholder.
    character_deleted: bool,
    /// The characters that messages record as their speaker, live or deleted, by id.
    speakers: BTreeMap<CharacterId, ResolvedCharacter>,
    /// A group's members in cast order, each with its stored name; empty for a session that is
    /// not a group.
    cast: Vec<Member<CharacterId>>,
    /// The members of `cast` that are deleted characters, which only a group stored before a
    /// deletion left every cast can hold.
    deleted_cast: BTreeSet<CharacterId>,
}

impl MessageAuthors {
    /// The authors of `session`'s messages, on every branch. A character is named by the name
    /// stored for it, live or deleted, and a persona that no longer exists as the unnamed user.
    /// Errors when a name or persona cannot be read.
    pub fn of(session: &Session, db: &Database) -> Result<Self, DbError> {
        let speakers = session
            .tree
            .nodes()
            .iter()
            .filter_map(|node| node.message.speaker.as_ref());
        Self::with_speakers(session, speakers, db)
    }

    /// The authors of `session`'s messages that record a speaker among `recorded`, as
    /// [`Self::of`] names them, from its persona, character and cast alone: its message tree is
    /// never read, so it may be one that [`Database::load_session_cast`] read. Errors as
    /// [`Self::of`] does.
    pub fn with_speakers<'a>(
        session: &Session,
        recorded: impl IntoIterator<Item = &'a CharacterId>,
        db: &Database,
    ) -> Result<Self, DbError> {
        let persona = match session.persona.as_ref() {
            Some(id) => Some(Member {
                id: id.clone(),
                name: persona_name(session, Some(db))?,
            }),
            None => None,
        };
        let (character, character_deleted) = match session.character.as_ref() {
            Some(id) => {
                let resolved = db.resolve_character(id)?;
                (
                    Some(Member {
                        id: id.clone(),
                        name: resolved.name,
                    }),
                    resolved.deleted,
                )
            }
            None => (None, false),
        };
        let mut speakers = BTreeMap::new();
        for id in recorded {
            if !speakers.contains_key(id) {
                speakers.insert(id.clone(), db.resolve_character(id)?);
            }
        }
        let mut cast = Vec::new();
        let mut deleted_cast = BTreeSet::new();
        if session.is_group() {
            for member in &session.characters {
                let resolved = match speakers.get(&member.id) {
                    Some(speaker) => speaker.clone(),
                    None => db.resolve_character(&member.id)?,
                };
                if resolved.deleted {
                    deleted_cast.insert(member.id.clone());
                }
                cast.push(Member {
                    id: member.id.clone(),
                    name: resolved.name,
                });
            }
        }
        Ok(Self {
            persona,
            character,
            character_deleted,
            speakers,
            cast,
            deleted_cast,
        })
    }

    /// Records that the live character `id` is named `name`, for a reply it starts before the
    /// session is read again.
    pub fn add_speaker(&mut self, id: CharacterId, name: String) {
        self.speakers.insert(
            id,
            ResolvedCharacter {
                name,
                deleted: false,
            },
        );
    }

    /// Where `id` stands in the group's current cast, counting from 0. `None` outside a group
    /// and for a character no longer in its cast.
    pub fn cast_position(&self, id: &CharacterId) -> Option<usize> {
        self.cast.iter().position(|member| member.id == *id)
    }

    /// A group's members in cast order, each with the name stored for it, live or deleted. Empty
    /// for a session that is not a group.
    pub fn cast_members(&self) -> Vec<(&CharacterId, &str)> {
        self.cast
            .iter()
            .map(|member| (&member.id, member.name.as_str()))
            .collect()
    }

    /// Whether the cast member `id` is a deleted character.
    pub fn is_deleted_member(&self, id: &CharacterId) -> bool {
        self.deleted_cast.contains(id)
    }

    /// The name stored for the solo character, live or deleted. `None` for a session without one.
    pub fn character_name(&self) -> Option<&str> {
        self.character
            .as_ref()
            .map(|character| character.name.as_str())
    }

    /// The name of the session's persona. `None` for a session without one.
    pub fn persona_name(&self) -> Option<&str> {
        self.persona.as_ref().map(|persona| persona.name.as_str())
    }

    /// The names that fill `{{char}}` and `{{user}}` in a message of `role` recording `speaker`,
    /// from the names read here. Outside a group they are the session's, as [`RoleNames::of`]
    /// reads them: `None` for a session with no character or with a deleted character. In a
    /// group `{{user}}` is the persona everywhere, and `{{char}}` is the reply's own live
    /// speaker, left as typed in every other message.
    pub fn role_names(&self, role: Role, speaker: Option<&CharacterId>) -> Option<RoleNames> {
        if self.cast.is_empty() {
            return self.session_names();
        }
        let speaker = speaker
            .filter(|_| role == Role::Assistant)
            .and_then(|id| self.speakers.get(id))
            .filter(|speaker| !speaker.deleted);
        Some(match speaker {
            Some(speaker) => RoleNames::new(&speaker.name, self.user_name()),
            None => RoleNames::without_character(self.user_name()),
        })
    }

    fn session_names(&self) -> Option<RoleNames> {
        if self.character_deleted {
            return None;
        }
        let character = self.character.as_ref()?;
        Some(RoleNames::new(&character.name, self.user_name()))
    }

    fn user_name(&self) -> &str {
        self.persona
            .as_ref()
            .map_or(role_name(Role::User), |persona| persona.name.as_str())
    }

    /// Who a message of `role` is from. `speaker` is the character a reply records as having
    /// written it, which a group chat's replies do; without one a reply is the solo
    /// character's. A speaker none of the session's messages records goes by the role's name.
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
                    name: self
                        .speakers
                        .get(id)
                        .map_or(role_name(role), |speaker| speaker.name.as_str()),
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

/// A message search hit with the name of who its message is from.
#[derive(Clone, Debug)]
pub struct AuthoredHit {
    pub hit: SearchHit,
    /// The name the message's header shows, as [`MessageAuthors::author`] gives it.
    pub author: String,
}

/// `hits`, in the same order, each with its author. Each session among them is read once, its
/// persona, character and cast only, never its message tree, so naming a full page of hits costs
/// a small read per session and per name. Errors with [`DbError::SessionNotFound`] for a hit's session
/// that is no longer stored, and as [`MessageAuthors::of`] does when a name or persona cannot be
/// read.
pub fn authored_hits(db: &Database, hits: Vec<SearchHit>) -> Result<Vec<AuthoredHit>, DbError> {
    let mut speakers: HashMap<&str, Vec<&CharacterId>> = HashMap::new();
    for hit in &hits {
        speakers
            .entry(&hit.session_id)
            .or_default()
            .extend(hit.speaker.as_ref());
    }
    let mut authors = HashMap::with_capacity(speakers.len());
    for (session_id, spoken) in speakers {
        let session = db.load_session_cast(session_id)?;
        authors.insert(
            session_id.to_owned(),
            MessageAuthors::with_speakers(&session, spoken, db)?,
        );
    }
    Ok(hits
        .into_iter()
        .map(|hit| {
            let author = authors[&hit.session_id]
                .author(hit.role, hit.speaker.as_ref())
                .name
                .to_owned();
            AuthoredHit { hit, author }
        })
        .collect())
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
    use crate::characters::tests::import_card;
    use adamantine_core::group_chat::CharacterAttachment;
    use adamantine_core::session::Message;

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
        let (_dir, db) = crate::characters::tests::database();
        let authors = MessageAuthors::of(&Session::default(), &db).unwrap();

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
    fn a_group_names_its_whole_cast_in_order_even_members_who_never_spoke() {
        let (_dir, db) = crate::characters::tests::database();
        let ada = import_card(&db, "Ada", "", "");
        let bob = import_card(&db, "Bob", "", "");
        let session = Session {
            characters: vec![
                CharacterAttachment::new(bob.clone()),
                CharacterAttachment::new(ada.clone()),
            ],
            ..Session::default()
        };

        let authors = MessageAuthors::of(&session, &db).unwrap();

        assert_eq!(authors.cast_members(), [(&bob, "Bob"), (&ada, "Ada")]);
    }

    #[test]
    fn a_one_character_session_has_no_cast() {
        let (_dir, db) = crate::characters::tests::database();
        let ada = import_card(&db, "Ada", "", "");
        let session = Session {
            character: Some(ada),
            ..Session::default()
        };

        let authors = MessageAuthors::of(&session, &db).unwrap();

        assert!(authors.cast_members().is_empty());
    }

    #[test]
    fn a_recorded_speaker_is_the_author_of_a_reply_rather_than_the_solo_character() {
        let (_dir, db) = crate::characters::tests::database();
        let ada = import_card(&db, "Ada", "", "");
        let bob = import_card(&db, "Bob", "", "");
        let mut session = Session {
            character: Some(ada.clone()),
            ..Session::default()
        };
        let mut reply = Message::new(Role::Assistant, "Hello".to_owned());
        reply.speaker = Some(bob.clone());
        session.tree.push(None, reply);
        let authors = MessageAuthors::of(&session, &db).unwrap();

        assert_eq!(
            authors.author(Role::Assistant, Some(&bob)),
            Author {
                name: "Bob",
                portrait: Some(PortraitOf::Character(&bob))
            }
        );
        assert_eq!(
            authors.author(Role::Assistant, None),
            Author {
                name: "Ada",
                portrait: Some(PortraitOf::Character(&ada))
            }
        );
    }
}
