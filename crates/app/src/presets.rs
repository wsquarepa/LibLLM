//! The instruct, context and reasoning presets in use: reading the library, and turning the
//! choices and names that arrive from outside it into rows.

use std::path::Path;

use adamantine_core::config::Config;
use adamantine_core::crypto::DerivedKey;
use adamantine_core::preset::{
    ContextPreset, DEFAULT_CONTEXT_PRESET_ID, DEFAULT_INSTRUCT_PRESET_ID, InstructPreset,
    NamedPreset, OFF_REASONING_PRESET_ID, ReasoningPreset, Stored, builtin_context_presets,
    builtin_instruct_presets, builtin_reasoning_presets, find_by_name,
};
use adamantine_core::sampling::{DEFAULT_SAMPLING_PRESET_ID, SamplingParams};
use adamantine_storage::DbError;
use adamantine_storage::db::Database;
use adamantine_storage::error::Result;
use thiserror::Error;
use uuid::Uuid;

use crate::data_dir::is_not_a_database;

const INSTRUCT_SETTING: &str = "instruct_preset";
const CONTEXT_SETTING: &str = "template_preset";
const REASONING_SETTING: &str = "reasoning_preset";

/// What a 3.x config may call a built-in preset that no preset name matches.
type LegacyAlias = fn(&str) -> Option<Uuid>;

fn instruct_alias(name: &str) -> Option<Uuid> {
    matches!(name, "llama2" | "mistral").then_some(DEFAULT_INSTRUCT_PRESET_ID)
}

fn reasoning_alias(name: &str) -> Option<Uuid> {
    name.is_empty().then_some(OFF_REASONING_PRESET_ID)
}

/// Turns what a config setting holds into the identity to store there, when it names a preset in
/// any other way.
pub(crate) type Rewrite<'a> = Box<dyn Fn(&str) -> Option<String> + 'a>;

/// A preset kind that `config.toml` holds a choice for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresetKind {
    Instruct,
    Context,
    Reasoning,
}

impl PresetKind {
    /// The `config.toml` key that holds the choice.
    pub fn setting(self) -> &'static str {
        match self {
            Self::Instruct => INSTRUCT_SETTING,
            Self::Context => CONTEXT_SETTING,
            Self::Reasoning => REASONING_SETTING,
        }
    }
}

/// A preset a choice can name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PresetOption {
    pub id: Uuid,
    pub name: String,
}

/// The presets of one kind, with the default that stands in for every choice naming none.
#[derive(Debug, Clone, PartialEq)]
struct Shelf<T> {
    rows: Vec<Stored<T>>,
    default: Stored<T>,
}

impl<T: NamedPreset + Clone> Shelf<T> {
    fn new(kind: &'static str, rows: Vec<Stored<T>>, id: Uuid) -> Result<Self> {
        let default = rows
            .iter()
            .find(|row| row.id == id)
            .cloned()
            .ok_or(DbError::DefaultPresetMissing { kind, id })?;
        Ok(Self { rows, default })
    }

    /// A shelf of built-ins, which list their default first.
    fn built_in(rows: Vec<Stored<T>>) -> Self {
        let default = rows[0].clone();
        Self { rows, default }
    }

    /// The row a stored choice names: by identity, or by the name a config holds until it has
    /// been rewritten. Such a name was written for 3.x, which matched it in any case, so it is
    /// read that way when no preset has its exact spelling.
    fn named_by(&self, choice: &str, alias: Option<LegacyAlias>) -> Option<&Stored<T>> {
        let with_id = |id| self.rows.iter().find(|row| row.id == id);
        Uuid::parse_str(choice)
            .ok()
            .and_then(with_id)
            .or_else(|| alias.and_then(|alias| alias(choice)).and_then(with_id))
            .or_else(|| find_by_name(&self.rows, choice))
            .or_else(|| {
                let lowercase = choice.to_lowercase();
                self.rows
                    .iter()
                    .find(|row| row.preset.name().to_lowercase() == lowercase)
            })
    }

    fn chosen(&self, choice: Option<&str>, alias: Option<LegacyAlias>) -> &Stored<T> {
        choice
            .and_then(|choice| self.named_by(choice, alias))
            .unwrap_or(&self.default)
    }

    fn unresolved(
        &self,
        setting: &'static str,
        choice: Option<&str>,
        alias: Option<LegacyAlias>,
    ) -> Option<UnresolvedChoice> {
        let value = choice?;
        match self.named_by(value, alias) {
            Some(_) => None,
            None => Some(UnresolvedChoice {
                setting,
                value: value.to_owned(),
                used: self.default.preset.name().to_owned(),
            }),
        }
    }

    fn options(&self) -> Vec<PresetOption> {
        let mut options: Vec<PresetOption> = self
            .rows
            .iter()
            .map(|row| PresetOption {
                id: row.id,
                name: row.preset.name().to_owned(),
            })
            .collect();
        options.sort_by_key(|option| option.name.to_lowercase());
        options
    }

    fn count_absent_from(&self, other: &Self) -> usize
    where
        T: PartialEq,
    {
        self.rows
            .iter()
            .filter(|row| !other.rows.contains(row))
            .count()
    }

    /// The identity to store in place of `choice`, when it names a preset in any other way.
    fn rewritten(&self, choice: &str, alias: Option<LegacyAlias>) -> Option<String> {
        let id = self.named_by(choice, alias)?.id.to_string();
        (id != choice).then_some(id)
    }
}

/// A config setting that names no preset in the library.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnresolvedChoice {
    /// The `config.toml` key.
    pub setting: &'static str,
    pub value: String,
    /// The name of the default that is used instead.
    pub used: String,
}

#[derive(Debug, Error)]
#[error("unknown instruct preset {name:?}; valid names: {}", .valid.join(", "))]
pub struct UnknownInstructPreset {
    pub name: String,
    pub valid: Vec<String>,
}

/// The instruct, context and reasoning presets, read once and then asked for choices.
#[derive(Debug, Clone, PartialEq)]
pub struct PresetLibrary {
    instruct: Shelf<InstructPreset>,
    context: Shelf<ContextPreset>,
    reasoning: Shelf<ReasoningPreset>,
}

impl PresetLibrary {
    /// Reads the library of `db`. Errors if a table cannot be read, or has lost its default
    /// ([`DbError::DefaultPresetMissing`]).
    pub fn load(db: &Database) -> Result<Self> {
        Ok(Self {
            instruct: Shelf::new(
                "instruct",
                db.list_instruct_presets()?,
                DEFAULT_INSTRUCT_PRESET_ID,
            )?,
            context: Shelf::new(
                "context",
                db.list_context_presets()?,
                DEFAULT_CONTEXT_PRESET_ID,
            )?,
            reasoning: Shelf::new(
                "reasoning",
                db.list_reasoning_presets()?,
                OFF_REASONING_PRESET_ID,
            )?,
        })
    }

    /// The presets as they are bundled, for a run that can read no database.
    pub fn builtin() -> Self {
        Self {
            instruct: Shelf::built_in(builtin_instruct_presets()),
            context: Shelf::built_in(builtin_context_presets()),
            reasoning: Shelf::built_in(builtin_reasoning_presets()),
        }
    }

    /// The instruct preset `config` chooses, or the default when it chooses none that exists.
    pub fn instruct(&self, config: &Config) -> &Stored<InstructPreset> {
        self.instruct
            .chosen(config.instruct_preset.as_deref(), Some(instruct_alias))
    }

    /// The context preset `config` chooses, or the default when it chooses none that exists.
    pub fn context(&self, config: &Config) -> &Stored<ContextPreset> {
        self.context.chosen(config.template_preset.as_deref(), None)
    }

    /// The reasoning preset `config` chooses, or Off when it chooses none that exists.
    pub fn reasoning(&self, config: &Config) -> &Stored<ReasoningPreset> {
        self.reasoning
            .chosen(config.reasoning_preset.as_deref(), Some(reasoning_alias))
    }

    /// Every preset of `kind`, ordered by name without regard to case.
    pub fn options(&self, kind: PresetKind) -> Vec<PresetOption> {
        match kind {
            PresetKind::Instruct => self.instruct.options(),
            PresetKind::Context => self.context.options(),
            PresetKind::Reasoning => self.reasoning.options(),
        }
    }

    /// The identity of the `kind` preset in use under `config`, which is the kind's default when
    /// the config names none that exists.
    pub fn chosen_id(&self, kind: PresetKind, config: &Config) -> Uuid {
        match kind {
            PresetKind::Instruct => self.instruct(config).id,
            PresetKind::Context => self.context(config).id,
            PresetKind::Reasoning => self.reasoning(config).id,
        }
    }

    /// The instruct preset a user typed the exact name of.
    pub fn instruct_named(
        &self,
        name: &str,
    ) -> std::result::Result<&Stored<InstructPreset>, UnknownInstructPreset> {
        find_by_name(&self.instruct.rows, name).ok_or_else(|| {
            let mut valid: Vec<String> = self
                .instruct
                .rows
                .iter()
                .map(|row| row.preset.name.clone())
                .collect();
            valid.sort_by_key(|name| name.to_lowercase());
            UnknownInstructPreset {
                name: name.to_owned(),
                valid,
            }
        })
    }

    /// How many presets are not as bundled: the user's own, and the built-ins they replaced.
    pub(crate) fn unbundled_count(&self) -> usize {
        let bundled = Self::builtin();
        self.instruct.count_absent_from(&bundled.instruct)
            + self.context.count_absent_from(&bundled.context)
            + self.reasoning.count_absent_from(&bundled.reasoning)
    }

    /// The settings of `config` that name no preset here, in the order instruct, context,
    /// reasoning.
    pub fn unresolved_choices(&self, config: &Config) -> Vec<UnresolvedChoice> {
        [
            self.instruct.unresolved(
                INSTRUCT_SETTING,
                config.instruct_preset.as_deref(),
                Some(instruct_alias),
            ),
            self.context
                .unresolved(CONTEXT_SETTING, config.template_preset.as_deref(), None),
            self.reasoning.unresolved(
                REASONING_SETTING,
                config.reasoning_preset.as_deref(),
                Some(reasoning_alias),
            ),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    /// The config settings that name presets, each with its [`Rewrite`].
    pub(crate) fn config_rewrites(&self) -> [(&'static str, Rewrite<'_>); 3] {
        [
            (
                INSTRUCT_SETTING,
                Box::new(|choice| self.instruct.rewritten(choice, Some(instruct_alias))),
            ),
            (
                CONTEXT_SETTING,
                Box::new(|choice| self.context.rewritten(choice, None)),
            ),
            (
                REASONING_SETTING,
                Box::new(|choice| self.reasoning.rewritten(choice, Some(reasoning_alias))),
            ),
        ]
    }
}

/// What a process without the writer lock reads from a database.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredPresets {
    /// The parameters of the Default sampling preset.
    pub sampling: SamplingParams,
    pub library: PresetLibrary,
}

/// The outcome of reading presets without the writer lock.
#[derive(Debug, Clone, PartialEq)]
pub enum StoredRead {
    Presets(Box<StoredPresets>),
    /// No writer has migrated the database far enough to hold the presets.
    NotImported,
    /// The supplied key does not open the database.
    WrongKey,
}

/// Reads the presets of the database at `database_path` without migrating or writing it. Returns a
/// database error if an existing database cannot be read, including an encrypted one read with no
/// key; a supplied key that does not open it is [`StoredRead::WrongKey`].
pub fn read_stored(database_path: &Path, key: Option<&DerivedKey>) -> Result<StoredRead> {
    match Database::open_read_only(database_path, key) {
        Ok(db) => Ok(StoredRead::Presets(Box::new(StoredPresets {
            sampling: db.get_sampling_preset(DEFAULT_SAMPLING_PRESET_ID)?.params,
            library: PresetLibrary::load(&db)?,
        }))),
        Err(DbError::SchemaOutdated { .. }) => Ok(StoredRead::NotImported),
        Err(error) if key.is_some() && is_not_a_database(&error) => Ok(StoredRead::WrongKey),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use adamantine_core::config::Config;
    use adamantine_core::preset::{
        DEEPSEEK_REASONING_PRESET_ID, DEFAULT_CONTEXT_PRESET_ID, DEFAULT_INSTRUCT_PRESET_ID,
        OFF_REASONING_PRESET_ID, RAW_INSTRUCT_PRESET_ID,
    };
    use uuid::Uuid;

    use super::*;

    fn chosen(instruct: &str, context: &str, reasoning: &str) -> Config {
        Config {
            instruct_preset: Some(instruct.to_owned()),
            template_preset: Some(context.to_owned()),
            reasoning_preset: Some(reasoning.to_owned()),
            ..Config::default()
        }
    }

    fn ids(library: &PresetLibrary, config: &Config) -> [Uuid; 3] {
        [
            library.instruct(config).id,
            library.context(config).id,
            library.reasoning(config).id,
        ]
    }

    const DEFAULTS: [Uuid; 3] = [
        DEFAULT_INSTRUCT_PRESET_ID,
        DEFAULT_CONTEXT_PRESET_ID,
        OFF_REASONING_PRESET_ID,
    ];

    #[test]
    fn unset_choices_are_the_defaults_and_nothing_is_unresolved() {
        let library = PresetLibrary::builtin();

        assert_eq!(ids(&library, &Config::default()), DEFAULTS);
        assert_eq!(library.unresolved_choices(&Config::default()), []);
    }

    #[test]
    fn a_choice_names_a_preset_by_identity_or_by_a_name_not_yet_rewritten() {
        let library = PresetLibrary::builtin();
        for (instruct, reasoning, expected) in [
            (
                RAW_INSTRUCT_PRESET_ID.to_string(),
                DEEPSEEK_REASONING_PRESET_ID.to_string(),
                [RAW_INSTRUCT_PRESET_ID, DEEPSEEK_REASONING_PRESET_ID],
            ),
            (
                "raw".to_owned(),
                "deepseek".to_owned(),
                [RAW_INSTRUCT_PRESET_ID, DEEPSEEK_REASONING_PRESET_ID],
            ),
            (
                "llama2".to_owned(),
                "OFF".to_owned(),
                [DEFAULT_INSTRUCT_PRESET_ID, OFF_REASONING_PRESET_ID],
            ),
            (
                "mistral".to_owned(),
                String::new(),
                [DEFAULT_INSTRUCT_PRESET_ID, OFF_REASONING_PRESET_ID],
            ),
        ] {
            let config = chosen(&instruct, "default", &reasoning);

            let found = ids(&library, &config);

            assert_eq!([found[0], found[2]], expected, "{instruct:?} {reasoning:?}");
            assert_eq!(found[1], DEFAULT_CONTEXT_PRESET_ID);
            assert_eq!(library.unresolved_choices(&config), []);
        }
    }

    #[test]
    fn a_choice_that_names_no_preset_falls_back_to_the_default_and_is_reported() {
        let library = PresetLibrary::builtin();
        let gone = Uuid::new_v4().to_string();
        let config = chosen(&gone, "Gone", "Also gone");

        assert_eq!(ids(&library, &config), DEFAULTS);
        let reported: Vec<_> = library
            .unresolved_choices(&config)
            .into_iter()
            .map(|choice| (choice.setting, choice.value, choice.used))
            .collect();
        assert_eq!(
            reported,
            [
                ("instruct_preset", gone, "Mistral V3-Tekken".to_owned()),
                ("template_preset", "Gone".to_owned(), "Default".to_owned()),
                ("reasoning_preset", "Also gone".to_owned(), "Off".to_owned()),
            ]
        );
    }

    #[test]
    fn a_typed_instruct_name_is_matched_exactly_without_aliases() {
        let library = PresetLibrary::builtin();

        assert_eq!(
            library
                .instruct_named("Llama 3 Instruct")
                .unwrap()
                .preset
                .name,
            "Llama 3 Instruct"
        );
        assert!(library.instruct_named("llama 3 instruct").is_err());
        let error = library.instruct_named("mistral").unwrap_err();
        assert_eq!(
            error.to_string(),
            "unknown instruct preset \"mistral\"; valid names: Alpaca, ChatML, Llama 3 Instruct, \
             Mistral V3-Tekken, Phi, Raw"
        );
    }

    #[test]
    fn each_kind_lists_its_presets_by_name_and_names_the_one_in_use() {
        let library = PresetLibrary::builtin();
        let config = chosen("raw", "gone", &DEEPSEEK_REASONING_PRESET_ID.to_string());

        for (kind, in_use) in [
            (PresetKind::Instruct, RAW_INSTRUCT_PRESET_ID),
            (PresetKind::Context, DEFAULT_CONTEXT_PRESET_ID),
            (PresetKind::Reasoning, DEEPSEEK_REASONING_PRESET_ID),
        ] {
            let options = library.options(kind);

            assert_eq!(library.chosen_id(kind, &config), in_use, "{kind:?}");
            assert!(options.iter().any(|option| option.id == in_use), "{kind:?}");
        }
        let names: Vec<String> = library
            .options(PresetKind::Reasoning)
            .into_iter()
            .map(|option| option.name)
            .collect();
        assert_eq!(names, ["DeepSeek", "Off"]);
    }

    #[test]
    fn a_library_without_a_default_does_not_load() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("data.db");
        let db = Database::open(&path, None).unwrap();
        rusqlite::Connection::open(&path)
            .unwrap()
            .execute_batch("DROP TRIGGER keep_default_context_preset; DELETE FROM context_presets;")
            .unwrap();

        let error = PresetLibrary::load(&db).unwrap_err();

        assert!(
            matches!(
                error,
                DbError::DefaultPresetMissing {
                    kind: "context",
                    id: DEFAULT_CONTEXT_PRESET_ID
                }
            ),
            "{error:?}"
        );
    }
}
