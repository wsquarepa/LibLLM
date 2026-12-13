//! The catalog of the objects the database stores under a name: what names one of them, and the
//! questions every [`ObjectKind`] answers in the same way. A theme is a file (ADR-0025) and a
//! regex rule's name may repeat, so neither is among them.

use std::fmt;

use adamantine_core::character::CharacterId;
use adamantine_core::persona::PersonaId;
use adamantine_core::preset::{ContextPreset, InstructPreset, PresetKind, ReasoningPreset};
use adamantine_core::text::folded_name;
use adamantine_storage::ObjectKind;
use adamantine_storage::db::Database;
use adamantine_storage::error::Result;
use uuid::Uuid;

use crate::preset_store::GlobalPreset;

/// Names one stored object, whatever its kind. Shown as its UUID, or as a Macro's name.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum StoredId {
    Character(CharacterId),
    Persona(PersonaId),
    Worldbook(Uuid),
    SystemPrompt(Uuid),
    Preset(PresetKind, Uuid),
    SamplingPreset(Uuid),
    /// A Macro is keyed by its name, since nothing stores a reference to one (ADR-0021), so
    /// renaming one changes its id.
    Macro(String),
}

impl StoredId {
    pub fn kind(&self) -> ObjectKind {
        match self {
            Self::Character(_) => ObjectKind::Character,
            Self::Persona(_) => ObjectKind::Persona,
            Self::Worldbook(_) => ObjectKind::Worldbook,
            Self::SystemPrompt(_) => ObjectKind::SystemPrompt,
            Self::Preset(kind, _) => ObjectKind::Preset(*kind),
            Self::SamplingPreset(_) => ObjectKind::SamplingPreset,
            Self::Macro(_) => ObjectKind::Macro,
        }
    }
}

impl fmt::Display for StoredId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Character(id) => id.fmt(f),
            Self::Persona(id) => id.fmt(f),
            Self::Worldbook(id)
            | Self::SystemPrompt(id)
            | Self::Preset(_, id)
            | Self::SamplingPreset(id) => id.fmt(f),
            Self::Macro(name) => f.write_str(name),
        }
    }
}

/// A stored object as a list of its kind has it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredObject {
    pub id: StoredId,
    pub name: String,
}

/// Every stored object of `kind`, deleted characters left out, in the order storage lists them.
/// Errors when the rows cannot be read.
pub fn list(db: &Database, kind: ObjectKind) -> Result<Vec<StoredObject>> {
    Ok(match kind {
        ObjectKind::Character => objects(db.list_characters()?, |(id, name)| {
            (StoredId::Character(id), name)
        }),
        ObjectKind::Persona => objects(db.list_personas()?, |(id, name)| {
            (StoredId::Persona(id), name)
        }),
        ObjectKind::Worldbook => objects(db.list_worldbooks()?, |book| {
            (StoredId::Worldbook(book.id), book.name)
        }),
        ObjectKind::SystemPrompt => objects(db.list_system_prompts()?, |prompt| {
            (StoredId::SystemPrompt(prompt.id), prompt.name)
        }),
        ObjectKind::Preset(PresetKind::Instruct) => global_presets::<InstructPreset>(db)?,
        ObjectKind::Preset(PresetKind::Context) => global_presets::<ContextPreset>(db)?,
        ObjectKind::Preset(PresetKind::Reasoning) => global_presets::<ReasoningPreset>(db)?,
        ObjectKind::SamplingPreset => objects(db.list_sampling_presets()?, |preset| {
            (StoredId::SamplingPreset(preset.id), preset.name)
        }),
        ObjectKind::Macro => objects(db.list_macros()?, |stored| {
            (StoredId::Macro(stored.name.clone()), stored.name)
        }),
    })
}

fn global_presets<T: GlobalPreset>(db: &Database) -> Result<Vec<StoredObject>> {
    Ok(objects(db.list_presets::<T>()?, |row| {
        let name = row.preset.name().to_owned();
        (StoredId::Preset(T::KIND, row.id), name)
    }))
}

fn objects<R>(rows: Vec<R>, id_and_name: impl Fn(R) -> (StoredId, String)) -> Vec<StoredObject> {
    rows.into_iter()
        .map(id_and_name)
        .map(|(id, name)| StoredObject { id, name })
        .collect()
}

/// The stored object of `kind` whose name equals `name`, ignoring case and surrounding
/// whitespace. Errors when the rows cannot be read.
pub fn find(db: &Database, kind: ObjectKind, name: &str) -> Result<Option<StoredObject>> {
    let found = match kind {
        ObjectKind::Character => db
            .find_character(name)?
            .map(|(id, name)| (StoredId::Character(id), name)),
        ObjectKind::Persona => db
            .find_persona(name)?
            .map(|(id, name)| (StoredId::Persona(id), name)),
        ObjectKind::Worldbook => db
            .find_worldbook(name)?
            .map(|book| (StoredId::Worldbook(book.id), book.name)),
        ObjectKind::Macro => db
            .find_macro(name)?
            .map(|stored| (StoredId::Macro(stored.name.clone()), stored.name)),
        ObjectKind::SystemPrompt | ObjectKind::Preset(_) | ObjectKind::SamplingPreset => {
            let key = folded_name(name);
            return Ok(list(db, kind)?
                .into_iter()
                .find(|stored| folded_name(&stored.name) == key));
        }
    };
    Ok(found.map(|(id, name)| StoredObject { id, name }))
}

/// How many sessions link the object `id`, so read its content as it is stored now. None link an
/// instruct, context or reasoning preset, which are global (ADR-0029), or a Macro. Errors when
/// the sessions cannot be counted.
pub fn session_count(db: &Database, id: &StoredId) -> Result<usize> {
    match id {
        StoredId::Character(id) => db.count_sessions_with_character(id),
        StoredId::Persona(id) => db.count_sessions_with_persona(id),
        StoredId::Worldbook(id) => db.count_sessions_with_worldbook(*id),
        StoredId::SystemPrompt(id) => db.count_sessions_with_system_prompt(*id),
        StoredId::SamplingPreset(id) => db.count_sessions_using_sampling_preset(*id),
        StoredId::Preset(..) | StoredId::Macro(_) => Ok(0),
    }
}
