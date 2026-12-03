//! The instruct, context and reasoning presets in use: reading the library, and turning the
//! choices and names that arrive from outside it into rows.

use std::path::Path;

use adamantine_core::config::Config;
use adamantine_core::crypto::DerivedKey;
use adamantine_core::identity::migrated_id;
use adamantine_core::preset::{
    ContextPreset, DEFAULT_CONTEXT_PRESET_ID, DEFAULT_INSTRUCT_PRESET_ID, InstructPreset,
    NamedPreset, OFF_REASONING_PRESET_ID, RAW_INSTRUCT_PRESET_ID, ReasoningPreset, Stored,
    builtin_context_presets, builtin_instruct_presets, builtin_reasoning_presets, find_by_name,
};
use adamantine_core::regex_rules::RegexRule;
use adamantine_core::sampling::{DEFAULT_SAMPLING_PRESET_ID, SamplingParams};
use adamantine_storage::DbError;
use adamantine_storage::db::Database;
use adamantine_storage::error::Result;
use thiserror::Error;
use uuid::Uuid;

use crate::data_dir::is_not_a_database;
use crate::regex_rules;

const INSTRUCT_SETTING: &str = "instruct_preset";
const CONTEXT_SETTING: &str = "template_preset";
const REASONING_SETTING: &str = "reasoning_preset";

/// The names a 3.x config could give a preset of one kind beside the preset's own name.
#[derive(Clone, Copy)]
struct LegacyNames {
    /// Raw and Off, which 3.x read in any case as "no template" and "no reasoning split" and
    /// never as a file of that name. A file so named was imported under another name.
    sentinel: fn(&str) -> Option<Uuid>,
    /// What 3.x also called a built-in that no preset name matches.
    alias: fn(&str) -> Option<Uuid>,
}

const INSTRUCT_LEGACY: LegacyNames = LegacyNames {
    sentinel: |name| (name.to_lowercase() == "raw").then_some(RAW_INSTRUCT_PRESET_ID),
    alias: |name| matches!(name, "llama2" | "mistral").then_some(DEFAULT_INSTRUCT_PRESET_ID),
};

const CONTEXT_LEGACY: LegacyNames = LegacyNames {
    sentinel: |_| None,
    alias: |_| None,
};

const REASONING_LEGACY: LegacyNames = LegacyNames {
    sentinel: |name| (name.to_lowercase() == "off").then_some(OFF_REASONING_PRESET_ID),
    alias: |name| name.is_empty().then_some(OFF_REASONING_PRESET_ID),
};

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

    /// The kind's locked preset, which is never edited: Raw or Off.
    pub fn locked_id(self) -> Option<Uuid> {
        match self {
            Self::Instruct => InstructPreset::LOCKED_ID,
            Self::Context => ContextPreset::LOCKED_ID,
            Self::Reasoning => ReasoningPreset::LOCKED_ID,
        }
    }

    /// What `config` holds for the kind: a preset's UUID once the config has been upgraded.
    pub fn choice(self, config: &Config) -> Option<&str> {
        match self {
            Self::Instruct => config.instruct_preset.as_deref(),
            Self::Context => config.template_preset.as_deref(),
            Self::Reasoning => config.reasoning_preset.as_deref(),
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

    fn by_id(&self, id: Uuid) -> Option<&Stored<T>> {
        self.rows.iter().find(|row| row.id == id)
    }

    /// The row whose UUID a stored choice holds.
    fn with_id(&self, choice: &str) -> Option<&Stored<T>> {
        self.by_id(Uuid::parse_str(choice).ok()?)
    }

    /// The row a choice names for the config rewrite: by identity, or by the name a
    /// config holds until it has been rewritten, which was written for 3.x. Such a name is, in
    /// order: a sentinel; the file stem the import derived a row's UUID from, which stays that
    /// row's 3.x identity even after the upgrade renames it; a name as spelled, which a preset
    /// named like an alias holds before the alias; an alias; and, since 3.x matched names in any
    /// case, a name in any case.
    fn named_by(&self, choice: &str, legacy: LegacyNames) -> Option<&Stored<T>> {
        self.with_id(choice)
            .or_else(|| (legacy.sentinel)(choice).and_then(|id| self.by_id(id)))
            .or_else(|| self.by_id(migrated_id(T::KIND, choice)))
            .or_else(|| find_by_name(&self.rows, choice))
            .or_else(|| (legacy.alias)(choice).and_then(|id| self.by_id(id)))
            .or_else(|| {
                let lowercase = choice.to_lowercase();
                self.rows
                    .iter()
                    .find(|row| row.preset.name().to_lowercase() == lowercase)
            })
    }

    fn chosen(&self, choice: Option<&str>) -> &Stored<T> {
        choice
            .and_then(|choice| self.with_id(choice))
            .unwrap_or(&self.default)
    }

    fn unresolved(&self, setting: &'static str, choice: Option<&str>) -> Option<UnresolvedChoice> {
        let value = choice?;
        match self.with_id(value) {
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

    /// The identity to store in place of `choice`, when it names a preset in any other way.
    fn rewritten(&self, choice: &str, legacy: LegacyNames) -> Option<String> {
        let id = self.named_by(choice, legacy)?.id.to_string();
        (id != choice).then_some(id)
    }
}

/// Replaces `value` with what `rewrite` turns it into, if anything.
fn replace_with(value: &mut Option<String>, rewrite: impl Fn(&str) -> Option<String>) {
    if let Some(rewritten) = value.as_deref().and_then(rewrite) {
        *value = Some(rewritten);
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
                db.list_presets::<InstructPreset>()?,
                DEFAULT_INSTRUCT_PRESET_ID,
            )?,
            context: Shelf::new(
                "context",
                db.list_presets::<ContextPreset>()?,
                DEFAULT_CONTEXT_PRESET_ID,
            )?,
            reasoning: Shelf::new(
                "reasoning",
                db.list_presets::<ReasoningPreset>()?,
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

    /// The instruct preset whose UUID `config` holds, or the default when it holds none that
    /// exists.
    pub fn instruct(&self, config: &Config) -> &Stored<InstructPreset> {
        self.instruct.chosen(config.instruct_preset.as_deref())
    }

    /// Every stored instruct preset.
    pub(crate) fn instruct_rows(&self) -> &[Stored<InstructPreset>] {
        &self.instruct.rows
    }

    /// The context preset whose UUID `config` holds, or the default when it holds none that
    /// exists.
    pub fn context(&self, config: &Config) -> &Stored<ContextPreset> {
        self.context.chosen(config.template_preset.as_deref())
    }

    /// The reasoning preset whose UUID `config` holds, or Off when it holds none that exists.
    pub fn reasoning(&self, config: &Config) -> &Stored<ReasoningPreset> {
        self.reasoning.chosen(config.reasoning_preset.as_deref())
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

    /// The settings of `config` that hold no UUID of a preset here, in the order instruct,
    /// context, reasoning.
    pub fn unresolved_choices(&self, config: &Config) -> Vec<UnresolvedChoice> {
        [
            self.instruct
                .unresolved(INSTRUCT_SETTING, config.instruct_preset.as_deref()),
            self.context
                .unresolved(CONTEXT_SETTING, config.template_preset.as_deref()),
            self.reasoning
                .unresolved(REASONING_SETTING, config.reasoning_preset.as_deref()),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    /// `config` with each preset setting that names a preset as a 3.x config did replaced by that
    /// preset's UUID, as the upgrade's config rewrite writes it. Nothing is written: this is for a
    /// run that resolves presets without upgrading the data directory.
    pub fn with_legacy_names_resolved(&self, mut config: Config) -> Config {
        replace_with(&mut config.instruct_preset, |choice| {
            self.instruct.rewritten(choice, INSTRUCT_LEGACY)
        });
        replace_with(&mut config.template_preset, |choice| {
            self.context.rewritten(choice, CONTEXT_LEGACY)
        });
        replace_with(&mut config.reasoning_preset, |choice| {
            self.reasoning.rewritten(choice, REASONING_LEGACY)
        });
        config
    }

    /// The config settings that name presets, each with its [`Rewrite`].
    pub(crate) fn config_rewrites(&self) -> [(&'static str, Rewrite<'_>); 3] {
        [
            (
                INSTRUCT_SETTING,
                Box::new(|choice| self.instruct.rewritten(choice, INSTRUCT_LEGACY)),
            ),
            (
                CONTEXT_SETTING,
                Box::new(|choice| self.context.rewritten(choice, CONTEXT_LEGACY)),
            ),
            (
                REASONING_SETTING,
                Box::new(|choice| self.reasoning.rewritten(choice, REASONING_LEGACY)),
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
    /// The regex rules in their order.
    pub regex_rules: Vec<RegexRule>,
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

/// Reads the presets and regex rules of the database at `database_path` without migrating or
/// writing it. Returns a database error if an existing database cannot be read, including an
/// encrypted one read with no key; a supplied key that does not open it is
/// [`StoredRead::WrongKey`].
pub fn read_stored(database_path: &Path, key: Option<&DerivedKey>) -> Result<StoredRead> {
    match Database::open_read_only(database_path, key) {
        Ok(db) => Ok(StoredRead::Presets(Box::new(StoredPresets {
            sampling: db.get_sampling_preset(DEFAULT_SAMPLING_PRESET_ID)?.params,
            library: PresetLibrary::load(&db)?,
            regex_rules: regex_rules::rules(&db)?,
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
    fn the_config_rewrite_turns_names_in_any_case_and_3x_aliases_into_identities() {
        let library = PresetLibrary::builtin();
        let rewritten = |setting: &str, value: &str| {
            library
                .config_rewrites()
                .into_iter()
                .find(|(key, _)| *key == setting)
                .and_then(|(_, rewrite)| rewrite(value))
        };
        let raw = RAW_INSTRUCT_PRESET_ID.to_string();

        for (setting, value, expected) in [
            (INSTRUCT_SETTING, raw.as_str(), None),
            (INSTRUCT_SETTING, "raw", Some(RAW_INSTRUCT_PRESET_ID)),
            (INSTRUCT_SETTING, "RAW", Some(RAW_INSTRUCT_PRESET_ID)),
            (INSTRUCT_SETTING, "llama2", Some(DEFAULT_INSTRUCT_PRESET_ID)),
            (
                INSTRUCT_SETTING,
                "mistral",
                Some(DEFAULT_INSTRUCT_PRESET_ID),
            ),
            (CONTEXT_SETTING, "default", Some(DEFAULT_CONTEXT_PRESET_ID)),
            (CONTEXT_SETTING, "Gone", None),
            (
                REASONING_SETTING,
                "deepseek",
                Some(DEEPSEEK_REASONING_PRESET_ID),
            ),
            (REASONING_SETTING, "OFF", Some(OFF_REASONING_PRESET_ID)),
            (REASONING_SETTING, "", Some(OFF_REASONING_PRESET_ID)),
        ] {
            assert_eq!(
                rewritten(setting, value),
                expected.map(|id| id.to_string()),
                "{setting} = {value:?}"
            );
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
        let config = chosen(
            &RAW_INSTRUCT_PRESET_ID.to_string(),
            "gone",
            &DEEPSEEK_REASONING_PRESET_ID.to_string(),
        );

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
