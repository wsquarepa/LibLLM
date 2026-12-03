//! The one import engine behind `admc import` and the app's Import view (ADR-0023).
//!
//! The engine owns detection order, forced kinds, size checks and per-item results. Each
//! importable kind is an adapter module declaring its extensions, signature, parser with size
//! cap, per-item preview line and storage operations. The engine never interprets storage keys:
//! a [`StoredItem`] carries one opaquely, so a kind's key scheme can change behind its adapter.
//!
//! Every kind but Theme is stored in the database. A theme is a file of the themes folder
//! (ADR-0025), so the database operations here refuse it with [`ImportError::NotInDatabase`],
//! and the batch's stored names and commit reach themes through the theme store.

mod batch;
mod character_card;
mod commit;
mod context;
mod instruct;
mod macro_file;
mod persona;
mod preset;
mod preset_export;
mod reasoning;
mod sampling;
mod system_prompt;
mod theme;
mod world_book;

use std::collections::HashSet;
use std::fmt;
use std::io::Read;
use std::path::{Path, PathBuf};

use adamantine_core::character::{CharacterCard, CharacterError};
use adamantine_core::macros::{Macro, MacroError, MacroNameError};
use adamantine_core::persona::PersonaFile;
use adamantine_core::preset::{ContextPreset, InstructPreset, ReasoningPreset};
use adamantine_core::system_prompt::SystemPromptFile;
use adamantine_core::text::folded_name;
use adamantine_core::worldinfo::{ParseWorldBookError, WorldBook};
use adamantine_storage::DbError;
use adamantine_storage::db::Database;
use serde_json::{Map, Value};

use crate::presets::PresetKind;
use crate::sampling_presets::SamplingDocument;
use crate::theme_store::{ThemeStoreError, ThemeWriteError, theme_name_key};

pub use self::batch::{BatchEntry, CollisionChoice, Resolution, StoredNames, Taken, resolve};
pub use self::commit::{CommitError, CommitRow, commit};

/// A kind of stored item an import can produce.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ImportKind {
    CharacterCard,
    WorldBook,
    Persona,
    SystemPrompt,
    /// A theme of a toolkit theme set, which only the desktop app imports.
    Theme,
    Instruct,
    Context,
    Reasoning,
    Sampling,
    Macro,
}

/// What a signature can say a file is: one kind of item, or a SillyTavern master export, which
/// holds items of several kinds and so is no kind of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Format {
    Kind(ImportKind),
    MasterExport,
}

/// The formats that detection tries, in the fixed order of ADR-0023: macro, each preset format
/// (the master export, then instruct, context, reasoning and sampling), World book, theme set,
/// then Character card. A new signature-keyed kind registers by taking its place here. Persona
/// and System prompt have no signature, so a file of theirs is never detected and needs its kind
/// chosen.
const DETECTION_ORDER: [Format; 9] = [
    Format::Kind(ImportKind::Macro),
    Format::MasterExport,
    Format::Kind(ImportKind::Instruct),
    Format::Kind(ImportKind::Context),
    Format::Kind(ImportKind::Reasoning),
    Format::Kind(ImportKind::Sampling),
    Format::Kind(ImportKind::WorldBook),
    Format::Kind(ImportKind::Theme),
    Format::Kind(ImportKind::CharacterCard),
];

const ALL_KINDS: [ImportKind; 10] = [
    ImportKind::CharacterCard,
    ImportKind::WorldBook,
    ImportKind::Persona,
    ImportKind::SystemPrompt,
    ImportKind::Theme,
    ImportKind::Instruct,
    ImportKind::Context,
    ImportKind::Reasoning,
    ImportKind::Sampling,
    ImportKind::Macro,
];

/// The kinds stored in the database.
const DATABASE_KINDS: [ImportKind; 9] = [
    ImportKind::CharacterCard,
    ImportKind::WorldBook,
    ImportKind::Persona,
    ImportKind::SystemPrompt,
    ImportKind::Instruct,
    ImportKind::Context,
    ImportKind::Reasoning,
    ImportKind::Sampling,
    ImportKind::Macro,
];

/// Where an import runs, which decides the kinds it offers: those it lists, detects and names
/// as candidates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportSurface {
    /// The Import view, which offers every kind.
    DesktopApp,
    /// `admc import`, which offers every kind but Theme, since themes have no `admc` surface.
    Admc,
}

impl ImportSurface {
    pub fn offers(self, kind: ImportKind) -> bool {
        match self {
            Self::DesktopApp => true,
            Self::Admc => kind != ImportKind::Theme,
        }
    }
}

impl ImportKind {
    /// The lowercase file extensions, without the dot, that this kind's parser reads.
    pub fn extensions(self) -> &'static [&'static str] {
        match self {
            Self::CharacterCard => character_card::EXTENSIONS,
            Self::WorldBook => world_book::EXTENSIONS,
            Self::Persona => persona::EXTENSIONS,
            Self::SystemPrompt => system_prompt::EXTENSIONS,
            Self::Theme => theme::EXTENSIONS,
            Self::Instruct => instruct::EXTENSIONS,
            Self::Context => context::EXTENSIONS,
            Self::Reasoning => reasoning::EXTENSIONS,
            Self::Sampling => sampling::EXTENSIONS,
            Self::Macro => macro_file::EXTENSIONS,
        }
    }

    /// The largest file, in bytes, this kind's parser reads for the given lowercase extension.
    fn size_cap(self, extension: &str) -> u64 {
        match self {
            Self::CharacterCard => character_card::size_cap(extension),
            Self::WorldBook => world_book::SIZE_CAP,
            Self::Persona => persona::SIZE_CAP,
            Self::SystemPrompt => system_prompt::SIZE_CAP,
            Self::Theme => theme::SIZE_CAP,
            Self::Instruct => instruct::SIZE_CAP,
            Self::Context => context::SIZE_CAP,
            Self::Reasoning => reasoning::SIZE_CAP,
            Self::Sampling => sampling::SIZE_CAP,
            Self::Macro => macro_file::SIZE_CAP,
        }
    }

    fn accepts(self, extension: &str) -> bool {
        self.extensions().contains(&extension)
    }

    fn signature_matches(self, file: &FileContent<'_>) -> bool {
        match self {
            Self::CharacterCard => character_card::signature_matches(file),
            Self::WorldBook => world_book::signature_matches(file),
            Self::Theme => theme::signature_matches(file),
            Self::Instruct => instruct::signature_matches(file),
            Self::Context => context::signature_matches(file),
            Self::Reasoning => reasoning::signature_matches(file),
            Self::Sampling => sampling::signature_matches(file),
            Self::Macro => macro_file::signature_matches(file),
            Self::Persona | Self::SystemPrompt => false,
        }
    }

    /// The key the adapter compares names under: two names with one key collide.
    fn name_key(self, name: &str) -> String {
        match self {
            Self::CharacterCard
            | Self::WorldBook
            | Self::Persona
            | Self::SystemPrompt
            | Self::Instruct
            | Self::Context
            | Self::Reasoning
            | Self::Sampling
            | Self::Macro => folded_name(name),
            Self::Theme => theme_name_key(name),
        }
    }

    /// `name` made unique by `number`, as Rename numbers it: `name (2)`, except `name-2` for a
    /// Macro, whose name cannot hold whitespace.
    fn numbered_name(self, name: &str, number: u64) -> String {
        match self {
            Self::CharacterCard
            | Self::WorldBook
            | Self::Persona
            | Self::SystemPrompt
            | Self::Theme
            | Self::Instruct
            | Self::Context
            | Self::Reasoning
            | Self::Sampling => format!("{name} ({number})"),
            Self::Macro => macro_file::numbered_name(name, number),
        }
    }

    fn parse(self, file: &FileContent<'_>) -> Result<Vec<ImportItem>, ImportError> {
        match self {
            Self::CharacterCard => character_card::parse(file).map(|card| vec![card]),
            Self::WorldBook => world_book::parse(file).map(|book| vec![book]),
            Self::Persona => persona::parse(file).map(|persona| vec![persona]),
            Self::SystemPrompt => system_prompt::parse(file).map(|prompt| vec![prompt]),
            Self::Theme => theme::parse(file),
            Self::Instruct => instruct::parse(file).map(|preset| vec![preset]),
            Self::Context => context::parse(file).map(|preset| vec![preset]),
            Self::Reasoning => reasoning::parse(file).map(|preset| vec![preset]),
            Self::Sampling => sampling::parse(file).map(|preset| vec![preset]),
            Self::Macro => macro_file::parse(file).map(|stored| vec![stored]),
        }
    }
}

impl Format {
    fn accepts(self, extension: &str) -> bool {
        match self {
            Self::Kind(kind) => kind.accepts(extension),
            Self::MasterExport => preset_export::EXTENSIONS.contains(&extension),
        }
    }

    /// The master export is read wherever presets are: it has no kind `surface` could withhold.
    fn offered_by(self, surface: ImportSurface) -> bool {
        match self {
            Self::Kind(kind) => surface.offers(kind),
            Self::MasterExport => true,
        }
    }

    fn size_cap(self, extension: &str) -> u64 {
        match self {
            Self::Kind(kind) => kind.size_cap(extension),
            Self::MasterExport => preset_export::SIZE_CAP,
        }
    }

    fn signature_matches(self, file: &FileContent<'_>) -> bool {
        match self {
            Self::Kind(kind) => kind.signature_matches(file),
            Self::MasterExport => preset_export::signature_matches(file),
        }
    }

    fn parse(self, file: &FileContent<'_>) -> Result<Vec<ImportItem>, ImportError> {
        match self {
            Self::Kind(kind) => kind.parse(file),
            Self::MasterExport => preset_export::parse(file),
        }
    }
}

impl From<PresetKind> for ImportKind {
    fn from(kind: PresetKind) -> Self {
        match kind {
            PresetKind::Instruct => Self::Instruct,
            PresetKind::Context => Self::Context,
            PresetKind::Reasoning => Self::Reasoning,
        }
    }
}

impl fmt::Display for ImportKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::CharacterCard => "Character card",
            Self::WorldBook => "World book",
            Self::Persona => "Persona",
            Self::SystemPrompt => "System prompt",
            Self::Theme => "Theme",
            Self::Instruct => "Instruct preset",
            Self::Context => "Context preset",
            Self::Reasoning => "Reasoning preset",
            Self::Sampling => "Sampling preset",
            Self::Macro => "Macro",
        })
    }
}

impl fmt::Display for Format {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Kind(kind) => kind.fmt(f),
            Self::MasterExport => f.write_str("Master export"),
        }
    }
}

/// One item a file yields, ready to insert or to replace a stored item with.
#[derive(Clone, Debug)]
pub enum ImportItem {
    /// A card and, for a PNG card, the original file bytes kept as its picture (ADR-0014).
    CharacterCard {
        card: Box<CharacterCard>,
        picture: Option<Vec<u8>>,
        /// The recognised card fields the file held that the card does not keep, for the preview.
        dropped: Vec<String>,
    },
    WorldBook(WorldBook),
    Persona(PersonaFile),
    SystemPrompt(SystemPromptFile),
    /// An entry of a theme set's `themes` array as the set holds it: a theme object, or anything
    /// else, which the theme's own check refuses.
    Theme(Value),
    Instruct(Box<InstructPreset>),
    Context(ContextPreset),
    Reasoning(ReasoningPreset),
    Sampling(SamplingDocument),
    /// The `sysprompt` object of a master export. It is a System prompt in every way but its
    /// preview, which gives its size: nothing of it was a file's text to show a first line of.
    ExportedSystemPrompt(SystemPromptFile),
    Macro(Macro),
}

impl ImportItem {
    pub fn kind(&self) -> ImportKind {
        match self {
            Self::CharacterCard { .. } => ImportKind::CharacterCard,
            Self::WorldBook(_) => ImportKind::WorldBook,
            Self::Persona(_) => ImportKind::Persona,
            Self::SystemPrompt(_) => ImportKind::SystemPrompt,
            Self::Theme(_) => ImportKind::Theme,
            Self::Instruct(_) => ImportKind::Instruct,
            Self::Context(_) => ImportKind::Context,
            Self::Reasoning(_) => ImportKind::Reasoning,
            Self::Sampling(_) => ImportKind::Sampling,
            Self::ExportedSystemPrompt(_) => ImportKind::SystemPrompt,
            Self::Macro(_) => ImportKind::Macro,
        }
    }

    /// The name the item is stored and matched under.
    pub fn name(&self) -> &str {
        match self {
            Self::CharacterCard { card, .. } => &card.name,
            Self::WorldBook(book) => &book.name,
            Self::Persona(persona) => &persona.name,
            Self::SystemPrompt(prompt) | Self::ExportedSystemPrompt(prompt) => &prompt.name,
            Self::Theme(theme) => theme::name(theme),
            Self::Instruct(preset) => &preset.name,
            Self::Context(preset) => &preset.name,
            Self::Reasoning(preset) => &preset.name,
            Self::Sampling(preset) => &preset.name,
            Self::Macro(stored) => &stored.name,
        }
    }

    /// Gives the item the name it is stored under instead of its own, as Rename does.
    pub fn set_name(&mut self, name: String) {
        match self {
            Self::CharacterCard { card, .. } => card.name = name,
            Self::WorldBook(book) => book.name = name,
            Self::Persona(persona) => persona.name = name,
            Self::SystemPrompt(prompt) | Self::ExportedSystemPrompt(prompt) => prompt.name = name,
            Self::Theme(theme) => theme::set_name(theme, name),
            Self::Instruct(preset) => preset.name = name,
            Self::Context(preset) => preset.name = name,
            Self::Reasoning(preset) => preset.name = name,
            Self::Sampling(preset) => preset.name = name,
            Self::Macro(stored) => stored.name = name,
        }
    }

    /// One line describing the item's content, empty when there is nothing to show.
    pub fn preview(&self) -> String {
        match self {
            Self::CharacterCard {
                card,
                picture,
                dropped,
            } => character_card::preview(card, picture.is_some(), dropped),
            Self::WorldBook(book) => world_book::preview(book),
            Self::Persona(persona) => first_line(&persona.persona),
            Self::SystemPrompt(prompt) => first_line(&prompt.content),
            Self::Theme(theme) => theme::preview(theme),
            Self::Instruct(preset) => instruct::preview(preset),
            Self::Context(preset) => context::preview(preset),
            Self::Reasoning(preset) => reasoning::preview(preset),
            Self::Sampling(preset) => sampling::preview(preset),
            Self::ExportedSystemPrompt(prompt) => format!(
                "System prompt \u{b7} {}",
                counted(prompt.content.chars().count(), "character")
            ),
            Self::Macro(stored) => first_line(&stored.template),
        }
    }
}

/// `count` and `noun`, the noun in the plural unless the count is one.
fn counted(count: usize, noun: &str) -> String {
    match count {
        1 => format!("1 {noun}"),
        count => format!("{count} {noun}s"),
    }
}

/// The first non-blank line of `text`, trimmed.
fn first_line(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default()
        .to_owned()
}

/// A file read and parsed as one kind: one or more items.
#[derive(Debug)]
pub struct ParsedFile {
    format: Format,
    items: Vec<ImportItem>,
}

impl ParsedFile {
    /// The kind the file was detected as, or the kind it was forced to. `None` for a master
    /// export, whose items each have a kind of their own.
    pub fn kind(&self) -> Option<ImportKind> {
        match self.format {
            Format::Kind(kind) => Some(kind),
            Format::MasterExport => None,
        }
    }

    /// The file's items, at least one, in file order.
    pub fn items(&self) -> &[ImportItem] {
        &self.items
    }

    pub fn into_items(self) -> Vec<ImportItem> {
        self.items
    }
}

/// A file's bytes with what adapters need to recognize and parse them.
struct FileContent<'a> {
    path: &'a Path,
    extension: &'a str,
    bytes: &'a [u8],
    /// The top-level object of a `.json` file whose kind is to be detected, which signatures are
    /// checked against.
    json_object: Option<Map<String, Value>>,
}

impl FileContent<'_> {
    fn text(&self) -> Result<&str, ImportError> {
        std::str::from_utf8(self.bytes).map_err(|source| ImportError::NotUtf8 {
            path: self.path.to_owned(),
            source,
        })
    }

    fn stem(&self) -> Result<&str, ImportError> {
        self.path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .ok_or_else(|| ImportError::FileNameNotUtf8 {
                path: self.path.to_owned(),
            })
    }

    /// The file stem trimmed of surrounding whitespace, which names a Persona or System prompt.
    fn name_from_stem(&self) -> Result<String, ImportError> {
        Ok(self.stem()?.trim().to_owned())
    }

    /// The file's top-level JSON object. Errors when the file is not UTF-8, not JSON, or JSON
    /// that is not an object.
    fn object(&self) -> Result<Map<String, Value>, ImportError> {
        match serde_json::from_str(self.text()?) {
            Ok(Value::Object(object)) => Ok(object),
            Ok(_) => Err(ImportError::NotJsonObject {
                path: self.path.to_owned(),
            }),
            Err(source) => Err(ImportError::InvalidJson {
                path: self.path.to_owned(),
                source: source.into(),
            }),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    #[error("{path}: file not found")]
    NotFound { path: PathBuf },

    #[error("{path}: not a regular file")]
    NotRegularFile { path: PathBuf },

    #[error("failed to read {path}")]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("{path}: unsupported file extension '.{extension}'; supported: {supported}")]
    UnsupportedExtension {
        path: PathBuf,
        extension: String,
        supported: String,
    },

    #[error("{path}: a {kind} cannot be read from a '.{extension}' file")]
    ExtensionNotAccepted {
        path: PathBuf,
        kind: ImportKind,
        extension: String,
    },

    #[error("{path}: file is too large to import ({bytes} bytes; limit is {limit} bytes)")]
    TooLarge {
        path: PathBuf,
        bytes: u64,
        limit: u64,
    },

    #[error("{path}: file is not valid UTF-8")]
    NotUtf8 {
        path: PathBuf,
        #[source]
        source: std::str::Utf8Error,
    },

    #[error("{path}: file name is not valid UTF-8")]
    FileNameNotUtf8 { path: PathBuf },

    #[error("{path}: file is not valid JSON")]
    InvalidJson {
        path: PathBuf,
        #[source]
        source: adamantine_core::redact::JsonError,
    },

    /// No signature matched, so the file's kind must be chosen. `candidates` lists the kinds
    /// that read its extension.
    #[error("{path}: the file's kind could not be detected; choose one of: {}", kind_list(.candidates))]
    KindNotDetected {
        path: PathBuf,
        candidates: Vec<ImportKind>,
    },

    #[error("failed to read character card {path}")]
    Card {
        path: PathBuf,
        #[source]
        source: CharacterError,
    },

    #[error("{path}: failed to decode the card's picture")]
    Picture {
        path: PathBuf,
        #[source]
        source: image::ImageError,
    },

    #[error("failed to read World book {path}")]
    WorldBook {
        path: PathBuf,
        #[source]
        source: ParseWorldBookError,
    },

    #[error("{path}: the file's JSON is not an object")]
    NotJsonObject { path: PathBuf },

    #[error("{path}: not a valid {kind}")]
    InvalidPreset {
        path: PathBuf,
        kind: ImportKind,
        #[source]
        source: adamantine_core::redact::JsonError,
    },

    #[error("{path}: not a Macro file: {source}")]
    MacroFileShape {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },

    #[error("{path}: not a Macro file: its kind is \"{kind}\", not \"macro\"")]
    NotMacroFile { path: PathBuf, kind: String },

    #[error("{path}: the macro name \"{name}\" is not valid: {source}")]
    InvalidMacroName {
        path: PathBuf,
        name: String,
        #[source]
        source: MacroNameError,
    },

    #[error("{path}: the template of the macro \"{name}\" is not valid: {source}")]
    InvalidMacroTemplate {
        path: PathBuf,
        name: String,
        #[source]
        source: MacroError,
    },

    #[error("{path}: not a theme set: it has no `themes` list")]
    NotThemeSet { path: PathBuf },

    #[error("{path}: the theme set holds no themes")]
    EmptyThemeSet { path: PathBuf },

    #[error("{path}: the {kind} name is empty")]
    EmptyName { path: PathBuf, kind: ImportKind },

    #[error("{} named \"{name}\" already exists", with_article(.kind))]
    NameTaken { kind: ImportKind, name: String },

    #[error("the {kind} \"{name}\" to replace is no longer stored")]
    ReplacedItemGone { kind: ImportKind, name: String },

    #[error("cannot replace a stored {stored} with a {item}")]
    KindMismatch {
        stored: ImportKind,
        item: ImportKind,
    },

    #[error("failed to store {kind} \"{name}\"")]
    Storage {
        kind: ImportKind,
        name: String,
        #[source]
        source: Box<DbError>,
    },

    #[error("failed to count the sessions that use the {kind} \"{name}\"")]
    SessionCount {
        kind: ImportKind,
        name: String,
        #[source]
        source: Box<DbError>,
    },

    #[error("failed to look up stored {kind} items")]
    Lookup {
        kind: ImportKind,
        #[source]
        source: DbError,
    },

    #[error("a {kind} is not stored in the database")]
    NotInDatabase { kind: ImportKind },

    #[error("failed to read the names of the stored themes")]
    ThemeNames(#[source] ThemeStoreError),

    #[error("failed to store theme \"{name}\"")]
    ThemeStorage {
        name: String,
        #[source]
        source: Box<ThemeWriteError>,
    },
}

/// `kind` after "a" or "an".
fn with_article(kind: &ImportKind) -> String {
    match kind {
        ImportKind::Instruct => format!("an {kind}"),
        _ => format!("a {kind}"),
    }
}

fn kind_list(kinds: &[ImportKind]) -> String {
    kinds
        .iter()
        .map(ImportKind::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}

/// Reads and parses one file, detecting its kind by signature unless `forced` names it.
///
/// The file is opened first, so a missing file or a folder says so whatever its name.
/// Detection tries the kinds `surface` offers that read the file's extension in the fixed
/// detection order and takes the first whose signature matches; a forced kind is read whether or
/// not `surface` offers it. A forced kind skips the signature check and the
/// engine's own reading of JSON, so the parser's reason is reported when the file is not of that
/// kind. The file's length is
/// checked before it is read against the largest cap among the kinds it may be, and once its
/// kind is known, against that kind's cap. The file's length and kind are recorded in the `bytes`
/// and `kind` fields of the caller's tracing span, where it declares them.
///
/// Errors when the file is missing or unreadable, its extension is unsupported or not read by
/// the forced kind, it exceeds the cap, no signature matches, it does not parse, or an item's
/// name is empty or not one its adapter can store.
pub fn read_file(
    path: &Path,
    forced: Option<ImportKind>,
    surface: ImportSurface,
) -> Result<ParsedFile, ImportError> {
    let span = tracing::Span::current();
    if let Some(kind) = forced {
        span.record("kind", tracing::field::display(kind));
    }
    let opened = open_regular_file(path)?;
    span.record("bytes", opened.length);
    let extension = lowercase_extension(path);
    let candidates = candidate_kinds(path, &extension, forced, surface)?;
    let not_detected = || ImportError::KindNotDetected {
        path: path.to_owned(),
        candidates: kinds_reading(&extension, surface),
    };
    if candidates.is_empty() {
        return Err(not_detected());
    }
    let limit = candidates
        .iter()
        .map(|format| format.size_cap(&extension))
        .max()
        .unwrap_or_default();
    let bytes = read_capped(path, opened, limit)?;
    let json_object = if forced.is_none() && extension == "json" {
        json_object(path, &bytes)?
    } else {
        None
    };
    let file = FileContent {
        path,
        extension: &extension,
        bytes: &bytes,
        json_object,
    };
    let format = candidates
        .iter()
        .copied()
        .find(|format| forced.is_some() || format.signature_matches(&file))
        .ok_or_else(not_detected)?;
    span.record("kind", tracing::field::display(format));
    let cap = format.size_cap(&extension);
    let length = bytes.len() as u64;
    if length > cap {
        return Err(ImportError::TooLarge {
            path: path.to_owned(),
            bytes: length,
            limit: cap,
        });
    }
    let items = format.parse(&file)?;
    for item in &items {
        check_name(path, item)?;
    }
    Ok(ParsedFile { format, items })
}

/// The formats a file may be parsed as: the forced kind, or the detectable formats `surface`
/// offers that read its extension. Errors when no kind `surface` offers reads the extension or
/// the forced kind does not.
fn candidate_kinds(
    path: &Path,
    extension: &str,
    forced: Option<ImportKind>,
    surface: ImportSurface,
) -> Result<Vec<Format>, ImportError> {
    if kinds_reading(extension, surface).is_empty() {
        let mut supported: Vec<&str> = ALL_KINDS
            .iter()
            .filter(|kind| surface.offers(**kind))
            .flat_map(|kind| kind.extensions().iter().copied())
            .collect();
        supported.sort_unstable();
        supported.dedup();
        return Err(ImportError::UnsupportedExtension {
            path: path.to_owned(),
            extension: extension.to_owned(),
            supported: supported
                .iter()
                .map(|extension| format!(".{extension}"))
                .collect::<Vec<_>>()
                .join(", "),
        });
    }
    match forced {
        Some(kind) if kind.accepts(extension) => Ok(vec![Format::Kind(kind)]),
        Some(kind) => Err(ImportError::ExtensionNotAccepted {
            path: path.to_owned(),
            kind,
            extension: extension.to_owned(),
        }),
        None => Ok(DETECTION_ORDER
            .into_iter()
            .filter(|format| format.offered_by(surface) && format.accepts(extension))
            .collect()),
    }
}

/// The kinds `surface` offers whose parser reads `path`'s extension, in a fixed order: Character
/// card, World book, Persona, System prompt, Theme, Instruct, Context, Reasoning, Sampling,
/// Macro. Empty when no such kind reads it. A master export is not among them: it is only
/// detected.
pub fn kinds_reading_file(path: &Path, surface: ImportSurface) -> Vec<ImportKind> {
    kinds_reading(&lowercase_extension(path), surface)
}

fn lowercase_extension(path: &Path) -> String {
    path.extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_lowercase()
}

fn kinds_reading(extension: &str, surface: ImportSurface) -> Vec<ImportKind> {
    ALL_KINDS
        .into_iter()
        .filter(|kind| surface.offers(*kind) && kind.accepts(extension))
        .collect()
}

/// A regular file opened for reading, with its length when it was opened.
struct OpenedFile {
    file: std::fs::File,
    length: u64,
}

fn read_error(path: &Path, source: std::io::Error) -> ImportError {
    match source.kind() {
        std::io::ErrorKind::NotFound => ImportError::NotFound {
            path: path.to_owned(),
        },
        _ => ImportError::Read {
            path: path.to_owned(),
            source,
        },
    }
}

/// Opens `path`, erroring with [`ImportError::NotFound`] when it is missing and
/// [`ImportError::NotRegularFile`] when it is a folder or another non-file.
fn open_regular_file(path: &Path) -> Result<OpenedFile, ImportError> {
    let file = std::fs::File::open(path).map_err(|source| read_error(path, source))?;
    let metadata = file.metadata().map_err(|source| read_error(path, source))?;
    if !metadata.is_file() {
        return Err(ImportError::NotRegularFile {
            path: path.to_owned(),
        });
    }
    Ok(OpenedFile {
        file,
        length: metadata.len(),
    })
}

/// Reads at most `limit` bytes of `opened`, failing before the read when its length already
/// exceeds the limit and after it when the file grew past the limit meanwhile.
fn read_capped(path: &Path, opened: OpenedFile, limit: u64) -> Result<Vec<u8>, ImportError> {
    let too_large = |bytes: u64| ImportError::TooLarge {
        path: path.to_owned(),
        bytes,
        limit,
    };
    if opened.length > limit {
        return Err(too_large(opened.length));
    }
    let mut bytes = Vec::new();
    opened
        .file
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|source| read_error(path, source))?;
    let read = bytes.len() as u64;
    if read > limit {
        return Err(too_large(read));
    }
    Ok(bytes)
}

/// The file's top-level JSON object, or `None` when its JSON value is not an object.
fn json_object(path: &Path, bytes: &[u8]) -> Result<Option<Map<String, Value>>, ImportError> {
    match serde_json::from_slice(bytes) {
        Ok(Value::Object(object)) => Ok(Some(object)),
        Ok(_) => Ok(None),
        Err(source) => Err(ImportError::InvalidJson {
            path: path.to_owned(),
            source: source.into(),
        }),
    }
}

/// Rejects an item whose trimmed name is empty, and a Macro whose name breaks the rest of the Macro
/// name rule.
///
/// A theme is exempt: its name is checked with the rest of the theme on its own row
/// ([`crate::theme_store::check_import`]), so a theme whose name is missing, empty or not a
/// string is refused alone, naming the key and value, and never stops the other themes of its
/// set.
fn check_name(path: &Path, item: &ImportItem) -> Result<(), ImportError> {
    if item.kind() == ImportKind::Theme {
        return Ok(());
    }
    let name = item.name();
    if name.trim().is_empty() {
        return Err(ImportError::EmptyName {
            path: path.to_owned(),
            kind: item.kind(),
        });
    }
    if item.kind() == ImportKind::Macro {
        macro_file::check_name(path, name)?;
    }
    Ok(())
}

/// An item in storage, found by name or just inserted. Its key is opaque to the engine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredItem {
    kind: ImportKind,
    key: String,
    name: String,
}

impl StoredItem {
    pub fn kind(&self) -> ImportKind {
        self.kind
    }

    /// The stored item's name, which may differ in case from the name it was found by.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The key sessions and `admc` options such as `--character` refer to the item by.
    pub fn key(&self) -> &str {
        &self.key
    }
}

/// Finds the stored item of `kind` whose name matches `name` case-insensitively.
///
/// The kind's adapter decides what else counts as a match; a slug-keyed kind also matches names
/// that would share its key.
///
/// Errors when the stored items cannot be read, and with [`ImportError::NotInDatabase`] for a
/// Theme.
pub fn find_by_name(
    db: &Database,
    kind: ImportKind,
    name: &str,
) -> Result<Option<StoredItem>, ImportError> {
    match kind {
        ImportKind::CharacterCard => character_card::find(db, name),
        ImportKind::WorldBook => world_book::find(db, name),
        ImportKind::Persona => persona::find(db, name),
        ImportKind::SystemPrompt => system_prompt::find(db, name),
        ImportKind::Instruct => preset::find::<InstructPreset>(kind, db, name),
        ImportKind::Context => preset::find::<ContextPreset>(kind, db, name),
        ImportKind::Reasoning => preset::find::<ReasoningPreset>(kind, db, name),
        ImportKind::Sampling => sampling::find(db, name),
        ImportKind::Macro => macro_file::find(db, name),
        ImportKind::Theme => return Err(ImportError::NotInDatabase { kind }),
    }
    .map_err(|source| ImportError::Lookup { kind, source })
}

/// The names of every stored item of `kind`, in the order storage lists them.
///
/// Errors when the stored items cannot be listed, and with [`ImportError::NotInDatabase`] for a
/// Theme.
pub fn list_names(db: &Database, kind: ImportKind) -> Result<Vec<String>, ImportError> {
    match kind {
        ImportKind::CharacterCard => character_card::names(db),
        ImportKind::WorldBook => world_book::names(db),
        ImportKind::Persona => persona::names(db),
        ImportKind::SystemPrompt => system_prompt::names(db),
        ImportKind::Instruct => preset::names::<InstructPreset>(db),
        ImportKind::Context => preset::names::<ContextPreset>(db),
        ImportKind::Reasoning => preset::names::<ReasoningPreset>(db),
        ImportKind::Sampling => sampling::names(db),
        ImportKind::Macro => macro_file::names(db),
        ImportKind::Theme => return Err(ImportError::NotInDatabase { kind }),
    }
    .map_err(|source| ImportError::Lookup { kind, source })
}

/// The comparison keys of every stored item of `kind`, as its adapter's "find by name" reads
/// them.
///
/// Errors when the stored items cannot be listed, and with [`ImportError::NotInDatabase`] for a
/// Theme.
fn stored_keys(db: &Database, kind: ImportKind) -> Result<HashSet<String>, ImportError> {
    match kind {
        ImportKind::CharacterCard => character_card::keys(db),
        ImportKind::WorldBook => world_book::keys(db),
        ImportKind::Persona => persona::keys(db),
        ImportKind::SystemPrompt => system_prompt::keys(db),
        ImportKind::Instruct => preset::keys::<InstructPreset>(db),
        ImportKind::Context => preset::keys::<ContextPreset>(db),
        ImportKind::Reasoning => preset::keys::<ReasoningPreset>(db),
        ImportKind::Sampling => sampling::keys(db),
        ImportKind::Macro => macro_file::keys(db),
        ImportKind::Theme => return Err(ImportError::NotInDatabase { kind }),
    }
    .map_err(|source| ImportError::Lookup { kind, source })
}

/// How many sessions use `stored`, so would read its new content once it is replaced.
///
/// Errors when the sessions cannot be counted, and with [`ImportError::NotInDatabase`] for a
/// Theme.
pub fn session_count(db: &Database, stored: &StoredItem) -> Result<usize, ImportError> {
    match stored.kind {
        ImportKind::CharacterCard => character_card::session_count(db, stored),
        ImportKind::WorldBook => world_book::session_count(db, stored),
        ImportKind::Persona => persona::session_count(db, stored),
        ImportKind::SystemPrompt => system_prompt::session_count(db, stored),
        // Instruct, context and reasoning presets are global (ADR-0029): no session links one.
        ImportKind::Instruct | ImportKind::Context | ImportKind::Reasoning => Ok(0),
        ImportKind::Sampling => sampling::session_count(db, stored),
        // Nothing stores a reference to a Macro, so no session reads a replaced one differently.
        ImportKind::Macro => Ok(0),
        ImportKind::Theme => return Err(ImportError::NotInDatabase { kind: stored.kind }),
    }
    .map_err(|source| ImportError::SessionCount {
        kind: stored.kind,
        name: stored.name.clone(),
        source: Box::new(source),
    })
}

/// Stores `item` as a new item, under a key its adapter assigns.
///
/// Errors when storage refuses it, including when an item with its name already exists, and
/// with [`ImportError::NotInDatabase`] for a Theme.
pub fn insert(db: &Database, item: &ImportItem) -> Result<StoredItem, ImportError> {
    match item {
        ImportItem::CharacterCard { card, picture, .. } => {
            character_card::insert(db, card, picture.as_deref())
        }
        ImportItem::WorldBook(book) => world_book::insert(db, book),
        ImportItem::Persona(persona) => persona::insert(db, persona),
        ImportItem::SystemPrompt(prompt) | ImportItem::ExportedSystemPrompt(prompt) => {
            system_prompt::insert(db, prompt)
        }
        ImportItem::Instruct(preset) => preset::insert(ImportKind::Instruct, db, preset.as_ref()),
        ImportItem::Context(preset) => preset::insert(ImportKind::Context, db, preset),
        ImportItem::Reasoning(preset) => preset::insert(ImportKind::Reasoning, db, preset),
        ImportItem::Sampling(preset) => sampling::insert(db, preset),
        ImportItem::Macro(stored) => macro_file::insert(db, stored),
        ImportItem::Theme(_) => return Err(ImportError::NotInDatabase { kind: item.kind() }),
    }
    .map_err(|source| storage_error(item, source))
}

/// Overwrites every field of `stored` with `item`'s in one transaction, keeping the stored
/// item's identity so every session reference to it survives.
///
/// Errors when the kinds differ, the stored item is gone, or storage fails, and with
/// [`ImportError::NotInDatabase`] for a Theme; nothing changes then.
pub fn replace(
    db: &mut Database,
    stored: &StoredItem,
    item: &ImportItem,
) -> Result<(), ImportError> {
    if stored.kind != item.kind() {
        return Err(ImportError::KindMismatch {
            stored: stored.kind,
            item: item.kind(),
        });
    }
    match item {
        ImportItem::CharacterCard { card, picture, .. } => {
            character_card::replace(db, stored, card, picture.as_deref())
        }
        ImportItem::WorldBook(book) => world_book::replace(db, stored, book),
        ImportItem::Persona(persona) => persona::replace(db, stored, persona),
        ImportItem::SystemPrompt(prompt) | ImportItem::ExportedSystemPrompt(prompt) => {
            system_prompt::replace(db, stored, prompt)
        }
        ImportItem::Instruct(preset) => preset::replace(db, stored, preset.as_ref()),
        ImportItem::Context(preset) => preset::replace(db, stored, preset),
        ImportItem::Reasoning(preset) => preset::replace(db, stored, preset),
        ImportItem::Sampling(preset) => sampling::replace(db, stored, preset),
        ImportItem::Macro(item) => macro_file::replace(db, stored, item),
        ImportItem::Theme(_) => return Err(ImportError::NotInDatabase { kind: item.kind() }),
    }
    .map_err(|source| storage_error(item, source))
}

fn storage_error(item: &ImportItem, source: DbError) -> ImportError {
    ImportError::Storage {
        kind: item.kind(),
        name: item.name().to_owned(),
        source: Box::new(source),
    }
}

/// The outcome of importing one item of a file.
#[derive(Debug)]
pub struct ItemResult {
    pub kind: ImportKind,
    pub name: String,
    pub outcome: Result<StoredItem, ImportError>,
}

/// Imports every item of one file as `admc import` does: only the kinds `admc` offers are
/// detected, an item whose name is taken by a stored item fails, and nothing is ever
/// overwritten. Each item succeeds or fails on its own.
///
/// Errors, before any item is stored, when [`read_file`] does.
pub fn import_without_overwrite(
    db: &Database,
    path: &Path,
    forced: Option<ImportKind>,
) -> Result<Vec<ItemResult>, ImportError> {
    let path_field = path.display().to_string();
    let parsed = adamantine_core::timed_result!(
        tracing::Level::INFO,
        "import.file",
        path = path_field.as_str(),
        forced = forced.is_some(),
        kind = tracing::field::Empty,
        bytes = tracing::field::Empty
        ; { read_file(path, forced, ImportSurface::Admc) }
    )?;
    Ok(parsed
        .into_items()
        .into_iter()
        .map(|item| {
            let outcome = insert_new(db, &item);
            tracing::debug!(
                kind = %item.kind(),
                result = if outcome.is_ok() { "ok" } else { "error" },
                "import.item"
            );
            ItemResult {
                kind: item.kind(),
                name: item.name().to_owned(),
                outcome,
            }
        })
        .collect())
}

fn insert_new(db: &Database, item: &ImportItem) -> Result<StoredItem, ImportError> {
    if let Some(found) = find_by_name(db, item.kind(), item.name())? {
        return Err(ImportError::NameTaken {
            kind: found.kind,
            name: found.name,
        });
    }
    insert(db, item)
}
