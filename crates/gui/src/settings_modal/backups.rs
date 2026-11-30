//! The Backups group of Data & security: Back up now with its progress or failure, and the
//! backup point list.
//!
//! [`AppView`](crate::app_view::AppView) takes the backups and reads the list; this module shows
//! what it hands over. Whether Back up now can run, and the progress it shows, come from the
//! app's [`DataOperations`], so a Settings opened while a backup runs shows it too.

use std::rc::Rc;

use adamantine_app::backup_points::BackupPoint;
use adamantine_app::data_operation::{DataOperation, DataOperations};
use gpui::{
    AnyElement, App, Context, FocusHandle, Pixels, Role, ScrollStrategy, SharedString, div,
    prelude::*, px, size,
};
use gpui_component::{ActiveTheme as _, VirtualListScrollHandle, h_flex, v_flex, v_virtual_list};

use super::SettingsModal;
use crate::keyboard::{
    CursorDirection, NextItem, PreviousItem, SETTINGS_BACKUPS_CONTEXT, cursor_index,
};
use crate::theme::{self, type_scale::SECONDARY_SIZE};

pub const BACK_UP_NOW_SELECTOR: &str = "settings-back-up-now";
const BACKUP_NOTE_ID: &str = "settings-back-up-now-note";

const POINT_ROW_HEIGHT: Pixels = px(32.);
/// The list grows with its points up to this many rows, then scrolls.
const VISIBLE_POINTS: usize = 6;
const COLUMN_GAP: Pixels = px(8.);
const KIND_WIDTH: Pixels = px(36.);
const SIZE_WIDTH: Pixels = px(64.);
const ENCRYPTION_WIDTH: Pixels = px(92.);
const KEY_STATUS_WIDTH: Pixels = px(156.);

/// Names a backup point's row while it is on screen.
pub fn backup_point_selector(id: &str) -> String {
    format!("settings-backup-point-{id}")
}

pub(super) struct Backups {
    operations: DataOperations,
    /// `None` until the backup points have been read.
    points: Option<Result<Vec<BackupPoint>, String>>,
    /// Why the last Back up now failed.
    failure: Option<String>,
    /// The selected row.
    cursor: Option<usize>,
    focus: FocusHandle,
    scroll: VirtualListScrollHandle,
}

impl Backups {
    pub(super) fn new(operations: DataOperations, cx: &mut App) -> Self {
        Self {
            operations,
            points: None,
            failure: None,
            cursor: None,
            focus: cx.focus_handle(),
            scroll: VirtualListScrollHandle::new(),
        }
    }

    /// Whether a data operation runs, which Back up now has to wait for.
    pub(super) fn busy(&self) -> bool {
        self.operations.running().is_some()
    }

    /// The line under Back up now: its progress, what it waits for, or why it failed.
    pub(super) fn note(&self) -> Option<String> {
        match self.operations.running() {
            Some(DataOperation::Backup) => Some("Taking a backup…".to_owned()),
            Some(other) => Some(format!("Wait for {other} to finish.")),
            None => self
                .failure
                .as_ref()
                .map(|error| format!("The backup failed: {error}")),
        }
    }

    fn listed(&self) -> &[BackupPoint] {
        match &self.points {
            Some(Ok(points)) => points,
            _ => &[],
        }
    }

    fn status(&self) -> Option<SharedString> {
        match &self.points {
            None => Some("Reading the backup points…".into()),
            Some(Err(error)) => {
                Some(format!("The backup points could not be read: {error}").into())
            }
            Some(Ok(points)) if points.is_empty() => Some("No backup points yet".into()),
            Some(Ok(_)) => None,
        }
    }
}

impl SettingsModal {
    /// The backup points, newest first: `None` until they have been read, and why they could
    /// not be read if that failed.
    pub fn backup_points(&self) -> Option<&Result<Vec<BackupPoint>, String>> {
        self.backups.points.as_ref()
    }

    /// What the Back up now row says under its title, if anything.
    pub fn backup_note(&self) -> Option<String> {
        self.backups.note()
    }

    /// Back up now has started: a failure it showed before is cleared.
    pub(crate) fn begin_backup(&mut self, cx: &mut Context<Self>) {
        self.backups.failure = None;
        cx.notify();
    }

    /// Back up now has ended, with the reason when it failed.
    pub(crate) fn finish_backup(&mut self, outcome: Result<(), String>, cx: &mut Context<Self>) {
        self.backups.failure = outcome.err();
        cx.notify();
    }

    /// Shows the backup points as read, newest first, keeping the selected row in range.
    pub(crate) fn show_backup_points(
        &mut self,
        points: Result<Vec<BackupPoint>, String>,
        cx: &mut Context<Self>,
    ) {
        self.backups.points = Some(points);
        let count = self.backups.listed().len();
        self.backups.cursor = self
            .backups
            .cursor
            .filter(|_| count > 0)
            .map(|at| at.min(count - 1));
        cx.notify();
    }

    pub(super) fn backup_note_element(&self, cx: &App) -> Option<AnyElement> {
        let failed = self.backups.failure.is_some() && !self.backups.busy();
        self.backups.note().map(|note| {
            div()
                .id(BACKUP_NOTE_ID)
                .role(Role::Status)
                .text_size(SECONDARY_SIZE)
                .text_color(if failed {
                    cx.theme().danger
                } else {
                    cx.theme().muted_foreground
                })
                .child(note)
                .into_any_element()
        })
    }

    fn move_backup_cursor(&mut self, direction: CursorDirection, cx: &mut Context<Self>) {
        let count = self.backups.listed().len();
        if let Some(position) = cursor_index(self.backups.cursor, count, direction) {
            self.backups.cursor = Some(position);
            self.backups
                .scroll
                .scroll_to_item(position, ScrollStrategy::Nearest);
            cx.notify();
        }
    }

    /// The backup point list: a status line until there are points, then a virtualized list
    /// that the arrow keys move through.
    pub(super) fn backup_point_list(&self, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let count = self.backups.listed().len();
        let list = v_flex()
            .id("settings-backup-points")
            .key_context(SETTINGS_BACKUPS_CONTEXT)
            .track_focus(&self.backups.focus.clone().tab_stop(count > 0))
            .role(Role::ListBox)
            .aria_label("Backup points")
            .w_full()
            .map(|list| theme::focus_ring(list, false, cx))
            .focus(|style| theme::focus_ring(style, true, cx))
            .on_action(cx.listener(|view, _: &PreviousItem, _, cx| {
                view.move_backup_cursor(CursorDirection::Previous, cx);
            }))
            .on_action(cx.listener(|view, _: &NextItem, _, cx| {
                view.move_backup_cursor(CursorDirection::Next, cx);
            }));
        if let Some(status) = self.backups.status() {
            return list.child(
                div()
                    .py_2()
                    .text_size(SECONDARY_SIZE)
                    .text_color(cx.theme().muted_foreground)
                    .child(status),
            );
        }
        let sizes = Rc::new(vec![size(px(0.), POINT_ROW_HEIGHT); count]);
        list.h(POINT_ROW_HEIGHT * count.min(VISIBLE_POINTS) as f32)
            .child(
                v_virtual_list(
                    cx.entity(),
                    "settings-backup-point-rows",
                    sizes,
                    |view, visible, _, cx| {
                        visible
                            .filter_map(|position| view.backup_point_row(position, cx))
                            .collect()
                    },
                )
                .track_scroll(&self.backups.scroll),
            )
    }

    fn backup_point_row(&self, position: usize, cx: &App) -> Option<impl IntoElement + use<>> {
        let point = self.backups.listed().get(position)?;
        let selected = self.backups.cursor == Some(position);
        let selector = backup_point_selector(&point.id);
        let when = point.when_label();
        let key_status = point.key_status.to_string();
        let label = format!(
            "{when}, {}, {}, {}, {key_status}",
            point.kind_label(),
            point.size_label(),
            point.encryption_label()
        );
        let column = |width: Pixels, text: SharedString| {
            div().w(width).flex_shrink_0().truncate().child(text)
        };
        Some(
            h_flex()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector)
                .role(Role::ListBoxOption)
                .aria_label(label)
                .aria_selected(selected)
                .w_full()
                .h(POINT_ROW_HEIGHT)
                .px_2()
                .gap(COLUMN_GAP)
                .rounded(cx.theme().radius)
                .text_size(SECONDARY_SIZE)
                .when(selected, |row| row.bg(cx.theme().accent))
                .child(div().flex_1().min_w_0().truncate().child(when))
                .child(column(KIND_WIDTH, point.kind_label().into()))
                .child(column(SIZE_WIDTH, point.size_label().into()))
                .child(column(ENCRYPTION_WIDTH, point.encryption_label().into()))
                .child(column(KEY_STATUS_WIDTH, key_status.into())),
        )
    }
}
