//! What the Library says before it destroys something: the object, and what else changes with it.

use std::path::Path;

use adamantine_app::characters::{self, CharacterUsage, PersonaUsage};
use adamantine_app::preset_store::{self, Origin};
use adamantine_app::system_prompts;
use adamantine_app::worldbooks::{self, WorldBookSummary};
use adamantine_core::config::Config;
use adamantine_core::preset::{NamedPreset as _, PresetKind};
use adamantine_storage::db::Database;
use anyhow::Context as _;
use uuid::Uuid;

use crate::library::request::{ItemId, RowItem, with_preset_kind};
use crate::library::session_count;
use crate::portrait::PortraitId;

const NOT_STORED: &str = "It is no longer stored";

/// What the confirmation of deleting `item` says, where `settings` names the presets in use.
pub(super) fn deletion_question(
    db: &Database,
    config_path: &Path,
    settings: &Config,
    item: &ItemId,
) -> anyhow::Result<String> {
    Ok(match item {
        ItemId::Card(PortraitId::Character(id)) => {
            character_question(&characters::character_usage(db, id)?)
        }
        ItemId::Card(PortraitId::Persona(id)) => {
            persona_question(&characters::persona_usage(db, config_path, id)?)
        }
        ItemId::Row(RowItem::WorldBook(id)) => {
            world_book_question(&worldbooks::summary(db, config_path, *id)?)
        }
        ItemId::Row(RowItem::SamplingPreset(id)) => {
            let sessions = db.count_sessions_using_sampling_preset(*id)?;
            sampling_preset_question(&db.get_sampling_preset(*id)?.name, sessions)
        }
        ItemId::Row(RowItem::GlobalPreset(kind, id)) => with_preset_kind!(kind, T => {
            let entries = preset_store::list::<T>(db)?;
            let entry_of = |id| entries.iter().find(|entry| entry.id == id);
            let name_of = |id| entry_of(id).map(|entry| entry.preset.name());
            let fallback = (preset_store::settings_default(
                *kind,
                entries.iter().map(|entry| entry.id),
                settings,
            ) == *id)
                .then(|| name_of(T::DEFAULT_ID))
                .flatten();
            let entry = entry_of(*id).context(NOT_STORED)?;
            global_preset_question(*kind, entry.preset.name(), entry.origin, fallback)
        }),
        ItemId::SystemPrompt(id) => {
            let entries = system_prompts::list(db)?;
            let entry = entries.iter().find(|entry| entry.prompt.id == *id);
            let entry = entry.context(NOT_STORED)?;
            system_prompt_question(&entry.prompt.name, entry.usage)
        }
        ItemId::RegexRule(id) => {
            let rules = db.list_regex_rules()?;
            let position = rules.iter().position(|stored| stored.id == *id);
            let position = position.context(NOT_STORED)?;
            let name = &rules[position].rule.name;
            format!(
                "Delete rule {}, \"{name}\"? This cannot be undone.",
                position + 1
            )
        }
        ItemId::Macro(name) => macro_question(name),
    })
}

/// What the confirmation of restoring the built-in preset `id` says: the original name it takes
/// back when it was renamed, and that the edits made to it are lost.
pub(super) fn restoration_question(
    db: &Database,
    kind: PresetKind,
    id: Uuid,
) -> anyhow::Result<String> {
    with_preset_kind!(kind, T => {
        let name = db.get_preset::<T>(id)?.preset.name().to_owned();
        let built_in = T::built_ins().into_iter().find(|built_in| built_in.id == id);
        let original = built_in.map_or_else(
            || name.clone(),
            |built_in| built_in.preset.name().to_owned(),
        );
        Ok(restored_preset_question(kind, &name, &original))
    })
}

fn character_question(usage: &CharacterUsage) -> String {
    let effect = match usage.chats {
        0 => String::new(),
        1 => " 1 session uses it and keeps its messages.".to_owned(),
        count => format!(" {count} sessions use it and keep their messages."),
    };
    format!(
        "Delete the character \"{}\" and its picture?{effect} This cannot be undone.",
        usage.name
    )
}

fn persona_question(usage: &PersonaUsage) -> String {
    let effect = match usage.chats {
        0 => String::new(),
        1 => " 1 session uses it and keeps the name.".to_owned(),
        count => format!(" {count} sessions use it and keep the name."),
    };
    let default = if usage.is_default {
        " It is also the default persona for new sessions."
    } else {
        ""
    };
    format!(
        "Delete the persona \"{}\" and its picture?{effect}{default} This cannot be undone.",
        usage.name
    )
}

fn world_book_question(book: &WorldBookSummary) -> String {
    let sessions = session_count(book.chats);
    let reach = match (book.chats, book.global) {
        (0, false) => String::new(),
        (0, true) => " Attached to every session; it is removed from them.".to_owned(),
        (1, false) => " Attached to 1 session; it is removed from it.".to_owned(),
        (_, false) => format!(" Attached to {sessions}; it is removed from them."),
        (_, true) => {
            format!(" Attached to {sessions} and to every session; it is removed from them.")
        }
    };
    format!(
        "Delete the World book \"{}\"?{reach} This cannot be undone.",
        book.name
    )
}

fn sampling_preset_question(name: &str, sessions: usize) -> String {
    let moved = match sessions {
        0 => String::new(),
        1 => " Used by 1 session; it moves to Default.".to_owned(),
        count => format!(" Used by {count} sessions; they move to Default."),
    };
    format!("Delete the sampling preset \"{name}\"?{moved} This cannot be undone.")
}

/// `origin` says what of the preset can be had again, and `fallback` takes the place of the preset
/// that Settings uses.
fn global_preset_question(
    kind: PresetKind,
    name: &str,
    origin: Origin,
    fallback: Option<&str>,
) -> String {
    let fallback = fallback.map_or_else(String::new, |fallback| {
        format!(" It is the default in Settings; the default becomes \"{fallback}\".")
    });
    let recovery = match origin {
        Origin::BuiltIn => "You can restore it later.",
        Origin::EditedBuiltIn => {
            "You can restore the original later, but your changes to it are lost."
        }
        Origin::Authored => "This cannot be undone.",
    };
    format!("Delete the {kind} preset \"{name}\"?{fallback} {recovery}")
}

fn system_prompt_question(name: &str, sessions: usize) -> String {
    let moved = match sessions {
        0 => String::new(),
        1 => " Used by 1 session; it moves to Assistant or Roleplay.".to_owned(),
        count => format!(" Used by {count} sessions; they move to Assistant or Roleplay."),
    };
    format!("Delete the system prompt \"{name}\"?{moved} This cannot be undone.")
}

fn macro_question(name: &str) -> String {
    format!("Delete the macro \"{name}\"? This cannot be undone.")
}

fn restored_preset_question(kind: PresetKind, name: &str, original: &str) -> String {
    let original_name = if name == original {
        "name".to_owned()
    } else {
        format!("name, \"{original}\",")
    };
    format!(
        "Restore the {kind} preset \"{name}\" to its original {original_name} and content? Your \
         changes are lost. This cannot be undone."
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn character(chats: usize) -> String {
        character_question(&CharacterUsage {
            name: "Ada".to_owned(),
            chats,
        })
    }

    fn persona(chats: usize, is_default: bool) -> String {
        persona_question(&PersonaUsage {
            name: "Charles".to_owned(),
            chats,
            is_default,
        })
    }

    fn world_book(chats: usize, global: bool) -> String {
        world_book_question(&WorldBookSummary {
            id: Uuid::nil(),
            name: "Lore".to_owned(),
            entries: 1,
            enabled: 1,
            chats,
            global,
        })
    }

    #[test]
    fn a_question_names_the_object_and_what_changes_with_it() {
        let instruct = PresetKind::Instruct;
        for (question, expected) in [
            (
                character(0),
                "Delete the character \"Ada\" and its picture? This cannot be undone.",
            ),
            (
                character(1),
                "Delete the character \"Ada\" and its picture? 1 session uses it and keeps its \
                 messages. This cannot be undone.",
            ),
            (
                character(3),
                "Delete the character \"Ada\" and its picture? 3 sessions use it and keep their \
                 messages. This cannot be undone.",
            ),
            (
                persona(0, false),
                "Delete the persona \"Charles\" and its picture? This cannot be undone.",
            ),
            (
                persona(2, false),
                "Delete the persona \"Charles\" and its picture? 2 sessions use it and keep the \
                 name. This cannot be undone.",
            ),
            (
                persona(1, true),
                "Delete the persona \"Charles\" and its picture? 1 session uses it and keeps the \
                 name. It is also the default persona for new sessions. This cannot be undone.",
            ),
            (
                world_book(0, false),
                "Delete the World book \"Lore\"? This cannot be undone.",
            ),
            (
                world_book(1, false),
                "Delete the World book \"Lore\"? Attached to 1 session; it is removed from it. \
                 This cannot be undone.",
            ),
            (
                world_book(0, true),
                "Delete the World book \"Lore\"? Attached to every session; it is removed from \
                 them. This cannot be undone.",
            ),
            (
                world_book(3, true),
                "Delete the World book \"Lore\"? Attached to 3 sessions and to every session; it \
                 is removed from them. This cannot be undone.",
            ),
            (
                sampling_preset_question("Warm", 0),
                "Delete the sampling preset \"Warm\"? This cannot be undone.",
            ),
            (
                sampling_preset_question("Warm", 1),
                "Delete the sampling preset \"Warm\"? Used by 1 session; it moves to Default. \
                 This cannot be undone.",
            ),
            (
                sampling_preset_question("Warm", 3),
                "Delete the sampling preset \"Warm\"? Used by 3 sessions; they move to Default. \
                 This cannot be undone.",
            ),
            (
                global_preset_question(instruct, "Mine", Origin::Authored, None),
                "Delete the instruct preset \"Mine\"? This cannot be undone.",
            ),
            (
                global_preset_question(instruct, "Alpaca", Origin::BuiltIn, None),
                "Delete the instruct preset \"Alpaca\"? You can restore it later.",
            ),
            (
                global_preset_question(instruct, "Alpaca", Origin::EditedBuiltIn, None),
                "Delete the instruct preset \"Alpaca\"? You can restore the original later, but \
                 your changes to it are lost.",
            ),
            (
                global_preset_question(instruct, "Mine", Origin::Authored, Some("ChatML")),
                "Delete the instruct preset \"Mine\"? It is the default in Settings; the default \
                 becomes \"ChatML\". This cannot be undone.",
            ),
            (
                system_prompt_question("Muse", 0),
                "Delete the system prompt \"Muse\"? This cannot be undone.",
            ),
            (
                system_prompt_question("Muse", 1),
                "Delete the system prompt \"Muse\"? Used by 1 session; it moves to Assistant or \
                 Roleplay. This cannot be undone.",
            ),
            (
                system_prompt_question("Muse", 2),
                "Delete the system prompt \"Muse\"? Used by 2 sessions; they move to Assistant or \
                 Roleplay. This cannot be undone.",
            ),
            (
                macro_question(r#"a"b\c"#),
                r#"Delete the macro "a"b\c"? This cannot be undone."#,
            ),
            (
                restored_preset_question(instruct, "ChatML", "ChatML"),
                "Restore the instruct preset \"ChatML\" to its original name and content? Your \
                 changes are lost. This cannot be undone.",
            ),
            (
                restored_preset_question(instruct, "Mine", "ChatML"),
                "Restore the instruct preset \"Mine\" to its original name, \"ChatML\", and \
                 content? Your changes are lost. This cannot be undone.",
            ),
        ] {
            assert_eq!(question, expected);
        }
    }
}
