//! Session metadata, group state, and sidebar entries.

use std::collections::HashMap;

use adamantine_core::character::CharacterCard;
use adamantine_core::persona::PersonaFile;
use adamantine_core::session::{MessageTree, SaveMode, Session, SessionEntry};
use adamantine_storage::DbError;
use adamantine_storage::db::Database;
use adamantine_storage::error::optional;

/// Builds a sidebar-style display label for a group session, using card display names
/// when available and falling back to attachment slugs.
pub fn group_display_name(session: &Session, cards: &HashMap<String, CharacterCard>) -> String {
    let names: Vec<String> = session
        .characters
        .iter()
        .map(|c| {
            cards
                .get(&c.slug)
                .map(|card| card.name.clone())
                .unwrap_or_else(|| c.slug.clone())
        })
        .collect();
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    if refs.len() <= 3 {
        refs.join(", ")
    } else {
        format!(
            "{}, {}, {}, +{} more",
            refs[0],
            refs[1],
            refs[2],
            refs.len() - 3,
        )
    }
}

/// Predicts which character would speak next given the current session state. Uses the
/// HSR-style action-value ordering (lower AV = sooner). Among ties, prefers the lowest
/// attach index.
pub fn predict_next_speaker(
    session: &Session,
    cards: &HashMap<String, CharacterCard>,
) -> Option<String> {
    let chars = &session.characters;
    if chars.len() < 2 {
        return None;
    }
    let (idx, _) = chars
        .iter()
        .enumerate()
        .filter(|(_, c)| !c.spoke_this_round)
        .map(|(i, c)| (i, c.action_points))
        .min_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))?;
    let slug = chars[idx].slug.as_str();
    let name = cards
        .get(slug)
        .map(|c| c.name.clone())
        .unwrap_or_else(|| slug.to_owned());
    Some(name)
}

/// The session's persona, or `None` when it has none, there is no database, or the persona no
/// longer exists. A persona that exists but cannot be read is the error.
pub fn load_active_persona(
    session: &Session,
    db: Option<&Database>,
) -> Result<Option<PersonaFile>, DbError> {
    match (session.persona.as_deref(), db) {
        (Some(slug), Some(db)) => optional(db.load_persona(slug)),
        _ => Ok(None),
    }
}

pub fn load_character_cards(
    session: &Session,
    db: Option<&Database>,
) -> HashMap<String, CharacterCard> {
    let Some(db) = db else { return HashMap::new() };
    session
        .characters
        .iter()
        .filter_map(|attachment| {
            db.load_character(&attachment.slug)
                .ok()
                .map(|card| (attachment.slug.clone(), card))
        })
        .collect()
}

/// The author's note of the session's character card, or `None` when the session has no
/// character, there is no database, the card no longer exists or has no note. A card that exists
/// but cannot be read is the error.
pub fn load_active_card_author_note(
    session: &Session,
    db: Option<&Database>,
) -> Result<Option<adamantine_core::author_note::AuthorNote>, DbError> {
    let (Some(name), Some(db)) = (session.character.as_deref(), db) else {
        return Ok(None);
    };
    let card = optional(db.load_character(&adamantine_core::character::slugify(name)))?;
    Ok(card.and_then(|card| card.author_note))
}

/// Cancels provisional group creation by resetting the session's group fields and message tree.
pub fn roll_back_provisional_group(session: &mut Session) {
    session.tree = MessageTree::new();
    session.characters.clear();
    session.chat_mode = adamantine_core::group_chat::ChatMode::default();
    session.scenario = None;
}

pub fn ensure_builtin_prompts(save_mode: &SaveMode, db: Option<&adamantine_storage::db::Database>) {
    match save_mode {
        SaveMode::Database { .. } => {
            if let Some(db) = db
                && let Err(e) = db.ensure_builtin_prompts()
            {
                tracing::warn!(phase = "ensure_builtins", error = %e, "maintenance.warning");
            }
        }
        SaveMode::None | SaveMode::PendingPasskey { .. } => {}
    }
}

pub fn new_chat_entry() -> SessionEntry {
    SessionEntry {
        id: String::new(),
        display_name: "+ New Chat".to_owned(),
        message_count: None,
        updated_at: None,
        sidebar_label: "+ New Chat".to_owned(),
        sidebar_preview: None,
        is_new_chat: true,
    }
}

/// Formats an RFC 3339 timestamp as an age relative to `now`: `1d`, `2h`, `5m`, or `now`.
/// Returns `None` when the timestamp cannot be parsed.
pub(crate) fn format_relative_age(timestamp: &str, now: time::OffsetDateTime) -> Option<String> {
    let parsed =
        time::OffsetDateTime::parse(timestamp, &time::format_description::well_known::Rfc3339)
            .ok()?;
    let diff = now - parsed;
    Some(if diff.whole_days() > 0 {
        format!("{}d", diff.whole_days())
    } else if diff.whole_hours() > 0 {
        format!("{}h", diff.whole_hours())
    } else if diff.whole_minutes() > 0 {
        format!("{}m", diff.whole_minutes())
    } else {
        "now".to_owned()
    })
}

pub fn prepare_sidebar_entries(entries: &mut [SessionEntry]) {
    let now = time::OffsetDateTime::now_utc();
    for entry in entries.iter_mut() {
        if entry.is_new_chat {
            entry.sidebar_label.clone_from(&entry.display_name);
            entry.sidebar_preview = None;
            continue;
        }

        let age = entry
            .updated_at
            .as_deref()
            .and_then(|ts| format_relative_age(ts, now))
            .unwrap_or_else(|| {
                tracing::warn!(
                    entry_id = %entry.id,
                    updated_at = ?entry.updated_at,
                    "sidebar: unparseable updated_at timestamp"
                );
                "?".to_owned()
            });
        let count = entry.message_count.unwrap_or(0);
        entry.sidebar_label = format!("{age} • {}", entry.display_name);
        entry.sidebar_preview = Some(format!("  {count} messages"));
    }
}

pub fn refresh_sidebar(
    session: &Session,
    save_mode: &SaveMode,
    db: Option<&Database>,
    cards: &HashMap<String, CharacterCard>,
) -> Vec<SessionEntry> {
    let mut sessions = discover_sidebar_sessions(save_mode, db);
    if let Some(cid) = save_mode.id()
        && let Some(current_entry) = sessions.iter_mut().find(|e| e.id == cid)
    {
        if session.characters.len() >= 2 {
            current_entry.display_name = group_display_name(session, cards);
        } else if let Some(ref character) = session.character {
            current_entry.display_name.clone_from(character);
        }
        current_entry.message_count = Some(session.tree.node_count());
    }
    prepare_sidebar_entries(&mut sessions);
    sessions
}

/// Loads the sidebar session list from the database, prepending a "New Chat" entry.
pub fn discover_sidebar_sessions(save_mode: &SaveMode, db: Option<&Database>) -> Vec<SessionEntry> {
    let mode = match save_mode {
        SaveMode::Database { .. } => "database",
        SaveMode::None => "none",
        SaveMode::PendingPasskey { .. } => "pending_passkey",
    };
    let mut sessions = {
        let _span =
            tracing::info_span!("startup.phase", phase = "sidebar_population", mode).entered();
        match save_mode {
            SaveMode::Database { .. } => {
                let Some(db) = db else { return Vec::new() };
                match db.list_sessions() {
                    Ok(entries) => entries
                        .into_iter()
                        .map(|e| SessionEntry {
                            id: e.id,
                            display_name: e.display_name,
                            message_count: Some(e.message_count),
                            updated_at: Some(e.updated_at),
                            sidebar_label: String::new(),
                            sidebar_preview: None,
                            is_new_chat: false,
                        })
                        .collect(),
                    Err(e) => {
                        eprintln!("Warning: {e}");
                        Vec::new()
                    }
                }
            }
            SaveMode::None | SaveMode::PendingPasskey { .. } => Vec::new(),
        }
    };
    sessions.insert(0, new_chat_entry());
    prepare_sidebar_entries(&mut sessions);
    sessions
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    #[test]
    fn format_relative_age_days_hours_minutes_now() {
        let now = datetime!(2026-04-22 12:00:00 UTC);
        assert_eq!(
            format_relative_age("2026-04-20T12:00:00Z", now).as_deref(),
            Some("2d")
        );
        assert_eq!(
            format_relative_age("2026-04-22T09:30:00Z", now).as_deref(),
            Some("2h")
        );
        assert_eq!(
            format_relative_age("2026-04-22T11:45:00Z", now).as_deref(),
            Some("15m")
        );
        assert_eq!(
            format_relative_age("2026-04-22T11:59:30Z", now).as_deref(),
            Some("now")
        );
    }

    #[test]
    fn format_relative_age_unparseable_returns_none() {
        let now = datetime!(2026-04-22 12:00:00 UTC);
        assert!(format_relative_age("not-a-date", now).is_none());
        assert!(format_relative_age("", now).is_none());
    }

    fn make_session_entry(
        display_name: &str,
        updated_at: Option<&str>,
        count: Option<usize>,
    ) -> SessionEntry {
        SessionEntry {
            id: "id".to_owned(),
            display_name: display_name.to_owned(),
            message_count: count,
            updated_at: updated_at.map(str::to_owned),
            sidebar_label: String::new(),
            sidebar_preview: None,
            is_new_chat: false,
        }
    }

    #[test]
    fn prepare_sidebar_entries_preserves_new_chat_label() {
        let mut entries = vec![new_chat_entry()];
        prepare_sidebar_entries(&mut entries);
        assert_eq!(entries[0].sidebar_label, "+ New Chat");
        assert!(entries[0].sidebar_preview.is_none());
    }

    #[test]
    fn prepare_sidebar_entries_formats_label_and_preview() {
        let mut entries = vec![make_session_entry(
            "Alice",
            Some("2020-01-01T00:00:00Z"),
            Some(7),
        )];
        prepare_sidebar_entries(&mut entries);
        assert!(entries[0].sidebar_label.ends_with(" • Alice"));
        assert_eq!(entries[0].sidebar_preview.as_deref(), Some("  7 messages"));
    }

    #[test]
    fn prepare_sidebar_entries_marks_unparseable_timestamp() {
        let mut entries = vec![make_session_entry("Bob", Some("garbage"), Some(0))];
        prepare_sidebar_entries(&mut entries);
        assert_eq!(entries[0].sidebar_label, "? • Bob");
        assert_eq!(entries[0].sidebar_preview.as_deref(), Some("  0 messages"));
    }
}
