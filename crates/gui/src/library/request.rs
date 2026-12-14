//! What the Library asks to be changed, asked about or written to a file, as one request for every
//! kind the database stores, and the lists that show what a change left. Themes are files, which
//! [`ThemeRequest`](super::ThemeRequest) and [`ThemeDraftRequest`](super::ThemeDraftRequest) change.

use adamantine_app::characters::LibraryEntries;
use adamantine_app::preset_store::PresetEntry;
use adamantine_app::system_prompts::PromptEntry;
pub(crate) use adamantine_app::turn_prompt_preview::PresetDraft as AnyPreset;
use adamantine_app::worldbooks::WorldBookSummary;
use adamantine_core::macros::Macro;
use adamantine_core::preset::{ContextPreset, InstructPreset, PresetKind, ReasoningPreset};
use adamantine_core::regex_rules::StoredRegexRule;
use adamantine_core::sampling::SamplingPreset;
use uuid::Uuid;

use super::Kind;
use super::character_editor::CharacterSave;
use super::editor::EditorId;
use super::macro_editor::MacroDraft;
use super::persona_editor::PersonaSave;
use super::preset_form::GlobalDraft;
use super::regex_editor::RegexDraft;
use super::sampling_editor::PresetDraft;
use super::system_prompt_editor::SystemPromptDraft;
use super::world_book_draft::WorldBookDraft;
use crate::portrait::PortraitId;

/// Evaluates `$body` with `$T` naming the preset type of the [`PresetKind`] `$kind`.
macro_rules! with_preset_kind {
    ($kind:expr, $T:ident => $body:expr) => {
        match $kind {
            adamantine_core::preset::PresetKind::Instruct => {
                type $T = adamantine_core::preset::InstructPreset;
                $body
            }
            adamantine_core::preset::PresetKind::Context => {
                type $T = adamantine_core::preset::ContextPreset;
                $body
            }
            adamantine_core::preset::PresetKind::Reasoning => {
                type $T = adamantine_core::preset::ReasoningPreset;
                $body
            }
        }
    };
}
pub(crate) use with_preset_kind;

/// A stored object that is renamed in its row, and whose copy is stored as soon as it is asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum RowItem {
    WorldBook(Uuid),
    SamplingPreset(Uuid),
    GlobalPreset(PresetKind, Uuid),
}

/// A stored object of any kind.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ItemId {
    Card(PortraitId),
    Row(RowItem),
    SystemPrompt(Uuid),
    RegexRule(Uuid),
    /// The macro of this name, however it is capitalised.
    Macro(String),
}

impl ItemId {
    /// The kind the Library shows the object under.
    pub(crate) fn kind(&self) -> Kind {
        match self {
            Self::Card(PortraitId::Character(_)) => Kind::Character,
            Self::Card(PortraitId::Persona(_)) => Kind::Persona,
            Self::Row(RowItem::WorldBook(_)) => Kind::WorldBook,
            Self::Row(RowItem::SamplingPreset(_)) => Kind::SamplingPreset,
            Self::Row(RowItem::GlobalPreset(kind, _)) => (*kind).into(),
            Self::SystemPrompt(_) => Kind::SystemPrompt,
            Self::RegexRule(_) => Kind::RegexRule,
            Self::Macro(_) => Kind::Macro,
        }
    }

    pub(crate) fn list(&self) -> StoredList {
        match self {
            Self::Card(_) => StoredList::Cards,
            Self::Row(row) => row.list(),
            Self::SystemPrompt(_) => StoredList::SystemPrompts,
            Self::RegexRule(_) => StoredList::RegexRules,
            Self::Macro(_) => StoredList::Macros,
        }
    }

    /// The UUID a log names the object by. A macro has none, only the name the user gave it, which
    /// no log may hold.
    pub(crate) fn uuid(&self) -> Option<Uuid> {
        match self {
            Self::Card(card) => Some(card.uuid()),
            Self::Row(item) => Some(item.uuid()),
            Self::SystemPrompt(id) | Self::RegexRule(id) => Some(*id),
            Self::Macro(_) => None,
        }
    }
}

impl RowItem {
    pub(super) fn uuid(self) -> Uuid {
        match self {
            Self::WorldBook(id) | Self::SamplingPreset(id) | Self::GlobalPreset(_, id) => id,
        }
    }

    fn list(self) -> StoredList {
        match self {
            Self::WorldBook(_) => StoredList::WorldBooks,
            Self::SamplingPreset(_) => StoredList::SamplingPresets,
            Self::GlobalPreset(kind, _) => StoredList::GlobalPresets(kind),
        }
    }
}

/// What an editor stores: over the object its draft names, or as a new one when it names none.
#[derive(Clone, PartialEq)]
pub(crate) enum Draft {
    Character(CharacterSave),
    Persona(PersonaSave),
    WorldBook(WorldBookDraft),
    SamplingPreset(PresetDraft),
    InstructPreset(GlobalDraft<InstructPreset>),
    ContextPreset(GlobalDraft<ContextPreset>),
    ReasoningPreset(GlobalDraft<ReasoningPreset>),
    SystemPrompt(SystemPromptDraft),
    RegexRule(RegexDraft),
    Macro(MacroDraft),
}

impl From<GlobalDraft<InstructPreset>> for Draft {
    fn from(draft: GlobalDraft<InstructPreset>) -> Self {
        Self::InstructPreset(draft)
    }
}

impl From<GlobalDraft<ContextPreset>> for Draft {
    fn from(draft: GlobalDraft<ContextPreset>) -> Self {
        Self::ContextPreset(draft)
    }
}

impl From<GlobalDraft<ReasoningPreset>> for Draft {
    fn from(draft: GlobalDraft<ReasoningPreset>) -> Self {
        Self::ReasoningPreset(draft)
    }
}

impl Draft {
    /// The stored card whose picture the draft replaces, if it does.
    pub(crate) fn replaces_picture_of(&self) -> Option<PortraitId> {
        match self {
            Self::Character(draft) => {
                draft.picture_png.as_ref()?;
                draft.id.clone().map(Into::into)
            }
            Self::Persona(draft) => {
                draft.picture_png.as_ref()?;
                draft.id.clone().map(Into::into)
            }
            _ => None,
        }
    }

    /// The object the draft is stored over, once it is stored.
    pub(crate) fn item(&self) -> Option<ItemId> {
        Some(match self {
            Self::Character(draft) => ItemId::Card(draft.id.clone()?.into()),
            Self::Persona(draft) => ItemId::Card(draft.id.clone()?.into()),
            Self::WorldBook(draft) => ItemId::Row(RowItem::WorldBook(draft.id?)),
            Self::SamplingPreset(draft) => ItemId::Row(RowItem::SamplingPreset(draft.id?)),
            Self::InstructPreset(draft) => draft.item()?,
            Self::ContextPreset(draft) => draft.item()?,
            Self::ReasoningPreset(draft) => draft.item()?,
            Self::SystemPrompt(draft) => ItemId::SystemPrompt(draft.id?),
            Self::RegexRule(draft) => ItemId::RegexRule(draft.id?),
            Self::Macro(draft) => ItemId::Macro(draft.original_name.clone()?),
        })
    }

    fn list(&self) -> StoredList {
        match self {
            Self::Character(_) | Self::Persona(_) => StoredList::Cards,
            Self::WorldBook(_) => StoredList::WorldBooks,
            Self::SamplingPreset(_) => StoredList::SamplingPresets,
            Self::InstructPreset(_) => StoredList::GlobalPresets(PresetKind::Instruct),
            Self::ContextPreset(_) => StoredList::GlobalPresets(PresetKind::Context),
            Self::ReasoningPreset(_) => StoredList::GlobalPresets(PresetKind::Reasoning),
            Self::SystemPrompt(_) => StoredList::SystemPrompts,
            Self::RegexRule(_) => StoredList::RegexRules,
            Self::Macro(_) => StoredList::Macros,
        }
    }
}

/// A change to what the database stores. Its outcome reaches the Library that asked, or a toast
/// where nothing of that Library shows it any more.
#[derive(Clone, PartialEq)]
pub(crate) enum LibraryRequest {
    /// Answered by [`Library::draft_saved`](super::Library::draft_saved) or
    /// [`Library::refused`](super::Library::refused).
    Save(EditorId, Box<Draft>),
    /// Answered by [`Library::rename_answered`](super::Library::rename_answered).
    Rename(RowItem, String),
    Duplicate(RowItem),
    /// Delete the object once the user confirms it. Answered by
    /// [`Library::deleted`](super::Library::deleted).
    Delete(ItemId),
    /// Reset the built-in to its bundled copy once the user confirms it.
    Restore(PresetKind, Uuid),
    /// Store every deleted built-in of the kind again.
    RestoreDeleted(PresetKind),
    /// Store this PNG as the card's picture.
    ChangePicture(PortraitId, Vec<u8>),
    /// Attach the World book to every session, or stop.
    SetGlobal {
        id: Uuid,
        global: bool,
    },
    SetRuleEnabled {
        id: Uuid,
        enabled: bool,
    },
    DuplicateRule(Uuid),
    /// Move the rule to just before `followers`, the rules the list already shows after it, in
    /// their order. Names the rules because a place in the list no longer holds once a change
    /// asked for earlier is stored.
    MoveRule {
        id: Uuid,
        followers: Vec<Uuid>,
    },
}

/// When the list that shows a change is read again after it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Relists {
    /// The change leaves what the list holds as it is.
    Never,
    OnceStored,
    /// Also when the change failed, which may have left a part of itself stored.
    Always,
    /// As [`Self::Always`], because the Library shows the change as made as soon as it is asked
    /// for, which a failure undoes.
    ShownAtOnce,
}

impl LibraryRequest {
    pub(super) fn save(editor: EditorId, draft: Draft) -> Self {
        Self::Save(editor, Box::new(draft))
    }

    /// The list that shows what the change leaves.
    pub(crate) fn list(&self) -> StoredList {
        match self {
            Self::Save(_, draft) => draft.list(),
            Self::Rename(row, _) | Self::Duplicate(row) => row.list(),
            Self::Delete(item) => item.list(),
            Self::Restore(kind, _) | Self::RestoreDeleted(kind) => StoredList::GlobalPresets(*kind),
            Self::ChangePicture(..) => StoredList::Cards,
            Self::SetGlobal { .. } => StoredList::WorldBooks,
            Self::SetRuleEnabled { .. } | Self::DuplicateRule(_) | Self::MoveRule { .. } => {
                StoredList::RegexRules
            }
        }
    }

    /// The stored object that is changed, or copied. `None` for a new one, and for the deleted
    /// built-ins, which are restored together.
    pub(crate) fn item(&self) -> Option<ItemId> {
        match self {
            Self::Save(_, draft) => draft.item(),
            Self::Rename(row, _) | Self::Duplicate(row) => Some(ItemId::Row(*row)),
            Self::Delete(item) => Some(item.clone()),
            Self::Restore(kind, id) => Some(ItemId::Row(RowItem::GlobalPreset(*kind, *id))),
            Self::RestoreDeleted(_) => None,
            Self::ChangePicture(card, _) => Some(ItemId::Card(card.clone())),
            Self::SetGlobal { id, .. } => Some(ItemId::Row(RowItem::WorldBook(*id))),
            Self::SetRuleEnabled { id, .. }
            | Self::DuplicateRule(id)
            | Self::MoveRule { id, .. } => Some(ItemId::RegexRule(*id)),
        }
    }

    pub(crate) fn relists(&self) -> Relists {
        match self {
            Self::Delete(_) => Relists::Always,
            Self::SetRuleEnabled { .. } | Self::MoveRule { .. } => Relists::ShownAtOnce,
            Self::ChangePicture(..) => Relists::Never,
            Self::Save(..)
            | Self::Rename(..)
            | Self::Duplicate(_)
            | Self::Restore(..)
            | Self::RestoreDeleted(_)
            | Self::SetGlobal { .. }
            | Self::DuplicateRule(_) => Relists::OnceStored,
        }
    }

    /// Whether the change can write `config.toml` too, which names the global World books, the
    /// default persona and the presets in use.
    pub(crate) fn writes_settings(&self) -> bool {
        match self {
            Self::SetGlobal { .. } => true,
            Self::Delete(item) => match item {
                ItemId::Card(PortraitId::Persona(_))
                | ItemId::Row(RowItem::WorldBook(_) | RowItem::GlobalPreset(..)) => true,
                ItemId::Card(PortraitId::Character(_))
                | ItemId::Row(RowItem::SamplingPreset(_))
                | ItemId::SystemPrompt(_)
                | ItemId::RegexRule(_)
                | ItemId::Macro(_) => false,
            },
            Self::Save(..)
            | Self::Rename(..)
            | Self::Duplicate(_)
            | Self::Restore(..)
            | Self::RestoreDeleted(_)
            | Self::ChangePicture(..)
            | Self::SetRuleEnabled { .. }
            | Self::DuplicateRule(_)
            | Self::MoveRule { .. } => false,
        }
    }

    /// The change as a log names it.
    pub(crate) fn operation(&self) -> &'static str {
        match self {
            Self::Save(..) => "save",
            Self::Rename(..) => "rename",
            Self::Duplicate(_) | Self::DuplicateRule(_) => "duplicate",
            Self::Delete(_) => "delete",
            Self::Restore(..) => "restore",
            Self::RestoreDeleted(_) => "restore_deleted",
            Self::ChangePicture(..) => "change_picture",
            Self::SetGlobal { .. } => "set_global",
            Self::SetRuleEnabled { .. } => "set_enabled",
            Self::MoveRule { .. } => "move",
        }
    }
}

/// A stored object to write to a file the user chooses.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ExportRequest {
    WorldBook(Uuid),
    GlobalPreset(PresetKind, Uuid),
    Macro(String),
}

/// What the Library lists with one reading of the database.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum StoredList {
    /// The characters and personas.
    Cards,
    WorldBooks,
    SamplingPresets,
    GlobalPresets(PresetKind),
    SystemPrompts,
    RegexRules,
    Macros,
}

impl StoredList {
    pub(crate) const ALL: [Self; 9] = [
        Self::Cards,
        Self::WorldBooks,
        Self::SamplingPresets,
        Self::GlobalPresets(PresetKind::Instruct),
        Self::GlobalPresets(PresetKind::Context),
        Self::GlobalPresets(PresetKind::Reasoning),
        Self::SystemPrompts,
        Self::RegexRules,
        Self::Macros,
    ];

    /// The list as one that could not be read because of `error`.
    pub(crate) fn unread(self, error: anyhow::Error) -> Listing {
        match self {
            Self::Cards => Listing::Cards(Err(error)),
            Self::WorldBooks => Listing::WorldBooks(Err(error)),
            Self::SamplingPresets => Listing::SamplingPresets(Err(error)),
            Self::GlobalPresets(kind) => Listing::GlobalPresets(kind, Err(error)),
            Self::SystemPrompts => Listing::SystemPrompts(Err(error)),
            Self::RegexRules => Listing::RegexRules(Err(error)),
            Self::Macros => Listing::Macros(Err(error)),
        }
    }
}

/// A [`StoredList`] as it was read, or why it could not be.
pub(crate) enum Listing {
    Cards(anyhow::Result<LibraryEntries>),
    WorldBooks(anyhow::Result<Vec<WorldBookSummary>>),
    SamplingPresets(anyhow::Result<Vec<SamplingPreset>>),
    GlobalPresets(PresetKind, anyhow::Result<Vec<PresetEntry<AnyPreset>>>),
    SystemPrompts(anyhow::Result<Vec<PromptEntry>>),
    RegexRules(anyhow::Result<Vec<StoredRegexRule>>),
    Macros(anyhow::Result<Vec<Macro>>),
}
