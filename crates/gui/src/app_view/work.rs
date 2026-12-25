//! The one way the window's work leaves the foreground. A read or a write that a handler of
//! [`AppView`] asks for goes through one of these calls, never through a task of its own:
//!
//! - [`AppView::read`] reads the open database under a [`Read`] key. The newest read of a key
//!   replaces the one before, which then never shows anything. [`AppView::read_files`] does the
//!   same for what is kept in files. A read starts once every write asked for before it is over,
//!   and shows what it read once their outcomes are handed over, so it finds everything the user
//!   changed before asking for it: an editor never opens on what a write still under way replaces,
//!   which its Save would put back.
//!   The reads that do not wait are the ones [`Read::overtakes_writes`] names. An editor filled
//!   from rows that are already listed needs the same wait: [`Read::OpensNext`].
//! - [`AppView::write`] changes the open database and [`AppView::write_files`] what is kept in
//!   files, `config.toml` and the themes folder. Both join one queue: writes run one at a time in
//!   the order they were asked for, whatever they change, and their outcomes are handed over in
//!   that order. None is refused because another runs, and a failed one does not stop the next.
//!   A prompt the chat sends reads the database only once every write asked for before it is over.
//! - [`AppView::after_writes`] runs work that must see, or must not overtake, everything the user
//!   changed: closing, backing up, lending the database, changing the passkey. It needs no list of
//!   the kinds of write, so a new kind is waited for as soon as it is queued. It also waits for a
//!   read whose outcome is stored next: [`Read::is_stored_next`].
//!
//! A read under way when the database is lent shows nothing, unless what it read still holds then:
//! [`Work::forget_stored_reads`]. Either way the loan's work starts only once the read has closed
//! its connection: [`Work::take_stored_readers`].
//!
//! A long operation on the data directory (a restore, an import, a backup, a passkey change) is no
//! write but a [`DataOperation`], which is refused while another runs. One that must hold what the
//! user changed starts through `after_writes`. Work that waits for the user or the operating
//! system (a file dialog, the credential store's prompt) stays out of the queue, which it would
//! hold up: ask first, then write.
//!
//! [`DataOperation`]: adamantine_app::data_operation::DataOperation

use std::any::Any;
use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::path::PathBuf;

use adamantine_core::crypto::DerivedKey;
use adamantine_storage::db::Database;
use adamantine_storage::error::DbError;
use anyhow::Context as _;
use gpui::{AnyWindowHandle, App, AppContext, Context, EntityId, Task, WeakEntity, Window};

use super::AppView;
use crate::chat_view::{InFlight, PendingWrite, WriteDone};
use crate::library::PictureRequest;
use crate::library::request::{ExportRequest, StoredList};
use crate::portrait::PortraitId;
use crate::tokio_bridge;

pub(super) const DATABASE_CLOSED: &str = "The data directory is not open.";

/// Where a worker thread opens its own connection, with the key of an encrypted directory.
pub(super) type DatabaseLocation = (PathBuf, Option<DerivedKey>);

/// What a read is for. One read of a key runs at a time, so a key names the place its outcome is
/// shown in, and carries what tells apart the reads that may run side by side.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) enum Read {
    /// The sidebar's sessions and the open one.
    Sessions,
    /// The characters that may replace the open session's deleted one.
    Replacements,
    MessageSearch,
    SamplingChip,
    PromptChip,
    WorldBookChip,
    /// The cards an open wizard refuses.
    UnreadableCards,
    /// The presets turns are built from.
    Presets,
    /// A list of the open Library again, and for the characters and personas the wizard's too.
    LibraryList(StoredList),
    /// What opens next, the last one asked for: the Library, an editor or question in it, the
    /// new-chat wizard.
    OpensNext,
    /// The pictures a view shows its cards with.
    Pictures(EntityId, Vec<PictureRequest>),
    /// The picture file chosen for the draft of an editor form.
    DraftPicture(EntityId),
    /// The picture file chosen for this stored character or persona, which is stored next.
    CardPicture(PortraitId),
    MacroExpansion,
    /// The personas Settings offers as the default.
    SettingsPersonas,
    DismissedTemplates,
    TemplateDecision,
    ImportNames,
    /// What replacing a stored item by an import would overwrite.
    ImportReplacement,
    /// The `[backup]` settings a passkey change takes its backup with.
    BackupSettings,
    /// `config.toml`, read again for Settings to open.
    Settings,
    Themes,
    Export(Exported),
}

impl Read {
    /// Whether a read of this key starts at once, whatever writes are under way. Only an export
    /// does: its file holds what is stored when it is asked for, and nothing is stored from it.
    fn overtakes_writes(&self) -> bool {
        matches!(self, Self::Export(_))
    }

    /// Whether what a read of this key shows still holds once another database took the place of
    /// the one open now: settings, themes and a chosen picture are files, and an export holds what
    /// was stored when it was asked for.
    fn outlives_the_database(&self) -> bool {
        matches!(
            self,
            Self::BackupSettings
                | Self::Settings
                | Self::Themes
                | Self::Export(_)
                | Self::CardPicture(_)
                | Self::DraftPicture(_)
        )
    }

    /// Whether what a read of this key finds is stored without asking the user again, so that
    /// closing while it runs would drop a change.
    fn is_stored_next(&self) -> bool {
        matches!(self, Self::CardPicture(_))
    }
}

/// What an export reads. Exports of two things run side by side.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) enum Exported {
    Conversation(String),
    Theme(String),
    FromLibrary(ExportRequest),
}

/// What became of a write asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Asked {
    Queued,
    /// An equal write was under way, which answers this one: nothing is written for it, and its
    /// `done` does not run.
    UnderWay,
}

/// The name of a write that is never answered by an equal one under way, for a write whose `done`
/// must run.
pub(super) struct EveryTime;

impl PartialEq for EveryTime {
    fn eq(&self, _: &Self) -> bool {
        false
    }
}

/// Keeps every write asked for after it waiting until it is dropped.
#[doc(hidden)]
pub struct WritesHold {
    _release: WriteDone,
}

pub(super) type Then = Box<dyn FnOnce(&mut AppView, &mut Window, &mut Context<AppView>)>;

/// The reads and writes under way, and what waits for the writes.
#[derive(Default)]
pub(super) struct Work {
    reads: HashMap<Read, Task<()>>,
    /// The workers of the reads of the open database, those of forgotten reads included.
    stored_readers: InFlight,
    /// What each write under way was asked for, oldest first.
    writes: VecDeque<Box<dyn Any>>,
    /// The last write asked for, which the next one and the reads asked for since wait for on
    /// their worker threads. Writes are handed to the blocking pool at once, whose threads a quit
    /// joins, so a quit the platform asks for still stores the ones that wait.
    last_write: Option<PendingWrite>,
    /// Over once the outcome of the last write asked for is handed over, which the outcomes of the
    /// next one and of the reads asked for since wait for.
    last_handed_over: Option<PendingWrite>,
    /// What runs once no write is under way, in the order it was asked for.
    after_writes: VecDeque<Then>,
}

impl Work {
    /// Whether a write is under way, or a read whose outcome is stored next.
    pub(super) fn is_writing(&self) -> bool {
        !self.writes.is_empty() || self.reads.keys().any(Read::is_stored_next)
    }

    /// Whether a read of `key` is under way.
    pub(super) fn is_reading(&self, key: &Read) -> bool {
        self.reads.contains_key(key)
    }

    /// The last write asked for, which is over only once every write asked for before it is.
    pub(super) fn last_write(&self) -> Option<PendingWrite> {
        self.last_write.clone()
    }

    /// What the writes asked for as a `W` that are still under way were asked for, oldest first.
    pub(super) fn asked<W: 'static>(&self) -> impl DoubleEndedIterator<Item = &W> {
        self.writes.iter().filter_map(|asked| asked.downcast_ref())
    }

    /// What the last write asked for as a `W` that is still under way was asked for.
    pub(super) fn last_asked<W: 'static>(&self) -> Option<&W> {
        self.asked().next_back()
    }

    /// Drops the read of `key` under way, if any, so that it shows nothing: what it read may be
    /// older than what is shown now. Returns whether there was one.
    pub(super) fn forget_read(&mut self, key: &Read) -> bool {
        self.reads.remove(key).is_some()
    }

    /// Drops every read of the open database under way, before it is lent, so that it shows
    /// nothing. Its worker goes on until it is done: [`Self::take_stored_readers`]. What takes the
    /// database back reads again what is on screen: [`AppView::reload_after_loan`].
    pub(super) fn forget_stored_reads(&mut self) {
        self.reads.retain(|read, _| read.outlives_the_database());
    }

    /// Hands over the workers that read the open database, to be waited for until each has closed
    /// its connection. Take the database off the session first, so that no further one opens it.
    pub(super) fn take_stored_readers(&mut self) -> InFlight {
        std::mem::take(&mut self.stored_readers)
    }
}

impl AppView {
    /// Whether a read or a write is under way, or work waits for the writes.
    #[doc(hidden)]
    pub fn work_busy(&self) -> bool {
        !self.work.reads.is_empty() || self.work.is_writing() || !self.work.after_writes.is_empty()
    }

    /// Holds every write asked for from now on until the returned hold is dropped, however long
    /// that takes. A lock on the database holds one only until SQLite's busy timeout ends.
    #[doc(hidden)]
    pub fn hold_writes(&mut self, cx: &mut Context<Self>) -> WritesHold {
        let (release, held) = PendingWrite::new();
        self.write_files(
            EveryTime,
            move || {
                held.wait();
                anyhow::Ok(())
            },
            |_, _, _, _| {},
            cx,
        );
        WritesHold { _release: release }
    }

    /// Where a worker opens the database the session has open, if it has one open.
    pub(super) fn database_location(&self) -> Option<DatabaseLocation> {
        let directory = self.session.directory()?;
        let key = self.keys().map(|keys| keys.db_key().clone());
        Some((directory.database_path(), key))
    }

    /// Runs `read` off the foreground on a read-only connection of its own once every write asked
    /// for before it is over, then gives `show` its outcome, unless a newer read of `key` replaced
    /// this one meanwhile. `show` hears why the database could not be opened, or that none was
    /// open when this was asked for, as an error.
    pub(super) fn read<T, E>(
        &mut self,
        key: Read,
        read: impl FnOnce(&Database) -> Result<T, E> + Send + 'static,
        show: impl FnOnce(&mut Self, anyhow::Result<T>, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) where
        T: Send + 'static,
        E: From<DbError> + Into<anyhow::Error> + 'static,
    {
        let location = self.database_location();
        let reader = self.work.stored_readers.guard();
        let reading = move || -> anyhow::Result<T> {
            // Declared before the connection, so dropped after it is closed.
            let _reader = reader;
            let (path, key) = location.context(DATABASE_CLOSED)?;
            let db = Database::open_for_reading(&path, key.as_ref())
                .map_err(|error| E::from(error).into())?;
            read(&db).map_err(Into::into)
        };
        self.read_files(key, reading, show, cx);
    }

    /// [`Self::read`] for what is kept in files. `read` gets no database.
    pub(super) fn read_files<T: Send + 'static, E: Into<anyhow::Error> + 'static>(
        &mut self,
        key: Read,
        read: impl FnOnce() -> Result<T, E> + Send + 'static,
        show: impl FnOnce(&mut Self, anyhow::Result<T>, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let (last_write, last_handed_over) = if key.overtakes_writes() {
            (None, None)
        } else {
            (self.work.last_write(), self.work.last_handed_over.clone())
        };
        let reading = run_blocking(cx, move || {
            if let Some(last_write) = last_write {
                last_write.wait();
            }
            read()
        });
        let window = self.window;
        let under_way = key.clone();
        let task = cx.spawn(async move |this, cx| {
            let outcome = reading.await;
            if let Some(last_handed_over) = last_handed_over {
                last_handed_over.over().await;
            }
            in_window(&this, window, cx, |view, window, cx| {
                view.work.reads.remove(&under_way);
                show(view, outcome, window, cx);
                view.run_after_writes(window, cx);
            });
        });
        self.work.reads.insert(key, task);
    }

    /// Runs `write` off the foreground on a connection of its own once every write asked for
    /// before it is over, then gives `done` its outcome. `done` hears why the database could not
    /// be opened, or that none was open when this was asked for, as an error.
    ///
    /// `asked` says what the write was asked for. A write equal to the last one of its type still
    /// under way is dropped, so that a repeated key stores one change: make the type say
    /// everything the write stores, and give the writes of one kind of object one type, so that a
    /// change, its reversal and the change again are three writes. A write whose `done` must run
    /// is asked for as [`EveryTime`].
    pub(super) fn write<W, T, E>(
        &mut self,
        asked: W,
        write: impl FnOnce(&mut Database) -> Result<T, E> + Send + 'static,
        done: impl FnOnce(&mut Self, anyhow::Result<T>, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> Asked
    where
        W: PartialEq + 'static,
        T: Send + 'static,
        E: Into<anyhow::Error> + 'static,
    {
        let location = self.database_location();
        let writing = move || -> anyhow::Result<T> {
            let (path, key) = location.context(DATABASE_CLOSED)?;
            let mut db = Database::open_current(&path, key.as_ref())?;
            write(&mut db).map_err(Into::into)
        };
        self.write_files(asked, writing, done, cx)
    }

    /// [`Self::write`] for what is kept in files. `write` gets no database.
    pub(super) fn write_files<W, T, E>(
        &mut self,
        asked: W,
        write: impl FnOnce() -> Result<T, E> + Send + 'static,
        done: impl FnOnce(&mut Self, anyhow::Result<T>, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> Asked
    where
        W: PartialEq + 'static,
        T: Send + 'static,
        E: Into<anyhow::Error> + 'static,
    {
        if self.work.last_asked() == Some(&asked) {
            return Asked::UnderWay;
        }
        self.work.writes.push_back(Box::new(asked));
        let (write_done, written) = PendingWrite::new();
        let previous = self.work.last_write.replace(written.clone());
        self.chat.update(cx, |chat, _| chat.wait_for_write(written));
        let writing = run_blocking(cx, move || {
            let _write_done = write_done;
            if let Some(previous) = previous {
                previous.wait();
            }
            write()
        });
        let (handed_over, outcome_handed_over) = PendingWrite::new();
        let previous = self.work.last_handed_over.replace(outcome_handed_over);
        let window = self.window;
        cx.spawn(async move |this, cx| {
            let _handed_over = handed_over;
            if let Some(previous) = previous {
                previous.over().await;
            }
            let outcome = writing.await;
            in_window(&this, window, cx, |view, window, cx| {
                view.work.writes.pop_front();
                done(view, outcome, window, cx);
                view.run_after_writes(window, cx);
            });
        })
        .detach();
        Asked::Queued
    }

    /// Runs `then` as soon as no write is under way and the outcome of each is handled, those
    /// asked for after this call included: right after the update under way when none is.
    pub(super) fn after_writes(
        &mut self,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        self.work.after_writes.push_back(Box::new(then));
        if !self.work.is_writing() {
            let window = self.window;
            let this = cx.weak_entity();
            cx.defer(move |cx| in_window(&this, window, cx, Self::run_after_writes));
        }
    }

    fn run_after_writes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        while !self.work.is_writing()
            && let Some(then) = self.work.after_writes.pop_front()
        {
            then(self, window, cx);
        }
    }
}

/// Runs `then` in an update of `window`. A window that is gone takes the app with it, so nothing
/// is left to tell.
pub(super) fn in_window(
    this: &WeakEntity<AppView>,
    window: AnyWindowHandle,
    cx: &mut impl AppContext,
    then: impl FnOnce(&mut AppView, &mut Window, &mut Context<AppView>),
) {
    cx.update_window(window, |_, window, cx| {
        this.update(cx, |view, cx| then(view, window, cx)).ok();
    })
    .ok();
}

/// Runs `work` on the tokio runtime's blocking pool and resolves to its outcome. Fails with the
/// error `work` returned, or with why the worker did not return. For the work the module docs
/// keep out of the queue; a read or a write goes through [`AppView::read`] or
/// [`AppView::write`].
pub(super) fn run_blocking<T, E, F>(
    cx: &App,
    work: F,
) -> impl Future<Output = anyhow::Result<T>> + use<T, E, F>
where
    F: FnOnce() -> Result<T, E> + Send + 'static,
    T: Send + 'static,
    E: Into<anyhow::Error>,
{
    let working = tokio_bridge::spawn_blocking(cx, move || work().map_err(Into::into));
    async move { working.await? }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;

    #[gpui::test]
    async fn work_that_panics_ends_in_an_error_that_says_so(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        cx.update(tokio_bridge::init).expect("the runtime starts");

        let ran = cx.update(|cx| run_blocking(cx, || -> anyhow::Result<()> { panic!("torn") }));

        let error = format!("{:#}", ran.await.expect_err("the work panicked"));
        assert!(error.contains("torn"), "{error}");
    }
}
