//! The Import view: what a drop or an Import… button is about to store, one row per item with
//! its kind, name and preview line, the choice for a name that is taken, and each row's commit.
//!
//! The view owns the files, the user's choices and the rows' outcomes. It reads the files itself,
//! since reading needs no database. [`AppView`](crate::app_view::AppView) hands it the stored
//! names the collision rules compare against, asks before a row is set to Replace, and commits
//! what `begin_commit` gives it, reporting each row back.

mod drop;
mod rows;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use adamantine_app::data_operation::{DataOperation, DataOperations};
use adamantine_app::import::{
    self, Batch, BatchEntry, CollisionChoice, CommitRow, ImportError, ImportItem, ImportKind,
    ImportSurface, ParsedFile, ReadAs, Resolution, StoredNames,
};
use adamantine_backup::snapshot::Snapshot;
use adamantine_core::character::CharacterError;
use adamantine_core::preset::PresetKind;
use adamantine_core::text::{error_chain, sentence_case};
use adamantine_storage::ObjectKind;
use gpui::{
    App, Context, EventEmitter, FocusHandle, Focusable, ScrollHandle, SharedString, Subscription,
    Task, Window,
};
use gpui_component::notification::NotificationType as Level;

pub use self::drop::{ATTACH_DROP_OVERLAY_SELECTOR, IMPORT_DROP_OVERLAY_SELECTOR};
pub(crate) use self::drop::{DropAction, drop_overlay, file_drop_layer};
use crate::app_view::feedback::TAKEN_IN_FULL;
use crate::settings_modal::choices::{Choice, ChoiceSelect, choice_select, show_choice};
use crate::tokio_bridge::{self, TokioBridgeError};

pub const IMPORT_VIEW_SELECTOR: &str = "import-view";
pub const IMPORT_COMMIT_SELECTOR: &str = "import-commit";
pub const IMPORT_STATUS_SELECTOR: &str = "import-status";
pub const ROW_LINE_SELECTOR: &str = "import-row-line";

/// What a file no signature recognised says on its row.
const NOT_RECOGNISED: &str = "Not a recognised file; choose its kind";
/// What it says once the import has finished, when no kind can be chosen any more.
const NOT_RECOGNISED_IN_TIME: &str = "Not a recognised file; import it again to choose its kind";
const NO_CARD_IN_PICTURE: &str = "This picture has no character card in it";
const DAMAGED_JSON: &str = "This file is damaged: it is not valid JSON";

/// The choices a taken name offers, in the order its select lists them. Replace, last and in
/// danger colour, is offered only when a stored item has the name.
const COLLISION_CHOICES: [CollisionChoice; 3] = [
    CollisionChoice::Rename,
    CollisionChoice::Skip,
    CollisionChoice::Replace,
];

fn kind_key(kind: ImportKind) -> &'static str {
    match kind {
        ImportKind::Object(ObjectKind::Character) => "character-card",
        ImportKind::Object(ObjectKind::Worldbook) => "world-book",
        ImportKind::Object(ObjectKind::Persona) => "persona",
        ImportKind::Object(ObjectKind::SystemPrompt) => "system-prompt",
        ImportKind::Theme => "theme",
        ImportKind::Object(ObjectKind::Preset(PresetKind::Instruct)) => "instruct-preset",
        ImportKind::Object(ObjectKind::Preset(PresetKind::Context)) => "context-preset",
        ImportKind::Object(ObjectKind::Preset(PresetKind::Reasoning)) => "reasoning-preset",
        ImportKind::Object(ObjectKind::SamplingPreset) => "sampling-preset",
        ImportKind::Object(ObjectKind::Macro) => "macro",
    }
}

fn collision_key(choice: CollisionChoice) -> &'static str {
    match choice {
        CollisionChoice::Rename => "rename",
        CollisionChoice::Skip => "skip",
        CollisionChoice::Replace => "replace",
    }
}

fn collision_label(choice: CollisionChoice) -> &'static str {
    match choice {
        CollisionChoice::Rename => "Rename",
        CollisionChoice::Skip => "Skip",
        CollisionChoice::Replace => "Replace",
    }
}

/// The options of the collision select of the item `id`, with Replace when `offers_replace`.
fn collision_choices(id: ItemId, offers_replace: bool) -> Vec<Choice<CollisionChoice>> {
    COLLISION_CHOICES
        .into_iter()
        .filter(|&choice| offers_replace || choice != CollisionChoice::Replace)
        .map(|choice| {
            let option = Choice::new(
                choice,
                collision_label(choice),
                collision_option_selector(id.file, id.item, choice),
            );
            match choice {
                CollisionChoice::Replace => option.danger(),
                CollisionChoice::Rename | CollisionChoice::Skip => option,
            }
        })
        .collect()
}

/// Names the row of the `item`th item of the `file`th file.
pub fn row_selector(file: usize, item: usize) -> String {
    format!("import-row-{file}-{item}")
}

/// Names the kind select of the `file`th file, in the order the files were given.
pub fn kind_select_selector(file: usize) -> String {
    format!("import-kind-{file}")
}

/// Names `kind` in the open kind select of the `file`th file.
pub fn kind_option_selector(file: usize, kind: ImportKind) -> String {
    format!("import-kind-{file}-{}", kind_key(kind))
}

/// Names the collision select of the `item`th item of the `file`th file.
pub fn collision_select_selector(file: usize, item: usize) -> String {
    format!("import-collision-{file}-{item}")
}

/// Names `choice` in the open collision select of the `item`th item of the `file`th file.
pub fn collision_option_selector(file: usize, item: usize, choice: CollisionChoice) -> String {
    format!("import-collision-{file}-{item}-{}", collision_key(choice))
}

/// Where a row stands, as its row shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RowState {
    Reading,
    /// The file, or this item of it, cannot be imported, for this reason.
    Unreadable(String),
    /// "Import N" will store it.
    Ready,
    Skipped,
    Importing,
    Imported,
    Failed(String),
}

/// One row of the Import view, as the user sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportRow {
    /// The file's name.
    pub file: String,
    /// The kinds that read the file's extension; a choice between them shows when there are two
    /// or more.
    pub kinds: Vec<ImportKind>,
    /// The kind the item is stored as, once the file has been read as one.
    pub kind: Option<ImportKind>,
    /// The name the item is stored under, which a Rename has suffixed. A skipped item shows its
    /// own name, and a file that was not read shows its file name.
    pub name: String,
    pub preview: String,
    /// The choice made for the item's name, when the name is taken.
    pub collision: Option<CollisionChoice>,
    pub state: RowState,
}

/// Identifies a row: its file's position, then its own within the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ItemId {
    file: usize,
    item: usize,
}

/// An item the commit stores, already under the name it is stored as.
pub(crate) struct CommitItem {
    pub(crate) id: ItemId,
    pub(crate) row: CommitRow,
}

pub(crate) enum ImportViewEvent {
    /// The user asked for the ready rows to be stored. Answered by `begin_commit`
    /// or [`ImportView::refuse_commit`].
    Commit,
    /// The user chose Replace for the item `id`, which overwrites the stored `kind` named
    /// `name`. Only [`ImportView::confirm_replace`] sets the choice.
    ConfirmReplace {
        id: ItemId,
        kind: ImportKind,
        name: String,
    },
    /// The user is done with a finished import.
    Done,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Choosing,
    Committing,
    Finished,
}

/// How a row's commit is going.
enum Outcome {
    Importing,
    Imported,
    Failed(String),
}

/// How many rows of a commit that has begun stand where. A skipped row is none of them.
#[derive(Default)]
pub(crate) struct Tally {
    importing: usize,
    pub(crate) imported: usize,
    /// The rows that were not stored, those that could not be read included.
    failed: usize,
}

impl Tally {
    fn total(&self) -> usize {
        self.importing + self.imported + self.failed
    }
}

/// An item that can be stored, with what the user decided for it.
struct Pending {
    /// What a commit stores, kept so that a commit that stored nothing can be tried again.
    content: ImportItem,
    choice: CollisionChoice,
    /// What committing would do with the item: `None` until the stored names arrive, kept
    /// current by `resolve` while the user chooses, and frozen once the commit has begun.
    resolution: Option<Resolution>,
    /// How storing the item is going: `None` before the commit has begun, after an abort, and
    /// for an item the commit skips.
    outcome: Option<Outcome>,
    choice_select: ChoiceSelect<CollisionChoice>,
    _subscription: Subscription,
}

impl Pending {
    /// Whether the item's own name is a stored item's, so Replace is one of its choices.
    fn offers_replace(&self) -> bool {
        self.resolution
            .as_ref()
            .is_some_and(Resolution::offers_replace)
    }

    /// What committing does with the item. Panics when called before the stored names arrived,
    /// which `ImportView::ready_to_commit` rules out.
    #[expect(
        clippy::expect_used,
        reason = "a commit begins only after the stored names arrived and every item was resolved"
    )]
    fn resolved(&self) -> &Resolution {
        self.resolution
            .as_ref()
            .expect("the commit begins after the stored names arrived")
    }
}

/// Why a file, or an item of it, cannot be stored.
struct Unreadable {
    /// What its row says.
    said: String,
    /// The whole of why, which the row's Details shows.
    report: String,
    /// The file cannot be parsed, so no kind chosen for it would read it.
    damaged: bool,
}

impl Unreadable {
    /// A reason that the row says whole, as a sentence.
    fn plain(said: String) -> Self {
        let said = sentence_case(&said);
        Self {
            report: said.clone(),
            said,
            damaged: false,
        }
    }

    /// Why the file at `path` cannot be imported as it was read.
    fn of(path: &Path, error: &ImportError) -> Self {
        let (said, damaged) = match error {
            ImportError::KindNotDetected { .. } => {
                return Self::plain(NOT_RECOGNISED.to_owned());
            }
            ImportError::Card {
                source: CharacterError::NoCharaChunk,
                ..
            } => (NO_CARD_IN_PICTURE, false),
            ImportError::InvalidJson { .. } => (DAMAGED_JSON, true),
            error => return Self::plain(without_path(path, &error_chain(error))),
        };
        Self {
            said: said.to_owned(),
            report: error_chain(error),
            damaged,
        }
    }
}

/// Where a row stands.
enum State {
    Reading,
    /// The file, or this item of it, cannot be stored. It takes no name and is never committed.
    Unreadable(Unreadable),
    Item(Pending),
}

impl State {
    fn row_state(&self) -> RowState {
        match self {
            Self::Reading => RowState::Reading,
            Self::Unreadable(unreadable) => RowState::Unreadable(unreadable.said.clone()),
            Self::Item(pending) => match &pending.outcome {
                Some(Outcome::Importing) => RowState::Importing,
                Some(Outcome::Imported) => RowState::Imported,
                Some(Outcome::Failed(reason)) => RowState::Failed(reason.clone()),
                None => match pending.resolution {
                    Some(Resolution::Skip { .. }) => RowState::Skipped,
                    _ => RowState::Ready,
                },
            },
        }
    }
}

/// One row: an item of a file, or the file itself while it is read or when it cannot be read.
struct Row {
    id: ItemId,
    /// The kind the item is stored as, once the file has been read as one.
    kind: Option<ImportKind>,
    /// The item's own name, or the file's name for a file that was not read.
    name: String,
    preview: String,
    state: State,
}

impl Row {
    fn of_file(id: ItemId, path: &Path, state: State) -> Self {
        Self {
            id,
            kind: None,
            name: file_name(path),
            preview: String::new(),
            state,
        }
    }

    fn pending(&self) -> Option<&Pending> {
        match &self.state {
            State::Item(pending) => Some(pending),
            State::Reading | State::Unreadable(_) => None,
        }
    }

    fn pending_mut(&mut self) -> Option<&mut Pending> {
        match &mut self.state {
            State::Item(pending) => Some(pending),
            State::Reading | State::Unreadable(_) => None,
        }
    }
}

struct ImportFile {
    path: PathBuf,
    kinds: Vec<ImportKind>,
    read_as: ReadAs,
    kind_select: Option<ChoiceSelect<ImportKind>>,
    /// Replacing it drops the read before, so an older read never shows over a newer one.
    reading: Option<Task<()>>,
    _kind_subscription: Option<Subscription>,
}

pub struct ImportView {
    files: Vec<ImportFile>,
    /// One per item of each file in order, or one for a file that was not read, grouped by file.
    rows: Vec<Row>,
    /// The stored names, or why they could not be read; `None` until they arrive.
    stored: Option<Result<Arc<StoredNames>, String>>,
    phase: Phase,
    /// Why the last "Import N" stored nothing: it did not start, or stopped before any row.
    refusal: Option<SharedString>,
    /// The backup taken before the rows were stored, if any, once the commit has finished.
    backup: Option<Snapshot>,
    data_operations: DataOperations,
    focus: FocusHandle,
    /// The button under the rows: "Import N", which becomes Done where it stands.
    button_focus: FocusHandle,
    scroll: ScrollHandle,
}

impl EventEmitter<ImportViewEvent> for ImportView {}

impl Focusable for ImportView {
    /// Done once the commit has finished, so that Enter leaves the view.
    fn focus_handle(&self, _: &App) -> FocusHandle {
        match self.phase {
            Phase::Choosing | Phase::Committing => self.focus.clone(),
            Phase::Finished => self.button_focus.clone(),
        }
    }
}

impl ImportView {
    /// Starts reading `paths`, each as `read_as` says until the user chooses a kind for it.
    pub(crate) fn new(
        paths: Vec<PathBuf>,
        read_as: ReadAs,
        data_operations: DataOperations,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut view = Self {
            files: Vec::new(),
            rows: Vec::new(),
            stored: None,
            phase: Phase::Choosing,
            refusal: None,
            backup: None,
            data_operations,
            focus: cx.focus_handle(),
            button_focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
        };
        for path in paths {
            let kinds = import::kinds_reading_file(&path, ImportSurface::DesktopApp);
            let index = view.files.len();
            let (kind_select, kind_subscription) = if kinds.len() > 1 {
                let choices = kinds
                    .iter()
                    .map(|&kind| {
                        Choice::new(kind, kind.to_string(), kind_option_selector(index, kind))
                    })
                    .collect();
                let (select, subscription) = choice_select(
                    choices,
                    window,
                    cx,
                    move |view: &mut Self, kind, window, cx| {
                        view.read_as(index, kind, window, cx);
                    },
                );
                (Some(select), Some(subscription))
            } else {
                (None, None)
            };
            view.files.push(ImportFile {
                path,
                kinds,
                read_as,
                kind_select,
                reading: None,
                _kind_subscription: kind_subscription,
            });
            view.read(index, window, cx);
        }
        view
    }

    /// Whether the stored names or any file are still being read.
    pub fn is_reading(&self) -> bool {
        self.stored.is_none()
            || self
                .rows
                .iter()
                .any(|row| matches!(row.state, State::Reading))
    }

    /// Whether a commit still runs, or has ended but is not shown as ended yet.
    pub fn is_committing(&self) -> bool {
        self.phase == Phase::Committing
    }

    /// The rows, one per item of each file in order, or one for a file that was not read.
    pub fn rows(&self) -> Vec<ImportRow> {
        self.rows.iter().map(|row| self.shown(row)).collect()
    }

    /// `row` as the user sees it.
    fn shown(&self, row: &Row) -> ImportRow {
        let file = &self.files[row.id.file];
        let (name, collision) = match row.pending() {
            Some(pending) => shown_name(&row.name, pending.resolution.as_ref()),
            None => (row.name.clone(), None),
        };
        ImportRow {
            file: file_name(&file.path),
            kinds: file.kinds.clone(),
            kind: row.kind,
            name,
            preview: row.preview.clone(),
            collision,
            state: row.state.row_state(),
        }
    }

    /// How many rows "Import N" stores: those neither skipped nor unreadable.
    pub fn ready_count(&self) -> usize {
        self.rows
            .iter()
            .filter_map(Row::pending)
            .filter(|pending| {
                matches!(
                    pending.resolution,
                    Some(Resolution::Store { .. } | Resolution::Replace { .. })
                )
            })
            .count()
    }

    /// The line under the rows: why nothing can be stored yet, which files will be left out, or
    /// how the commit stands.
    pub fn status(&self) -> Option<String> {
        if let Some(refusal) = &self.refusal {
            return Some(refusal.to_string());
        }
        if let Some(Err(error)) = &self.stored {
            return Some(format!("The stored names could not be read: {error}"));
        }
        if let Some(error) = self.unresolvable() {
            return Some(format!(
                "The stored names could not be read: {}",
                error_chain(error)
            ));
        }
        match self.phase {
            Phase::Choosing => self
                .data_operations
                .running()
                .map(DataOperation::wait_note)
                .or_else(|| self.left_out()),
            Phase::Committing => {
                let tally = self.tally();
                let total = tally.total();
                let current = (tally.imported + tally.failed + 1).min(total);
                Some(format!("Importing {current} of {total}…"))
            }
            Phase::Finished => Some(self.result().1),
        }
    }

    /// What "Import N" will leave out, once every file is read.
    fn left_out(&self) -> Option<String> {
        if self.is_reading() {
            return None;
        }
        let unreadable = |row: &&Row| matches!(row.state, State::Unreadable(_));
        match self.rows.iter().filter(unreadable).count() {
            0 => None,
            count => Some(format!("{count} will not be imported")),
        }
    }

    pub(crate) fn tally(&self) -> Tally {
        let mut tally = Tally::default();
        for row in &self.rows {
            match &row.state {
                State::Reading => {}
                State::Unreadable(_) => tally.failed += 1,
                State::Item(pending) => match pending.outcome {
                    None => {}
                    Some(Outcome::Importing) => tally.importing += 1,
                    Some(Outcome::Imported) => tally.imported += 1,
                    Some(Outcome::Failed(_)) => tally.failed += 1,
                },
            }
        }
        tally
    }

    /// Whether the commit stored an instruct, context or reasoning preset.
    pub(crate) fn stored_a_preset(&self) -> bool {
        self.rows.iter().any(|row| {
            matches!(row.kind, Some(ImportKind::Object(ObjectKind::Preset(_))))
                && row.state.row_state() == RowState::Imported
        })
    }

    /// Whether the backup before the finished commit found the last full one lost.
    fn full_backup_lost(&self) -> bool {
        self.backup.is_some_and(Snapshot::found_base_unreadable)
    }

    /// What the finished commit did: an error when any row failed, else a warning when the backup
    /// before it found the last full one lost.
    pub(crate) fn result(&self) -> (Level, String) {
        let tally = self.tally();
        let mut said = format!("Imported {} of {}", tally.imported, tally.total());
        if tally.failed > 0 {
            said = format!("{said}, {} failed", tally.failed);
        }
        let lost = self.full_backup_lost();
        if lost {
            said = format!("{said}. {TAKEN_IN_FULL}");
        }
        let level = match (tally.failed, lost) {
            (0, false) => Level::Success,
            (0, true) => Level::Warning,
            _ => Level::Error,
        };
        (level, said)
    }

    /// Whether every row is settled and at least one would be stored.
    fn ready_to_commit(&self) -> bool {
        self.phase == Phase::Choosing
            && !self.is_reading()
            && matches!(self.stored, Some(Ok(_)))
            && self.unresolvable().is_none()
            && self.ready_count() > 0
    }

    /// Why the stored names of a kind an item to be stored has could not be read, which leaves
    /// its collisions unknown.
    fn unresolvable(&self) -> Option<&ImportError> {
        let Some(Ok(stored)) = &self.stored else {
            return None;
        };
        self.rows
            .iter()
            .filter_map(Row::pending)
            .find_map(|pending| stored.unreadable(pending.content.kind()))
    }

    /// Whether "Import N" can start now, with no other data operation running.
    fn can_commit(&self) -> bool {
        self.ready_to_commit() && self.data_operations.running().is_none()
    }

    /// Shows the stored names the collision rules compare against, or why they are missing.
    pub(crate) fn show_stored_names(
        &mut self,
        stored: anyhow::Result<StoredNames>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.stored = Some(stored.map(Arc::new).map_err(|error| format!("{error:#}")));
        self.resolve(window, cx);
        cx.notify();
    }

    /// Settles what committing would do with every item, as one batch in row order, and offers
    /// Replace on exactly the items whose name a stored item has. A Replace the batch no longer
    /// allows, because an earlier item now replaces the same stored item, goes back to Rename, so
    /// a destructive choice never returns without being confirmed again. Runs after each change
    /// to the rows or the stored names, and not once a commit has begun.
    fn resolve(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Ok(stored)) = &self.stored else {
            return;
        };
        if self.phase != Phase::Choosing {
            return;
        }
        let mut batch = Batch::new(stored);
        for row in &mut self.rows {
            let id = row.id;
            let Some(pending) = row.pending_mut() else {
                continue;
            };
            let offered = pending.offers_replace();
            let resolution = batch.resolve(BatchEntry {
                kind: pending.content.kind(),
                name: pending.content.name(),
                choice: pending.choice,
            });
            if pending.choice == CollisionChoice::Replace
                && !matches!(resolution, Resolution::Replace { .. })
            {
                pending.choice = CollisionChoice::Rename;
            }
            pending.resolution = Some(resolution);
            if pending.offers_replace() != offered {
                let choices = collision_choices(id, !offered);
                pending
                    .choice_select
                    .update(cx, |select, cx| select.set_items(choices, window, cx));
            }
            show_choice(&pending.choice_select, &pending.choice, window, cx);
        }
    }

    /// Reads the `index`th file again as `kind`, never detecting it.
    fn read_as(
        &mut self,
        index: usize,
        kind: ImportKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(file) = self.files.get_mut(index) else {
            return;
        };
        if self.phase != Phase::Choosing || file.read_as == ReadAs::Chosen(kind) {
            return;
        }
        file.read_as = ReadAs::Chosen(kind);
        self.refusal = None;
        self.read(index, window, cx);
    }

    /// Reads the `index`th file off the foreground thread.
    fn read(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(file) = self.files.get_mut(index) else {
            return;
        };
        let (path, read_as) = (file.path.clone(), file.read_as);
        let reading = tokio_bridge::spawn_blocking(cx, {
            let path = path.clone();
            move || import::read_file(&path, read_as, ImportSurface::DesktopApp)
        });
        file.reading = Some(cx.spawn_in(window, async move |view, cx| {
            let read = reading.await;
            view.update_in(cx, |view, window, cx| {
                view.show_read(index, read, window, cx)
            })
            .ok();
        }));
        let row = Row::of_file(
            ItemId {
                file: index,
                item: 0,
            },
            &path,
            State::Reading,
        );
        self.replace_rows(index, vec![row]);
        self.resolve(window, cx);
        cx.notify();
    }

    fn show_read(
        &mut self,
        index: usize,
        read: Result<Result<ParsedFile, ImportError>, TokioBridgeError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(file) = self.files.get(index) else {
            return;
        };
        let path = file.path.clone();
        let read = match read {
            Ok(read) => read.map_err(|error| Unreadable::of(&path, &error)),
            Err(error) => Err(Unreadable::plain(error_chain(&error))),
        };
        let mut master_export = false;
        let rows = match read {
            Ok(parsed) => {
                match (&file.kind_select, parsed.kind()) {
                    (Some(select), Some(kind)) => show_choice(select, &kind, window, cx),
                    // A master export has no kind of its own: each of its rows names its kind,
                    // and forcing one kind on the whole file would read it as that kind.
                    (_, None) => master_export = true,
                    (None, Some(_)) => {}
                }
                parsed
                    .into_items()
                    .into_iter()
                    .enumerate()
                    .map(|(position, item)| {
                        let id = ItemId {
                            file: index,
                            item: position,
                        };
                        self.item_row(id, &path, item, window, cx)
                    })
                    .collect()
            }
            Err(unreadable) => {
                tracing::debug!(
                    path = %path.display(),
                    reason = %unreadable.report,
                    "import_view.unreadable"
                );
                vec![Row::of_file(
                    ItemId {
                        file: index,
                        item: 0,
                    },
                    &path,
                    State::Unreadable(unreadable),
                )]
            }
        };
        self.replace_rows(index, rows);
        if let Some(file) = self.files.get_mut(index) {
            file.reading = None;
            if master_export {
                file.kind_select = None;
                file._kind_subscription = None;
            }
        }
        self.resolve(window, cx);
        cx.notify();
    }

    /// Replaces the rows of the `file`th file with `rows`, keeping the files in order.
    fn replace_rows(&mut self, file: usize, rows: Vec<Row>) {
        let start = self.rows.partition_point(|row| row.id.file < file);
        let end = self.rows.partition_point(|row| row.id.file <= file);
        self.rows.splice(start..end, rows);
    }

    /// The row of `item`, read from the file at `path`. A theme is checked here, since its
    /// colours are checked against the toolkit's grammar, which only the desktop app knows.
    fn item_row(
        &self,
        id: ItemId,
        path: &Path,
        item: ImportItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Row {
        let (kind, preview) = (Some(item.kind()), item.preview());
        let mut name = item.name().to_owned();
        if let ImportItem::Theme(theme) = &item
            && let Err(reason) = crate::theme::check_import(path, id.item, theme, cx)
        {
            if name.is_empty() {
                name = file_name(path);
            }
            let reason = without_path(path, &error_chain(reason.as_ref()));
            return Row {
                id,
                kind,
                name,
                preview,
                state: State::Unreadable(Unreadable::plain(reason)),
            };
        }
        let (choice_select, subscription) = choice_select(
            collision_choices(id, false),
            window,
            cx,
            move |view: &mut Self, choice, window, cx| view.choose(id, choice, window, cx),
        );
        show_choice(&choice_select, &CollisionChoice::default(), window, cx);
        Row {
            id,
            kind,
            name,
            preview,
            state: State::Item(Pending {
                content: item,
                choice: CollisionChoice::default(),
                resolution: None,
                outcome: None,
                choice_select,
                _subscription: subscription,
            }),
        }
    }

    fn row_mut(&mut self, id: ItemId) -> Option<&mut Row> {
        self.rows.iter_mut().find(|row| row.id == id)
    }

    /// Records the user's choice for a taken name. Replace is only asked for: the select keeps
    /// showing the current choice until [`Self::confirm_replace`].
    fn choose(
        &mut self,
        id: ItemId,
        choice: CollisionChoice,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.phase != Phase::Choosing {
            return;
        }
        let Some(Row {
            name,
            state: State::Item(pending),
            ..
        }) = self.row_mut(id)
        else {
            return;
        };
        if choice != CollisionChoice::Replace {
            pending.choice = choice;
            self.resolve(window, cx);
            cx.notify();
            return;
        }
        show_choice(&pending.choice_select, &pending.choice, window, cx);
        if pending.offers_replace() {
            let (kind, name) = (pending.content.kind(), name.clone());
            cx.emit(ImportViewEvent::ConfirmReplace { id, kind, name });
        }
    }

    /// Sets the item `id` to Replace once the user has confirmed it, if it is still the `kind`
    /// named `name` the question was about, a stored item still has its name and no earlier item
    /// replaces that item meanwhile.
    pub(crate) fn confirm_replace(
        &mut self,
        id: ItemId,
        kind: ImportKind,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.phase != Phase::Choosing {
            return;
        }
        let Some(Row {
            kind: row_kind,
            name: row_name,
            state: State::Item(pending),
            ..
        }) = self.row_mut(id)
        else {
            return;
        };
        if *row_kind != Some(kind) || row_name != name || !pending.offers_replace() {
            return;
        }
        pending.choice = CollisionChoice::Replace;
        self.resolve(window, cx);
        cx.notify();
    }

    /// Answers the button under the rows, which keeps the focus however it was pressed, so that
    /// Enter answers what it says next.
    fn press_button(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.button_focus, cx);
        if self.phase == Phase::Finished {
            cx.emit(ImportViewEvent::Done);
        } else if self.can_commit() {
            cx.emit(ImportViewEvent::Commit);
        }
    }

    /// Says why "Import N" did not start.
    pub(crate) fn refuse_commit(&mut self, reason: String, cx: &mut Context<Self>) {
        self.refusal = Some(reason.into());
        cx.notify();
    }

    /// Freezes what each row does and hands over the items to store, renamed where the user
    /// chose Rename. The caller has begun the import data operation. Empty when the rows are not
    /// ready to commit.
    pub(crate) fn begin_commit(&mut self, cx: &mut Context<Self>) -> Vec<CommitItem> {
        if !self.ready_to_commit() {
            return Vec::new();
        }
        let mut stored = Vec::new();
        for row in &mut self.rows {
            let id = row.id;
            let Some(pending) = row.pending_mut() else {
                continue;
            };
            let (item, replaces) = match pending.resolved() {
                Resolution::Store { name, .. } => {
                    let mut content = pending.content.clone();
                    content.set_name(name.clone());
                    (content, false)
                }
                Resolution::Replace { .. } => (pending.content.clone(), true),
                Resolution::Skip { .. } => continue,
            };
            pending.outcome = Some(Outcome::Importing);
            stored.push(CommitItem {
                id,
                row: CommitRow { item, replaces },
            });
        }
        self.phase = Phase::Committing;
        self.refusal = None;
        cx.notify();
        stored
    }

    /// Shows how storing one item went.
    pub(crate) fn item_committed(
        &mut self,
        id: ItemId,
        outcome: Result<(), ImportError>,
        cx: &mut Context<Self>,
    ) {
        let Some(shown) = self
            .row_mut(id)
            .and_then(Row::pending_mut)
            .and_then(|pending| pending.outcome.as_mut())
        else {
            return;
        };
        *shown = match outcome {
            Ok(()) => Outcome::Imported,
            Err(error) => Outcome::Failed(sentence_case(&error_chain(&error))),
        };
        cx.notify();
    }

    /// Ends the commit, before which `backup` was taken, if any. Rows it never reached fail with
    /// `unreached`, why its worker did not return.
    pub(crate) fn finish_commit(
        &mut self,
        backup: Option<Snapshot>,
        unreached: Option<TokioBridgeError>,
        cx: &mut Context<Self>,
    ) {
        let reason = unreached.map_or_else(
            || "The import stopped before this item.".to_owned(),
            |error| sentence_case(&error_chain(&error)),
        );
        for row in &mut self.rows {
            match &mut row.state {
                State::Item(Pending {
                    outcome: Some(outcome @ Outcome::Importing),
                    ..
                }) => *outcome = Outcome::Failed(reason.clone()),
                State::Unreadable(unreadable) if unreadable.said == NOT_RECOGNISED => {
                    *unreadable = Unreadable::plain(NOT_RECOGNISED_IN_TIME.to_owned());
                }
                _ => {}
            }
        }
        self.backup = backup;
        self.phase = Phase::Finished;
        cx.notify();
    }

    /// Ends a commit that stopped before storing anything, saying why under the rows. The rows
    /// go back to their choices, so that "Import N" can try again. Nothing changes what they
    /// resolve to while a commit runs, so their frozen resolutions are still current.
    pub(crate) fn abort_commit(&mut self, reason: &anyhow::Error, cx: &mut Context<Self>) {
        for pending in self.rows.iter_mut().filter_map(Row::pending_mut) {
            pending.outcome = None;
        }
        self.refusal = Some(format!("{reason:#}").into());
        self.phase = Phase::Choosing;
        cx.notify();
    }
}

/// The name a row shows and the choice it shows for a taken name.
fn shown_name(own: &str, resolution: Option<&Resolution>) -> (String, Option<CollisionChoice>) {
    match resolution {
        Some(Resolution::Store {
            name,
            taken: Some(_),
        }) => (name.clone(), Some(CollisionChoice::Rename)),
        Some(Resolution::Store { name, taken: None }) => (name.clone(), None),
        Some(Resolution::Replace { name }) => (name.clone(), Some(CollisionChoice::Replace)),
        Some(Resolution::Skip { .. }) => (own.to_owned(), Some(CollisionChoice::Skip)),
        None => (own.to_owned(), None),
    }
}

fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

/// `reason` without the path it starts with, and with only the file's name where it has the path
/// elsewhere: the row says which file it is.
fn without_path(path: &Path, reason: &str) -> String {
    let shown = path.display().to_string();
    reason
        .strip_prefix(&format!("{shown}: "))
        .unwrap_or(reason)
        .replace(&shown, &file_name(path))
}
