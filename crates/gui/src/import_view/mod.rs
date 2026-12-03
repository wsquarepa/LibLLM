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

use adamantine_app::data_operation::DataOperations;
use adamantine_app::import::{
    self, BatchEntry, CollisionChoice, CommitRow, ImportError, ImportItem, ImportKind,
    ImportSurface, ParsedFile, Resolution, StoredNames,
};
use adamantine_core::text::error_chain;
use gpui::{
    App, Context, EventEmitter, FocusHandle, Focusable, SharedString, Subscription, Task, Window,
};

pub use self::drop::IMPORT_DROP_OVERLAY_SELECTOR;
pub(crate) use self::drop::{drop_overlay, file_drop_layer};
use crate::settings_modal::choices::{Choice, ChoiceSelect, choice_select, show_choice};
use crate::theme::InvalidTheme;
use crate::tokio_bridge::{self, TokioBridgeError};

pub const IMPORT_VIEW_SELECTOR: &str = "import-view";
pub const IMPORT_COMMIT_SELECTOR: &str = "import-commit";
pub const IMPORT_STATUS_SELECTOR: &str = "import-status";

/// What a file no signature recognised says on its row.
const NOT_RECOGNISED: &str = "Not a recognised file; choose its kind";

/// The choices a taken name offers, in the order its select lists them. Replace, last and in
/// danger colour, is offered only when a stored item has the name.
const COLLISION_CHOICES: [CollisionChoice; 3] = [
    CollisionChoice::Rename,
    CollisionChoice::Skip,
    CollisionChoice::Replace,
];

fn kind_key(kind: ImportKind) -> &'static str {
    match kind {
        ImportKind::CharacterCard => "character-card",
        ImportKind::WorldBook => "world-book",
        ImportKind::Persona => "persona",
        ImportKind::SystemPrompt => "system-prompt",
        ImportKind::Theme => "theme",
        ImportKind::Instruct => "instruct-preset",
        ImportKind::Context => "context-preset",
        ImportKind::Reasoning => "reasoning-preset",
        ImportKind::Sampling => "sampling-preset",
        ImportKind::Macro => "macro",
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

/// Identifies an item: its file's position, then its own within the file.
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
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Choosing,
    Committing,
    Finished,
}

/// How a row's commit went.
enum Outcome {
    Skipped,
    Importing,
    Imported,
    Failed(String),
}

struct Item {
    kind: ImportKind,
    name: String,
    preview: String,
    /// What a commit stores, kept so that a commit that stored nothing can be tried again.
    content: ImportItem,
    /// Why the item cannot be stored, when it fails its kind's checks. It takes no name and is
    /// never committed.
    refused: Option<Box<InvalidTheme>>,
    choice: CollisionChoice,
    choice_select: ChoiceSelect<CollisionChoice>,
    /// Whether `choice_select` lists Replace.
    offers_replace: bool,
    /// What the commit decided and how it went, once it has begun.
    committed: Option<(Resolution, Outcome)>,
    _subscription: Subscription,
}

enum Content {
    Reading,
    Unreadable(String),
    Read(Vec<Item>),
}

struct ImportFile {
    path: PathBuf,
    kinds: Vec<ImportKind>,
    /// The kind the file is read as without detection: preset by an Import… button, or chosen.
    forced: Option<ImportKind>,
    content: Content,
    kind_select: Option<ChoiceSelect<ImportKind>>,
    /// Replacing it drops the read before, so an older read never shows over a newer one.
    reading: Option<Task<()>>,
    _kind_subscription: Option<Subscription>,
}

impl ImportFile {
    fn name(&self) -> String {
        self.path.file_name().map_or_else(
            || self.path.display().to_string(),
            |name| name.to_string_lossy().into_owned(),
        )
    }

    fn items(&self) -> &[Item] {
        match &self.content {
            Content::Read(items) => items,
            Content::Reading | Content::Unreadable(_) => &[],
        }
    }
}

pub struct ImportView {
    files: Vec<ImportFile>,
    /// The stored names, or why they could not be read; `None` until they arrive.
    stored: Option<Result<Arc<StoredNames>, String>>,
    phase: Phase,
    /// Why the last "Import N" stored nothing: it did not start, or stopped before any row.
    refusal: Option<SharedString>,
    data_operations: DataOperations,
    focus: FocusHandle,
}

impl EventEmitter<ImportViewEvent> for ImportView {}

impl Focusable for ImportView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl ImportView {
    /// Starts reading `paths`, each as `forced` when it is set and by detection otherwise.
    pub(crate) fn new(
        paths: Vec<PathBuf>,
        forced: Option<ImportKind>,
        data_operations: DataOperations,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut view = Self {
            files: Vec::new(),
            stored: None,
            phase: Phase::Choosing,
            refusal: None,
            data_operations,
            focus: cx.focus_handle(),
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
                forced,
                content: Content::Reading,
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
                .files
                .iter()
                .any(|file| matches!(file.content, Content::Reading))
    }

    pub(crate) fn is_committing(&self) -> bool {
        self.phase == Phase::Committing
    }

    /// The rows, one per item of each file in order, or one for a file without items.
    pub fn rows(&self) -> Vec<ImportRow> {
        let mut resolutions = self.resolutions().into_iter();
        let mut rows = Vec::new();
        for file in &self.files {
            let row = |kind, name: String, preview: String, collision, state| ImportRow {
                file: file.name(),
                kinds: file.kinds.clone(),
                kind,
                name,
                preview,
                collision,
                state,
            };
            match &file.content {
                Content::Reading => rows.push(row(
                    None,
                    file.name(),
                    String::new(),
                    None,
                    RowState::Reading,
                )),
                Content::Unreadable(reason) => rows.push(row(
                    None,
                    file.name(),
                    String::new(),
                    None,
                    RowState::Unreadable(reason.clone()),
                )),
                Content::Read(items) => {
                    for item in items {
                        let live = resolutions.next().flatten();
                        if let Some(reason) = &item.refused {
                            // A theme without a name is titled by its file.
                            let name = if item.name.is_empty() {
                                file.name()
                            } else {
                                item.name.clone()
                            };
                            rows.push(row(
                                Some(item.kind),
                                name,
                                item.preview.clone(),
                                None,
                                RowState::Unreadable(error_chain(reason.as_ref())),
                            ));
                            continue;
                        }
                        let (resolution, outcome) = match &item.committed {
                            Some((resolution, outcome)) => (Some(resolution), Some(outcome)),
                            None => (live.as_ref(), None),
                        };
                        let (name, collision) = shown_name(item, resolution);
                        rows.push(row(
                            Some(item.kind),
                            name,
                            item.preview.clone(),
                            collision,
                            row_state(resolution, outcome),
                        ));
                    }
                }
            }
        }
        rows
    }

    /// How many rows "Import N" stores: those neither skipped nor unreadable.
    pub fn ready_count(&self) -> usize {
        self.resolutions()
            .iter()
            .flatten()
            .filter(|resolution| {
                matches!(
                    resolution,
                    Resolution::Store { .. } | Resolution::Replace { .. }
                )
            })
            .count()
    }

    /// The line under the rows: why nothing can be stored yet, or how the commit stands.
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
        let (imported, done, total) = self.commit_counts();
        match self.phase {
            Phase::Choosing => self
                .data_operations
                .running()
                .map(|running| format!("Wait for {running} to finish.")),
            Phase::Committing => Some(format!("Importing {} of {total}…", (done + 1).min(total))),
            Phase::Finished => Some(format!("Imported {imported} of {total}")),
        }
    }

    /// The rows the commit stored, the rows it has finished, and the rows it set out to store.
    pub(crate) fn commit_counts(&self) -> (usize, usize, usize) {
        let mut counts = (0, 0, 0);
        for (_, outcome) in self.committed_items() {
            match outcome {
                Outcome::Skipped => continue,
                Outcome::Importing => {}
                Outcome::Imported => {
                    counts.0 += 1;
                    counts.1 += 1;
                }
                Outcome::Failed(_) => counts.1 += 1,
            }
            counts.2 += 1;
        }
        counts
    }

    fn committed_items(&self) -> impl Iterator<Item = &(Resolution, Outcome)> {
        self.files
            .iter()
            .flat_map(ImportFile::items)
            .filter_map(|item| item.committed.as_ref())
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
        self.files
            .iter()
            .flat_map(ImportFile::items)
            .filter(|item| item.refused.is_none())
            .find_map(|item| stored.unreadable(item.kind))
    }

    /// Whether "Import N" can start now, with no other data operation running.
    fn can_commit(&self) -> bool {
        self.ready_to_commit() && self.data_operations.running().is_none()
    }

    /// What committing would do with each item that was read, in row order: `None` for an item
    /// that is refused. Empty until the stored names arrive.
    fn resolutions(&self) -> Vec<Option<Resolution>> {
        let Some(Ok(stored)) = &self.stored else {
            return Vec::new();
        };
        let items: Vec<&Item> = self.files.iter().flat_map(ImportFile::items).collect();
        let entries: Vec<BatchEntry<'_>> = items
            .iter()
            .filter(|item| item.refused.is_none())
            .map(|item| BatchEntry {
                kind: item.kind,
                name: &item.name,
                choice: item.choice,
            })
            .collect();
        let mut resolved = import::resolve(&entries, stored).into_iter();
        items
            .iter()
            .map(|item| match item.refused {
                Some(_) => None,
                None => resolved.next(),
            })
            .collect()
    }

    /// Shows the stored names the collision rules compare against, or why they are missing.
    pub(crate) fn show_stored_names(
        &mut self,
        stored: anyhow::Result<StoredNames>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.stored = Some(stored.map(Arc::new).map_err(|error| format!("{error:#}")));
        self.sync_choices(window, cx);
        cx.notify();
    }

    /// Offers Replace on exactly the items whose name a stored item has, and moves an item whose
    /// Replace no longer applies, because an earlier item now replaces the same stored item, back
    /// to Rename, so a destructive choice never returns without being confirmed again.
    fn sync_choices(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut resolutions = self.resolutions().into_iter();
        for (file_index, file) in self.files.iter_mut().enumerate() {
            let Content::Read(items) = &mut file.content else {
                continue;
            };
            for (item_index, item) in items.iter_mut().enumerate() {
                let Some(resolution) = resolutions.next() else {
                    return;
                };
                let Some(resolution) = resolution else {
                    continue;
                };
                let offers_replace = resolution.offers_replace();
                if item.offers_replace != offers_replace {
                    item.offers_replace = offers_replace;
                    let choices = collision_choices(
                        ItemId {
                            file: file_index,
                            item: item_index,
                        },
                        offers_replace,
                    );
                    item.choice_select
                        .update(cx, |select, cx| select.set_items(choices, window, cx));
                }
                if item.choice == CollisionChoice::Replace
                    && !matches!(resolution, Resolution::Replace { .. })
                {
                    item.choice = CollisionChoice::Rename;
                }
                show_choice(&item.choice_select, &item.choice, window, cx);
            }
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
        if self.phase != Phase::Choosing || file.forced == Some(kind) {
            return;
        }
        file.forced = Some(kind);
        file.content = Content::Reading;
        self.refusal = None;
        self.sync_choices(window, cx);
        self.read(index, window, cx);
    }

    /// Reads the `index`th file off the foreground thread.
    fn read(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(file) = self.files.get_mut(index) else {
            return;
        };
        let (path, forced) = (file.path.clone(), file.forced);
        let reading = tokio_bridge::spawn_blocking(cx, move || {
            import::read_file(&path, forced, ImportSurface::DesktopApp)
        });
        file.reading = Some(cx.spawn_in(window, async move |view, cx| {
            let read = reading.await;
            view.update_in(cx, |view, window, cx| {
                view.show_read(index, read, window, cx)
            })
            .ok();
        }));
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
            Ok(read) => read.map_err(|error| unreadable_reason(&error)),
            Err(error) => Err(error_chain(&error)),
        };
        let mut master_export = false;
        let content = match read {
            Ok(parsed) => {
                match (&file.kind_select, parsed.kind()) {
                    (Some(select), Some(kind)) => show_choice(select, &kind, window, cx),
                    // A master export has no kind of its own: each of its rows names its kind,
                    // and forcing one kind on the whole file would read it as that kind.
                    (_, None) => master_export = true,
                    (None, Some(_)) => {}
                }
                Content::Read(
                    parsed
                        .into_items()
                        .into_iter()
                        .enumerate()
                        .map(|(position, item)| {
                            self.item(
                                ItemId {
                                    file: index,
                                    item: position,
                                },
                                &path,
                                item,
                                window,
                                cx,
                            )
                        })
                        .collect(),
                )
            }
            Err(reason) => {
                tracing::debug!(path = %path.display(), reason = %reason, "import_view.unreadable");
                Content::Unreadable(reason)
            }
        };
        if let Some(file) = self.files.get_mut(index) {
            file.content = content;
            file.reading = None;
            if master_export {
                file.kind_select = None;
                file._kind_subscription = None;
            }
        }
        self.sync_choices(window, cx);
        cx.notify();
    }

    /// The row of `item`, read from the file at `path`. A theme is checked here, since its
    /// colours are checked against the toolkit's grammar, which only the desktop app knows.
    fn item(
        &self,
        id: ItemId,
        path: &Path,
        item: ImportItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Item {
        let refused = match &item {
            ImportItem::Theme(theme) => crate::theme::check_import(path, id.item, theme, cx).err(),
            _ => None,
        };
        let (choice_select, subscription) = choice_select(
            collision_choices(id, false),
            window,
            cx,
            move |view: &mut Self, choice, window, cx| {
                view.choose(id, choice, window, cx);
            },
        );
        show_choice(&choice_select, &CollisionChoice::default(), window, cx);
        Item {
            kind: item.kind(),
            name: item.name().to_owned(),
            preview: item.preview(),
            content: item,
            refused,
            choice: CollisionChoice::default(),
            choice_select,
            offers_replace: false,
            committed: None,
            _subscription: subscription,
        }
    }

    fn item_mut(&mut self, id: ItemId) -> Option<&mut Item> {
        match &mut self.files.get_mut(id.file)?.content {
            Content::Read(items) => items.get_mut(id.item),
            Content::Reading | Content::Unreadable(_) => None,
        }
    }

    /// What committing now would do with the item `id`.
    fn resolution_of(&self, id: ItemId) -> Option<Resolution> {
        let mut resolutions = self.resolutions().into_iter();
        for (file_index, file) in self.files.iter().enumerate() {
            for item_index in 0..file.items().len() {
                let resolution = resolutions.next()?;
                if (file_index, item_index) == (id.file, id.item) {
                    return resolution;
                }
            }
        }
        None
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
        let Some(item) = self.item_mut(id) else {
            return;
        };
        if choice != CollisionChoice::Replace {
            item.choice = choice;
            self.sync_choices(window, cx);
            cx.notify();
            return;
        }
        show_choice(&item.choice_select, &item.choice, window, cx);
        let (kind, name) = (item.kind, item.name.clone());
        if self
            .resolution_of(id)
            .is_some_and(|resolution| resolution.offers_replace())
        {
            cx.emit(ImportViewEvent::ConfirmReplace { id, kind, name });
        }
    }

    /// Sets the item `id` to Replace once the user has confirmed it, if a stored item still has
    /// its name and no earlier item replaces that item meanwhile.
    pub(crate) fn confirm_replace(
        &mut self,
        id: ItemId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let offered = self.phase == Phase::Choosing
            && self
                .resolution_of(id)
                .is_some_and(|resolution| resolution.offers_replace());
        if !offered {
            return;
        }
        if let Some(item) = self.item_mut(id) {
            item.choice = CollisionChoice::Replace;
        }
        self.sync_choices(window, cx);
        cx.notify();
    }

    fn request_commit(&mut self, cx: &mut Context<Self>) {
        if self.can_commit() {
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
        let mut resolutions = self.resolutions().into_iter();
        let mut stored = Vec::new();
        for (file_index, file) in self.files.iter_mut().enumerate() {
            let Content::Read(items) = &mut file.content else {
                continue;
            };
            for (item_index, item) in items.iter_mut().enumerate() {
                let Some(Some(resolution)) = resolutions.next() else {
                    continue;
                };
                let id = ItemId {
                    file: file_index,
                    item: item_index,
                };
                let outcome = match &resolution {
                    Resolution::Store { name, .. } => {
                        let mut content = item.content.clone();
                        content.set_name(name.clone());
                        stored.push(CommitItem {
                            id,
                            row: CommitRow {
                                item: content,
                                replaces: false,
                            },
                        });
                        Outcome::Importing
                    }
                    Resolution::Replace { .. } => {
                        stored.push(CommitItem {
                            id,
                            row: CommitRow {
                                item: item.content.clone(),
                                replaces: true,
                            },
                        });
                        Outcome::Importing
                    }
                    Resolution::Skip { .. } => Outcome::Skipped,
                };
                item.committed = Some((resolution, outcome));
            }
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
        if let Some((_, shown)) = self.item_mut(id).and_then(|item| item.committed.as_mut()) {
            *shown = match outcome {
                Ok(()) => Outcome::Imported,
                Err(error) => Outcome::Failed(error_chain(&error)),
            };
            cx.notify();
        }
    }

    /// Ends the commit. Rows it never reached fail with `unreached`, why its worker did not
    /// return.
    pub(crate) fn finish_commit(
        &mut self,
        unreached: Option<TokioBridgeError>,
        cx: &mut Context<Self>,
    ) {
        let reason = unreached.map_or_else(
            || "The import stopped before this item.".to_owned(),
            |error| error_chain(&error),
        );
        for file in &mut self.files {
            if let Content::Read(items) = &mut file.content {
                for item in items {
                    if let Some((_, outcome @ Outcome::Importing)) = &mut item.committed {
                        *outcome = Outcome::Failed(reason.clone());
                    }
                }
            }
        }
        self.phase = Phase::Finished;
        cx.notify();
    }

    /// Ends a commit that stopped before storing anything, saying why under the rows. The rows
    /// go back to their choices, so that "Import N" can try again.
    pub(crate) fn abort_commit(&mut self, reason: &anyhow::Error, cx: &mut Context<Self>) {
        for file in &mut self.files {
            if let Content::Read(items) = &mut file.content {
                for item in items {
                    item.committed = None;
                }
            }
        }
        self.refusal = Some(format!("{reason:#}").into());
        self.phase = Phase::Choosing;
        cx.notify();
    }
}

/// The name a row shows and the choice it shows for a taken name.
fn shown_name(item: &Item, resolution: Option<&Resolution>) -> (String, Option<CollisionChoice>) {
    match resolution {
        Some(Resolution::Store {
            name,
            taken: Some(_),
        }) => (name.clone(), Some(CollisionChoice::Rename)),
        Some(Resolution::Store { name, taken: None }) => (name.clone(), None),
        Some(Resolution::Replace { name }) => (name.clone(), Some(CollisionChoice::Replace)),
        Some(Resolution::Skip { .. }) => (item.name.clone(), Some(CollisionChoice::Skip)),
        None => (item.name.clone(), None),
    }
}

fn row_state(resolution: Option<&Resolution>, outcome: Option<&Outcome>) -> RowState {
    match (resolution, outcome) {
        (_, Some(Outcome::Importing)) => RowState::Importing,
        (_, Some(Outcome::Imported)) => RowState::Imported,
        (_, Some(Outcome::Failed(reason))) => RowState::Failed(reason.clone()),
        (Some(Resolution::Skip { .. }), _) | (_, Some(Outcome::Skipped)) => RowState::Skipped,
        (Some(Resolution::Store { .. } | Resolution::Replace { .. }), None) | (None, None) => {
            RowState::Ready
        }
    }
}

/// The reason a file's row shows when the file cannot be imported as it was read.
fn unreadable_reason(error: &ImportError) -> String {
    match error {
        ImportError::KindNotDetected { .. } => NOT_RECOGNISED.to_owned(),
        error => error_chain(error),
    }
}
