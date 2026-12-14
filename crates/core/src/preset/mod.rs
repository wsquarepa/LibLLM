//! Instruct, context and reasoning presets: their types, the built-in ones, and finding a preset
//! by name. The library itself lives in the database; the built-ins are the rows it starts with.

mod context;
mod diagnostic;
mod import;
mod instruct;
pub mod matching;
mod reasoning;

use std::fmt;

use serde::de::DeserializeOwned;
use uuid::{Uuid, uuid};

use crate::config::Config;

pub use context::{ContextPreset, ContextVars};
pub use diagnostic::{Diagnostic, Severity, blocks_save};
pub use import::{
    PRESET_FOLDERS, PresetFileError, PresetFiles, PresetScan, PresetScanError, RejectedPresetFile,
    imported_rows, scan_preset_files,
};
pub use instruct::{InstructPreset, StopSequence};
pub use reasoning::ReasoningPreset;

/// Mistral V3-Tekken, the instruct preset that is used when none is chosen.
pub const DEFAULT_INSTRUCT_PRESET_ID: Uuid = uuid!("fa0664f6-7bd2-4a81-8818-55b169b36cb8");
/// Raw, the instruct preset that adds no chat template.
pub const RAW_INSTRUCT_PRESET_ID: Uuid = uuid!("ac5d1890-5050-4e6a-9c3e-85121fcef9f0");
/// Default, the context preset that is used when none is chosen.
pub const DEFAULT_CONTEXT_PRESET_ID: Uuid = uuid!("e974b077-5c68-4359-a7b3-798cdf311128");
/// Off, the reasoning preset that splits nothing from a reply and is used when none is chosen.
pub const OFF_REASONING_PRESET_ID: Uuid = uuid!("3bccce48-659b-4813-b2ce-359021303a18");
/// The built-in `DeepSeek` reasoning preset.
pub const DEEPSEEK_REASONING_PRESET_ID: Uuid = uuid!("355818d3-b71f-4b22-b44b-f03751669e2e");

const BUILTIN_INSTRUCT: [(Uuid, &str); 5] = [
    (
        DEFAULT_INSTRUCT_PRESET_ID,
        include_str!("../presets/instruct/mistral_v3_tekken.json"),
    ),
    (
        uuid!("577f12bd-8138-47f6-98b9-09cbc9b6ad35"),
        include_str!("../presets/instruct/llama3_instruct.json"),
    ),
    (
        uuid!("89255468-b0b4-4283-a3ea-8a7fc743456d"),
        include_str!("../presets/instruct/chatml.json"),
    ),
    (
        uuid!("3559fdfd-713f-4948-905d-f6fa26594d35"),
        include_str!("../presets/instruct/phi.json"),
    ),
    (
        uuid!("7edf93af-c01c-4e11-8684-18f7cc87ee14"),
        include_str!("../presets/instruct/alpaca.json"),
    ),
];

const BUILTIN_CONTEXT: [(Uuid, &str); 1] = [(
    DEFAULT_CONTEXT_PRESET_ID,
    include_str!("../presets/template/default.json"),
)];

const BUILTIN_REASONING: [(Uuid, &str); 1] = [(
    DEEPSEEK_REASONING_PRESET_ID,
    include_str!("../presets/reasoning/deepseek.json"),
)];

/// A preset under its stable identity.
#[derive(Debug, Clone, PartialEq)]
pub struct Stored<T> {
    pub id: Uuid,
    pub preset: T,
}

/// A kind of global preset (ADR-0029): one whose Settings default in `config.toml` applies to
/// every session. Shown in lower case, as a sentence names it: `instruct`, `context` or
/// `reasoning`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PresetKind {
    Instruct,
    Context,
    Reasoning,
}

impl PresetKind {
    /// The kind's name, which also names it in the UUIDs the preset file import derives (see
    /// [`crate::identity::migrated_id`]), so it never changes.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Instruct => "instruct",
            Self::Context => "context",
            Self::Reasoning => "reasoning",
        }
    }

    /// The `config.toml` key that holds the kind's Settings default.
    pub fn setting(self) -> &'static str {
        match self {
            Self::Instruct => "instruct_preset",
            Self::Context => "template_preset",
            Self::Reasoning => "reasoning_preset",
        }
    }

    /// The preset used when Settings names none that is stored, which is never deleted.
    pub fn default_id(self) -> Uuid {
        match self {
            Self::Instruct => InstructPreset::DEFAULT_ID,
            Self::Context => ContextPreset::DEFAULT_ID,
            Self::Reasoning => ReasoningPreset::DEFAULT_ID,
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

impl fmt::Display for PresetKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A kind of instruct, context or reasoning preset: the free-text name each preset carries,
/// unique within its kind, and the rows every library of the kind starts with.
pub trait NamedPreset: Sized {
    const KIND: PresetKind;
    /// The preset that stands in for every choice naming none, which can never be deleted.
    const DEFAULT_ID: Uuid;
    /// The preset whose whole meaning is that it is empty: not editable, renamable or deletable.
    const LOCKED_ID: Option<Uuid>;

    fn name(&self) -> &str;
    fn set_name(&mut self, name: String);
    /// What is wrong with the content, which the editor shows beside the form. Empty for a
    /// preset that has nothing to check.
    fn diagnostics(&self) -> Vec<Diagnostic>;
    /// The bundled presets of the kind, the default first: the seed and the restore source.
    fn built_ins() -> Vec<Stored<Self>>;
}

macro_rules! named_preset {
    ($($preset:ty => $kind:expr, $default:expr, $locked:expr, $built_ins:path, $diagnostics:expr);+ $(;)?) => {$(
        impl NamedPreset for $preset {
            const KIND: PresetKind = $kind;
            const DEFAULT_ID: Uuid = $default;
            const LOCKED_ID: Option<Uuid> = $locked;

            fn name(&self) -> &str {
                &self.name
            }

            fn set_name(&mut self, name: String) {
                self.name = name;
            }

            fn diagnostics(&self) -> Vec<Diagnostic> {
                $diagnostics(self)
            }

            fn built_ins() -> Vec<Stored<Self>> {
                $built_ins()
            }
        }
    )+};
}

named_preset!(
    InstructPreset => PresetKind::Instruct, DEFAULT_INSTRUCT_PRESET_ID, Some(RAW_INSTRUCT_PRESET_ID),
        builtin_instruct_presets, |_: &InstructPreset| Vec::new();
    ContextPreset => PresetKind::Context, DEFAULT_CONTEXT_PRESET_ID, None, builtin_context_presets,
        ContextPreset::story_string_diagnostics;
    ReasoningPreset => PresetKind::Reasoning, OFF_REASONING_PRESET_ID, Some(OFF_REASONING_PRESET_ID),
        builtin_reasoning_presets, ReasoningPreset::thinking_block_diagnostics;
);

/// The preset called exactly `name`, matched case-sensitively.
pub fn find_by_name<'a, T: NamedPreset>(
    presets: &'a [Stored<T>],
    name: &str,
) -> Option<&'a Stored<T>> {
    presets.iter().find(|stored| stored.preset.name() == name)
}

#[expect(
    clippy::expect_used,
    reason = "the built-in presets are embedded at compile time; a parse failure is a build defect"
)]
fn parse_built_ins<T: DeserializeOwned>(table: &[(Uuid, &str)]) -> Vec<Stored<T>> {
    table
        .iter()
        .map(|&(id, json)| Stored {
            id,
            preset: serde_json::from_str(json).expect("a built-in preset parses"),
        })
        .collect()
}

/// The instruct presets every library starts with, the default first.
pub fn builtin_instruct_presets() -> Vec<Stored<InstructPreset>> {
    let mut presets = parse_built_ins(&BUILTIN_INSTRUCT);
    presets.push(Stored {
        id: RAW_INSTRUCT_PRESET_ID,
        preset: InstructPreset::raw(),
    });
    presets
}

/// The context presets every library starts with, the default first.
pub fn builtin_context_presets() -> Vec<Stored<ContextPreset>> {
    parse_built_ins(&BUILTIN_CONTEXT)
}

/// The reasoning presets every library starts with, the default first.
pub fn builtin_reasoning_presets() -> Vec<Stored<ReasoningPreset>> {
    let mut presets = vec![Stored {
        id: OFF_REASONING_PRESET_ID,
        preset: ReasoningPreset {
            name: "Off".to_owned(),
            ..ReasoningPreset::default()
        },
    }];
    presets.extend(parse_built_ins(&BUILTIN_REASONING));
    presets
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    fn names<T: NamedPreset>(presets: &[Stored<T>]) -> Vec<&str> {
        presets.iter().map(|stored| stored.preset.name()).collect()
    }

    #[test]
    fn the_built_ins_are_named_and_have_distinct_identities() {
        let instruct = builtin_instruct_presets();
        let context = builtin_context_presets();
        let reasoning = builtin_reasoning_presets();

        assert_eq!(
            names(&instruct),
            [
                "Mistral V3-Tekken",
                "Llama 3 Instruct",
                "ChatML",
                "Phi",
                "Alpaca",
                "Raw"
            ]
        );
        assert_eq!(names(&context), ["Default"]);
        assert_eq!(names(&reasoning), ["Off", "DeepSeek"]);
        let ids: HashSet<Uuid> = instruct
            .iter()
            .map(|stored| stored.id)
            .chain(context.iter().map(|stored| stored.id))
            .chain(reasoning.iter().map(|stored| stored.id))
            .collect();
        assert_eq!(ids.len(), instruct.len() + context.len() + reasoning.len());
    }

    #[test]
    fn a_name_is_found_only_by_its_exact_spelling() {
        let mut presets = builtin_reasoning_presets();
        presets.push(Stored {
            id: Uuid::new_v4(),
            preset: ReasoningPreset {
                name: "OFF".to_owned(),
                ..ReasoningPreset::default()
            },
        });

        let found = |name| find_by_name(&presets, name).map(|stored| stored.id);

        assert_eq!(found("Off"), Some(OFF_REASONING_PRESET_ID));
        assert_eq!(found("OFF"), Some(presets[2].id));
        assert_eq!(found("DeepSeek"), Some(DEEPSEEK_REASONING_PRESET_ID));
        assert_eq!(found("deepseek"), None);
        assert_eq!(found("missing"), None);
    }
}
