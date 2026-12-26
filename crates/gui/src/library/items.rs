//! The stored objects the Library shows as rows: how each is named, what its row says and what
//! can be done with it.

use std::path::PathBuf;

use adamantine_app::preset_store::{self, Origin, PresetEntry};
use adamantine_app::sampling_parameters::summary as sampling_summary;
use adamantine_app::system_prompts::PromptEntry;
use adamantine_app::worldbooks::WorldBookSummary;
use adamantine_core::macros::{self, Macro, MacroError};
use adamantine_core::preset::PresetKind;
use adamantine_core::sampling::{DEFAULT_SAMPLING_PRESET_ID, SamplingPreset};
use adamantine_core::text::folded_name;
use gpui::{App, Context, Pixels, SharedString, Window, px};
use uuid::Uuid;

use super::actions::{Act, Action};
use super::editing::Arrival;
use super::regex_list::ListedRule;
use super::request::{AnyPreset, ExportRequest, ItemId, LibraryRequest, RowItem};
use super::system_prompt_editor::SystemPromptEditorStart;
use super::theme_list::{
    ListedTheme, ThemeRequest, file_name, invalid_theme_selector, theme_selector,
};
use super::{Kind, Library, LibraryEvent, object_selector};

/// Names the row of the macro called `name` so headless tests can find it.
pub fn macro_row_selector(name: &str) -> String {
    format!("library-macro-row-{name}")
}

pub(super) const ROW_HEIGHT: Pixels = px(52.);
const SYSTEM_PROMPT_ROW_HEIGHT: Pixels = px(36.);

/// What tells a row from the others of its list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum RowId {
    Object(Uuid),
    /// The macro's folded name.
    Macro(String),
    Theme(String),
    InvalidThemeFile(PathBuf),
}

pub(super) enum Item {
    WorldBook(WorldBookSummary),
    SamplingPreset(SamplingPreset),
    GlobalPreset(PresetEntry<AnyPreset>),
    SystemPrompt(PromptEntry),
    RegexRule(ListedRule),
    Macro(ListedMacro),
    Theme(ListedTheme),
}

pub(super) struct ListedMacro {
    pub(super) stored: Macro,
    pub(super) error: Option<MacroError>,
}

impl ListedMacro {
    pub(super) fn new(stored: Macro) -> Self {
        Self {
            error: macros::validate(&stored.template).err(),
            stored,
        }
    }
}

impl RowId {
    pub(super) fn uuid(&self) -> Option<Uuid> {
        match self {
            Self::Object(id) => Some(*id),
            Self::Macro(_) | Self::Theme(_) | Self::InvalidThemeFile(_) => None,
        }
    }
}

impl ItemId {
    pub(super) fn row(&self) -> RowId {
        match self {
            Self::Card(card) => RowId::Object(card.uuid()),
            Self::Row(item) => RowId::Object(item.uuid()),
            Self::SystemPrompt(id) | Self::RegexRule(id) => RowId::Object(*id),
            Self::Macro(name) => RowId::Macro(folded_name(name)),
        }
    }
}

fn entry_count(entries: usize) -> String {
    match entries {
        1 => "1 entry".to_owned(),
        count => format!("{count} entries"),
    }
}

/// Why the object cannot be deleted, which for a locked preset is also why it cannot be changed.
pub(super) fn kept_reason(item: &Item) -> Option<SharedString> {
    match item {
        Item::SamplingPreset(preset) => (preset.id == DEFAULT_SAMPLING_PRESET_ID)
            .then(|| "The Default preset cannot be deleted".into()),
        Item::GlobalPreset(entry) if entry.locked => {
            Some("A locked preset cannot be changed or deleted".into())
        }
        Item::GlobalPreset(entry) => {
            let kind = entry.preset.kind();
            (entry.id == kind.default_id())
                .then(|| format!("The built-in {kind} default cannot be deleted").into())
        }
        Item::WorldBook(_)
        | Item::SystemPrompt(_)
        | Item::RegexRule(_)
        | Item::Macro(_)
        | Item::Theme(_) => None,
    }
}

impl Item {
    pub(super) fn id(&self) -> RowId {
        match self {
            Self::WorldBook(book) => RowId::Object(book.id),
            Self::SamplingPreset(preset) => RowId::Object(preset.id),
            Self::GlobalPreset(entry) => RowId::Object(entry.id),
            Self::SystemPrompt(entry) => RowId::Object(entry.prompt.id),
            Self::RegexRule(listed) => RowId::Object(listed.stored.id),
            Self::Macro(listed) => RowId::Macro(folded_name(&listed.stored.name)),
            Self::Theme(theme) => theme.id(),
        }
    }

    /// What the row shows as its name, and what the filter matches.
    pub(super) fn name(&self) -> &str {
        match self {
            Self::WorldBook(book) => &book.name,
            Self::SamplingPreset(preset) => &preset.name,
            Self::GlobalPreset(entry) => entry.preset.name(),
            Self::SystemPrompt(entry) => &entry.prompt.name,
            Self::RegexRule(listed) => &listed.stored.rule.name,
            Self::Macro(listed) => &listed.stored.name,
            Self::Theme(theme) => theme.name(),
        }
    }

    /// Names the row of an object of `kind` so headless tests can find it.
    pub(super) fn selector(&self, kind: Kind) -> String {
        match self.id() {
            RowId::Object(id) => object_selector(kind, id),
            RowId::Macro(_) => macro_row_selector(self.name()),
            RowId::Theme(name) => theme_selector(&name),
            RowId::InvalidThemeFile(path) => invalid_theme_selector(&file_name(&path)),
        }
    }

    pub(super) fn height(&self) -> Pixels {
        match self {
            Self::SystemPrompt(_) => SYSTEM_PROMPT_ROW_HEIGHT,
            Self::Theme(theme) => theme.height(),
            Self::WorldBook(_)
            | Self::SamplingPreset(_)
            | Self::GlobalPreset(_)
            | Self::RegexRule(_)
            | Self::Macro(_) => ROW_HEIGHT,
        }
    }

    /// Whether it is a macro whose template cannot expand, which its row and label say.
    pub(super) fn is_invalid_macro(&self) -> bool {
        matches!(self, Self::Macro(listed) if listed.error.is_some())
    }

    /// The markdown the details show, when the object holds any.
    pub(super) fn markdown(&self) -> Option<&str> {
        match self {
            Self::SystemPrompt(entry) => Some(entry.prompt.content.as_str()),
            Self::Macro(listed) => Some(listed.stored.template.as_str()),
            Self::WorldBook(_)
            | Self::SamplingPreset(_)
            | Self::GlobalPreset(_)
            | Self::RegexRule(_)
            | Self::Theme(_) => None,
        }
        .filter(|text| !text.is_empty())
    }

    /// What can be done with the object, in the order its menu lists it.
    pub(super) fn actions(&self) -> Vec<Action> {
        let id = self.id();
        let edit = move |library: &mut Library, window: &mut Window, cx: &mut Context<Library>| {
            library.edit_row(&id, Arrival::List, window, cx).ok();
        };
        let duplicate = |item| Action::asks(Act::Duplicate, LibraryRequest::Duplicate(item));
        let export = |request| Action::asks(Act::Export, LibraryEvent::Export(request));
        let kept = kept_reason(self);
        match self {
            Self::WorldBook(book) => {
                let item = RowItem::WorldBook(book.id);
                vec![
                    Action::runs(Act::Edit, edit),
                    Action::renames(item),
                    duplicate(item),
                    export(ExportRequest::WorldBook(book.id)),
                    Action::deletes(ItemId::Row(item)),
                ]
            }
            Self::SamplingPreset(preset) => {
                let item = RowItem::SamplingPreset(preset.id);
                vec![
                    Action::opens(Act::Edit, edit),
                    Action::renames(item),
                    duplicate(item),
                    Action::deletes(ItemId::Row(item)).unless(kept),
                ]
            }
            Self::GlobalPreset(entry) => {
                let (kind, id) = (entry.preset.kind(), entry.id);
                let item = RowItem::GlobalPreset(kind, id);
                let locked = kept.clone().filter(|_| entry.locked);
                let restore = (entry.origin == Origin::EditedBuiltIn)
                    .then(|| Action::asks(Act::Restore, LibraryRequest::Restore(kind, id)));
                [
                    Action::opens(Act::Edit, edit).unless(locked.clone()),
                    Action::renames(item).unless(locked),
                    duplicate(item),
                    export(ExportRequest::GlobalPreset(kind, id)),
                ]
                .into_iter()
                .chain(restore)
                .chain([Action::deletes(ItemId::Row(item)).unless(kept)])
                .collect()
            }
            Self::SystemPrompt(entry) => {
                let id = entry.prompt.id;
                let duplicate = Action::opens(Act::Duplicate, move |library, window, cx| {
                    let start = SystemPromptEditorStart::Duplicate(id);
                    library
                        .open_system_prompt_draft(start, Arrival::List, window, cx)
                        .ok();
                });
                if entry.prompt.builtin {
                    return vec![Action::opens(Act::Edit, edit), duplicate];
                }
                vec![
                    Action::opens(Act::Edit, edit),
                    duplicate,
                    Action::deletes(ItemId::SystemPrompt(id)),
                ]
            }
            Self::RegexRule(listed) => {
                let id = listed.stored.id;
                let change = |act, request: LibraryRequest| {
                    Action::runs(act, move |library, _, cx| {
                        library.request_regex_change(request.clone(), cx);
                    })
                };
                vec![
                    Action::opens(Act::Edit, edit),
                    change(Act::Duplicate, LibraryRequest::DuplicateRule(id)),
                    change(Act::Delete, LibraryRequest::Delete(ItemId::RegexRule(id))),
                ]
            }
            Self::Macro(listed) => {
                let name = listed.stored.name.clone();
                let id = self.id();
                vec![
                    Action::opens(Act::Edit, edit),
                    Action::opens(Act::Duplicate, move |library, window, cx| {
                        library.duplicate_macro(&id, window, cx);
                    }),
                    export(ExportRequest::Macro(name.clone())),
                    Action::deletes(ItemId::Macro(name)),
                ]
            }
            Self::Theme(theme) => {
                let editable = theme.editable().then(|| Action::runs(Act::Edit, edit));
                let valid = theme.preview().map(|preview| {
                    let name = preview.name.clone();
                    let export = ThemeRequest::Export {
                        name: name.clone(),
                        source: preview.source.clone(),
                    };
                    [
                        Action::runs(Act::Duplicate, move |library, window, cx| {
                            library.duplicate_theme(&name, Arrival::List, window, cx);
                        }),
                        Action::asks(Act::Export, export),
                    ]
                });
                let file = theme.file().map(|(path, name)| {
                    let path = path.to_owned();
                    let name = name.map(str::to_owned);
                    [
                        Action::asks(Act::ShowInFolder, ThemeRequest::ShowInFolder(path.clone())),
                        Action::asks(Act::Delete, ThemeRequest::Delete { path, name }),
                    ]
                });
                editable
                    .into_iter()
                    .chain(valid.into_iter().flatten())
                    .chain(file.into_iter().flatten())
                    .collect()
            }
        }
    }
}

impl Library {
    /// The preset of `kind` that Settings › Generation uses.
    pub(super) fn settings_default(&self, kind: PresetKind, cx: &App) -> Uuid {
        let stored = self.browser.stored(kind.into()).unwrap_or_default();
        let ids = stored.iter().filter_map(|item| match item {
            Item::GlobalPreset(entry) => Some(entry.id),
            _ => None,
        });
        preset_store::settings_default(kind, ids, self.settings.read(cx).saved())
    }

    /// What says where `entry` comes from and how it is used: Default, Built-in and Locked.
    pub(super) fn badges(&self, entry: &PresetEntry<AnyPreset>, cx: &App) -> String {
        let is_default = entry.id == self.settings_default(entry.preset.kind(), cx);
        let origin = match entry.origin {
            Origin::Authored => None,
            Origin::BuiltIn => Some("Built-in"),
            Origin::EditedBuiltIn => Some("Edited built-in"),
        };
        let badges: Vec<_> = [
            is_default.then_some("Default"),
            origin,
            entry.locked.then_some("Locked"),
        ]
        .into_iter()
        .flatten()
        .collect();
        badges.join(", ")
    }

    /// The muted line under the name in the row of `item`, for a kind whose rows have one.
    pub(super) fn row_summary(&self, item: &Item, cx: &App) -> Option<String> {
        match item {
            Item::WorldBook(book) => Some(format!(
                "{}, {} enabled",
                entry_count(book.entries),
                book.enabled
            )),
            Item::SamplingPreset(preset) => Some(sampling_summary(&preset.params)),
            Item::GlobalPreset(entry) => Some(self.badges(entry, cx)),
            Item::Macro(listed) => Some(
                listed
                    .stored
                    .template
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .to_owned(),
            ),
            Item::SystemPrompt(_) | Item::RegexRule(_) | Item::Theme(_) => None,
        }
    }

    /// What a screen reader says for the row of `item`.
    pub(super) fn row_label(&self, item: &Item, cx: &App) -> String {
        match item {
            Item::RegexRule(listed) => listed.label(),
            Item::Theme(theme) => theme.label(cx),
            Item::SamplingPreset(_) | Item::SystemPrompt(_) => item.name().to_owned(),
            Item::WorldBook(_) | Item::GlobalPreset(_) | Item::Macro(_) => {
                let invalid = item.is_invalid_macro().then(|| "Invalid".to_owned());
                let mut parts = vec![item.name().to_owned()];
                parts.extend(self.row_summary(item, cx));
                parts.extend(invalid);
                parts.retain(|part| !part.is_empty());
                parts.join(", ")
            }
        }
    }
}
