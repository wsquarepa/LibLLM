//! The Backups group of Data & security: Back up now with its progress or failure, Replace
//! database, and the backup point list with each point's actions.
//!
//! [`AppView`](crate::app_view::AppView) takes the backups and reads the list; this module shows
//! what it hands over. Whether Back up now can run, and the progress it shows, come from the
//! app's [`DataOperations`], so a Settings opened while a backup runs shows it too. While the
//! backup index cannot open, the actions are disabled and the Backups heading says so, with the
//! reason and the steps that fix it under Details. That can be found while the page is in view,
//! so nothing moves for it: the line beside the heading takes no room of its own, and points
//! already listed stay.

use std::rc::Rc;

use adamantine_app::backup_points::{
    BackupPoint, IndexUnavailable, ListBackupPointsError, listed_when_label,
};
use adamantine_app::data_operation::{DataOperation, DataOperations};
use adamantine_backup::BackupError;
use adamantine_core::text::error_chain;
use gpui::{
    App, Context, Entity, FocusHandle, KeyContext, MouseButton, MouseDownEvent, Pixels, Point,
    Role, ScrollStrategy, SharedString, Window, div, point, prelude::*, px, size,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::menu::PopupMenuItem;
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, VirtualListScrollHandle, h_flex,
    v_flex, v_virtual_list,
};
use gpui_kit_assets::IconName;

use super::catalog::{BACKUP_POINTS_HEADING, BACKUPS_HEADING};
use super::rows::{RowStatus, narrow_below};
use super::{SettingsEvent, SettingsModal};
use crate::app_view::feedback::show_report;
use crate::dialog_controls::revealed_on_focus;
use crate::feedback_line::{FeedbackLine, Tone, details_button, details_selector, summed_up_line};
use crate::keyboard::{
    CursorDirection, NextItem, OpenContextMenu, PreviousItem, ROW_MENU_CONTEXT,
    SETTINGS_BACKUPS_CONTEXT, cursor_index,
};
use crate::row_menu::RowMenu;
use crate::theme::{self, type_scale::SECONDARY_SIZE};
use crate::tooltip::tooltipped;

pub const BACK_UP_NOW_SELECTOR: &str = "settings-back-up-now";
pub const REPLACE_DATABASE_SELECTOR: &str = "settings-replace-database";
const BACKUP_POINTS_STATUS_ID: &str = "settings-backup-points-status";
/// Names why the backup index cannot open and the steps that fix it.
pub const BACKUP_INDEX_NOTICE_SELECTOR: &str = "settings-backup-index-notice";

/// Names the same notice beside the backup points that are still listed.
pub const BACKUP_POINTS_NOTICE_SELECTOR: &str = "settings-backup-points-notice";

/// Why a backup action is disabled while the backup index cannot open.
pub const INDEX_UNAVAILABLE_NOTE: &str =
    "Unavailable while the backup index cannot open; Backups has the steps to fix it.";

/// One line, as tall as its buttons, and room between the rows.
const POINT_ROW_HEIGHT: Pixels = px(40.);
/// When the point was taken over a line with its buttons, and room between the rows.
const NARROW_POINT_ROW_HEIGHT: Pixels = px(56.);
/// Inside a point's row, on each side. The list reaches this far past the rows above it, so
/// that its text and buttons line up with theirs.
const POINT_ROW_PADDING: Pixels = px(4.);
/// The list grows with its points up to this many rows, then scrolls.
const VISIBLE_POINTS: usize = 6;
const COLUMN_GAP: Pixels = px(8.);
const ACTION_SIZE: Pixels = px(24.);
const ACTION_ICON_SIZE: Pixels = px(14.);

/// Names a backup point's row while it is on screen.
pub fn backup_point_selector(id: &str) -> String {
    format!("settings-backup-point-{id}")
}

/// Names the Restore… button of a backup point's row.
pub fn restore_selector(id: &str) -> String {
    format!("settings-restore-{id}")
}

/// Names the "Check with its passkey…" button of an archived backup point's row.
pub fn check_with_passkey_selector(id: &str) -> String {
    format!("settings-check-with-passkey-{id}")
}

/// Names what a backup point's row says sets the point apart, such as "Earlier passkey".
pub fn backup_point_status_selector(id: &str) -> String {
    format!("settings-backup-point-status-{id}")
}

/// Names the date and time in a backup point's row.
pub fn backup_point_date_selector(id: &str) -> String {
    format!("settings-backup-point-date-{id}")
}

/// What can be done to a backup point, from its row and from its context menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PointAction {
    Restore,
    CheckWithPasskey,
}

impl PointAction {
    /// Every action, in the order rows and menus show them: Restore last, so that it stands at
    /// one place in every row.
    const ALL: [PointAction; 2] = [PointAction::CheckWithPasskey, PointAction::Restore];

    fn label(self) -> &'static str {
        match self {
            PointAction::Restore => "Restore…",
            PointAction::CheckWithPasskey => "Check with its passkey…",
        }
    }

    fn selector(self, id: &str) -> String {
        match self {
            PointAction::Restore => restore_selector(id),
            PointAction::CheckWithPasskey => check_with_passkey_selector(id),
        }
    }

    fn offered_for(self, point: &BackupPoint) -> bool {
        match self {
            PointAction::Restore => true,
            PointAction::CheckWithPasskey => point.key_status.is_archived(),
        }
    }
}

/// The actions `point` offers, in the order [`PointAction::ALL`] gives.
fn point_actions(point: &BackupPoint) -> impl Iterator<Item = PointAction> + use<'_> {
    PointAction::ALL
        .into_iter()
        .filter(|action| action.offered_for(point))
}

pub(super) struct Backups {
    operations: DataOperations,
    /// Why the backup index cannot open, while it cannot.
    unavailable: Option<IndexUnavailable>,
    /// `None` until the backup points have been read.
    points: Option<Result<Vec<BackupPoint>, ListBackupPointsError>>,
    /// The selected row.
    cursor: Option<usize>,
    /// Set by [`Self::fit`].
    row_height: Pixels,
    focus: FocusHandle,
    scroll: VirtualListScrollHandle,
    row_menu: Entity<RowMenu>,
}

impl Backups {
    pub(super) fn new(operations: DataOperations, cx: &mut App) -> Self {
        Self {
            operations,
            unavailable: None,
            points: None,
            cursor: None,
            row_height: POINT_ROW_HEIGHT,
            focus: cx.focus_handle(),
            scroll: VirtualListScrollHandle::new(),
            row_menu: cx.new(|_| RowMenu::default()),
        }
    }

    /// Gives each row the height that its text takes in Settings of this `width`. A narrow
    /// Settings, below [`narrow_below`], gives a point's buttons a line of their own.
    pub(super) fn fit(&mut self, width: Pixels) {
        self.row_height = if width < narrow_below() {
            NARROW_POINT_ROW_HEIGHT
        } else {
            POINT_ROW_HEIGHT
        };
    }

    /// Whether Settings is so narrow that controls wrap below their text, as of the last
    /// [`Self::fit`].
    pub(super) fn is_narrow(&self) -> bool {
        self.row_height == NARROW_POINT_ROW_HEIGHT
    }

    /// Whether the backup actions cannot run now: a data operation runs, which they have to
    /// wait for, or the backup index cannot open.
    pub(super) fn actions_blocked(&self) -> bool {
        self.operations.running().is_some() || self.unavailable.is_some()
    }

    /// What stands in place of what needs the index, while the backup index cannot open.
    pub(super) fn index_unavailable_note(&self) -> Option<String> {
        self.unavailable
            .as_ref()
            .map(|_| INDEX_UNAVAILABLE_NOTE.to_owned())
    }

    /// Why the backup index cannot open and the steps that fix it, while it cannot.
    fn index_notice(&self) -> Option<SharedString> {
        self.unavailable.as_ref().map(|unavailable| {
            format!(
                "{unavailable}\nTo fix it by hand:\n{}\nThen close and reopen Settings.",
                unavailable.recovery_steps()
            )
            .into()
        })
    }

    /// The data operation that runs, if any.
    pub(super) fn running(&self) -> Option<DataOperation> {
        self.operations.running()
    }

    /// The context menu of the point rows, drawn once by the modal.
    pub(super) fn row_menu(&self) -> &Entity<RowMenu> {
        &self.row_menu
    }

    fn listed(&self) -> &[BackupPoint] {
        match &self.points {
            Some(Ok(points)) => points,
            _ => &[],
        }
    }

    /// What stands in place of the points while there are none to list.
    fn status(&self) -> Option<RowStatus> {
        match &self.points {
            Some(Ok(points)) if !points.is_empty() => None,
            _ if self.unavailable.is_some() => Some(RowStatus::quiet(INDEX_UNAVAILABLE_NOTE)),
            // A data operation puts the read off, so that nothing is being read.
            None => Some(RowStatus::quiet(
                self.running()
                    .filter(|&running| running != DataOperation::BackupIndexRead)
                    .map_or_else(
                        || "Reading the backup points…".to_owned(),
                        DataOperation::wait_note,
                    ),
            )),
            Some(Err(error)) => {
                // Only a file that was read and does not parse is known to be repaired by a
                // rebuild.
                let summary = match error {
                    ListBackupPointsError::Index(BackupError::IndexParse { .. }) => {
                        "The list of backup points is damaged. Use Rebuild index to repair it.\n"
                    }
                    _ => "The backup points could not be read: ",
                };
                Some(RowStatus::failed(format!(
                    "{summary}{}",
                    error_chain(error)
                )))
            }
            Some(Ok(_)) => Some(RowStatus::quiet("No backup points yet")),
        }
    }
}

impl SettingsModal {
    /// The backup points, newest first: `None` until they have been read, and why they could
    /// not be read if that failed.
    pub fn backup_points(&self) -> Option<&Result<Vec<BackupPoint>, ListBackupPointsError>> {
        self.backups.points.as_ref()
    }

    /// What the backup point list shows in place of its points: that they are being read or what
    /// the read waits for, why they could not be or that the backup index cannot open, or that
    /// there are none.
    pub fn backup_points_status(&self) -> Option<SharedString> {
        self.backups.status().map(|status| status.text.into())
    }

    /// Why the backup index cannot open and the steps that fix it, while it cannot.
    pub fn backup_index_notice(&self) -> Option<SharedString> {
        self.backups.index_notice()
    }

    /// [`Self::backup_index_notice`] as one line for beside `heading`, if the rows under it need
    /// the index and do not say so themselves. Short enough for the smallest window.
    pub(super) fn index_notice_line(&self, heading: &'static str) -> Option<FeedbackLine> {
        let selector = match heading {
            BACKUPS_HEADING => BACKUP_INDEX_NOTICE_SELECTOR,
            BACKUP_POINTS_HEADING if self.backups.status().is_none() => {
                BACKUP_POINTS_NOTICE_SELECTOR
            }
            _ => return None,
        };
        let notice = self.backup_index_notice()?;
        Some(summed_up_line(
            selector,
            heading,
            "Index cannot open".into(),
            notice,
            Tone::Failed,
        ))
    }

    /// The focus of the backup point list, which the arrow keys move through.
    pub fn backup_points_focus(&self) -> &FocusHandle {
        &self.backups.focus
    }

    /// Shows why the backup index cannot open, or that it can.
    pub(crate) fn show_backup_index_unavailable(
        &mut self,
        unavailable: Option<IndexUnavailable>,
        cx: &mut Context<Self>,
    ) {
        self.backups.unavailable = unavailable;
        cx.notify();
    }

    /// Shows the backup points as read, newest first, keeping the selected row in range.
    pub(crate) fn show_backup_points(
        &mut self,
        points: Result<Vec<BackupPoint>, ListBackupPointsError>,
        cx: &mut Context<Self>,
    ) {
        // Points read before the index stopped opening stay listed, their actions disabled, so
        // that the page keeps its height.
        let unopened = matches!(points, Err(ListBackupPointsError::IndexUnavailable(_)));
        if unopened && !self.backups.listed().is_empty() {
            return;
        }
        self.backups.points = Some(points);
        let count = self.backups.listed().len();
        self.backups.cursor = self
            .backups
            .cursor
            .filter(|_| count > 0)
            .map(|at| at.min(count - 1));
        cx.notify();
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

    /// The event that asks for `action` on `point`, which a question about it names as the list
    /// does.
    fn point_event(&self, action: PointAction, point: &BackupPoint) -> SettingsEvent {
        match action {
            PointAction::Restore => {
                let listed = self.backups.listed();
                let position = listed.iter().position(|other| other.id == point.id);
                SettingsEvent::Restore {
                    point: point.clone(),
                    taken: position.map_or_else(
                        || point.when_label(),
                        |position| listed_when_label(listed, position),
                    ),
                }
            }
            PointAction::CheckWithPasskey => SettingsEvent::CheckWithPasskey(point.id.clone()),
        }
    }

    /// Opens the context menu of the point at `position` in the list at `at`, in window
    /// coordinates, with the point's actions. A point with none opens no menu.
    fn open_point_menu(
        &mut self,
        position: usize,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Its actions would fail on an index that cannot open, as their buttons say by being
        // greyed.
        if self.backups.unavailable.is_some() {
            return;
        }
        let Some(point) = self.backups.listed().get(position) else {
            return;
        };
        let modal = cx.weak_entity();
        let items: Vec<PopupMenuItem> = point_actions(point)
            .map(|action| {
                let modal = modal.clone();
                let point = point.clone();
                PopupMenuItem::new(action.label()).on_click(move |_, _, cx| {
                    // A Settings that is gone has no point left to act on.
                    modal
                        .update(cx, |modal, cx| cx.emit(modal.point_event(action, &point)))
                        .ok();
                })
            })
            .collect();
        if items.is_empty() {
            return;
        }
        self.backups.cursor = Some(position);
        window.focus(&self.backups.focus, cx);
        self.backups
            .row_menu
            .update(cx, |menu, cx| menu.open(at, items, window, cx));
        cx.notify();
    }

    /// Where the context menu of the selected point opens from the keyboard: at its row, or at
    /// the top of the list while the row is scrolled out above it.
    fn point_menu_position(&self) -> Option<(usize, Point<Pixels>)> {
        let position = self.backups.cursor?;
        // The virtual list lays its rows out itself, so the scroll handle has no bounds for them;
        // every row is as tall as the next from the top of the list's viewport.
        let viewport = self.backups.scroll.bounds();
        let top = viewport.top()
            + self.backups.row_height * position as f32
            + self.backups.scroll.offset().y;
        Some((position, point(viewport.left(), top.max(viewport.top()))))
    }

    /// The backup point list: a status line until there are points, then a virtualized list
    /// that the arrow keys move through.
    pub(super) fn backup_point_list(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let count = self.backups.listed().len();
        let mut keys = KeyContext::default();
        keys.add(SETTINGS_BACKUPS_CONTEXT);
        keys.add(ROW_MENU_CONTEXT);
        let list = v_flex()
            .id("settings-backup-points")
            .key_context(keys)
            .track_focus(&self.backups.focus.clone().tab_stop(count > 0))
            .role(Role::ListBox)
            .aria_label("Backup points")
            .mx(-(POINT_ROW_PADDING + theme::FOCUS_RING_WIDTH))
            .map(|list| theme::focus_ring(list, false, cx))
            .focus_visible(|style| theme::focus_ring(style, true, cx))
            .on_action(cx.listener(|view, _: &PreviousItem, _, cx| {
                view.move_backup_cursor(CursorDirection::Previous, cx);
            }))
            .on_action(cx.listener(|view, _: &NextItem, _, cx| {
                view.move_backup_cursor(CursorDirection::Next, cx);
            }))
            .on_action(cx.listener(|view, _: &OpenContextMenu, window, cx| {
                if let Some((position, at)) = view.point_menu_position() {
                    view.open_point_menu(position, at, window, cx);
                }
            }));
        if let Some(RowStatus { text, tone }) = self.backups.status() {
            let said = v_flex()
                .id(BACKUP_POINTS_STATUS_ID)
                .debug_selector(|| BACKUP_POINTS_STATUS_ID.to_owned())
                .role(Role::Status)
                .px(POINT_ROW_PADDING)
                .py_2()
                .text_size(SECONDARY_SIZE)
                .text_color(cx.theme().muted_foreground);
            let said = match tone {
                // Wraps rather than being cut, so that what to do about it shows at any width.
                // The list is the last group, so nothing is below it to move.
                Tone::Failed => {
                    let report = SharedString::from(text);
                    let summary = report.lines().next().unwrap_or_default().to_owned();
                    let details = (summary != report.as_ref()).then(|| {
                        h_flex().child(details_button(
                            details_selector(BACKUP_POINTS_STATUS_ID).into(),
                            BACKUP_POINTS_HEADING,
                            report,
                            show_report,
                        ))
                    });
                    said.role(Role::Alert)
                        .text_color(cx.theme().danger)
                        .child(summary)
                        .children(details)
                }
                Tone::Quiet | Tone::Warning => said.child(text),
            };
            return revealed_on_focus(list.child(said));
        }
        let row_height = self.backups.row_height;
        let sizes = Rc::new(vec![size(px(0.), row_height); count]);
        let height = row_height * count.min(VISIBLE_POINTS) as f32;
        revealed_on_focus(
            list.h(height).child(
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
            ),
        )
    }

    fn backup_point_row(
        &self,
        position: usize,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let point = self.backups.listed().get(position)?;
        let selected = self.backups.cursor == Some(position);
        let selector = backup_point_selector(&point.id);
        let when = listed_when_label(self.backups.listed(), position);
        let age = point.age_label();
        let said = [
            Some(when.clone()),
            age.clone(),
            Some(point.kind_label().to_owned()),
            Some(point.size_label()),
            Some(point.key_status_label()),
        ];
        let label = SharedString::from(said.into_iter().flatten().collect::<Vec<_>>().join(", "));
        let taken = h_flex()
            .gap(COLUMN_GAP)
            .child(
                div()
                    .debug_selector({
                        let date = backup_point_date_selector(&point.id);
                        move || date
                    })
                    .child(when),
            )
            .children(age.map(|age| div().text_color(cx.theme().muted_foreground).child(age)));
        let exception = point.exception_label(self.encrypted).map(|exception| {
            let status = backup_point_status_selector(&point.id);
            div()
                .debug_selector(move || status)
                .truncate()
                .child(exception)
        });
        let exception = div().flex_1().min_w_0().children(exception);
        // On the row's text and not its buttons, which have tooltips of their own.
        let stored = Some(SharedString::from(point.storage_label()));
        let storage = format!("{selector}-storage");
        let buttons = self.point_action_buttons(point, cx);
        let content = if self.backups.is_narrow() {
            v_flex()
                .child(tooltipped(storage, stored, taken))
                .child(h_flex().gap(COLUMN_GAP).child(exception).child(buttons))
        } else {
            let text = h_flex().gap(COLUMN_GAP).child(taken).child(exception);
            v_flex().child(
                h_flex()
                    .gap(COLUMN_GAP)
                    .child(tooltipped(storage, stored, text).flex_1().min_w_0())
                    .child(buttons),
            )
        };
        Some(
            v_flex()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector)
                .role(Role::ListBoxOption)
                .aria_label(label)
                .aria_selected(selected)
                .w_full()
                .h(self.backups.row_height)
                .px(POINT_ROW_PADDING)
                .justify_center()
                .rounded(cx.theme().radius)
                .text_size(SECONDARY_SIZE)
                .when(selected, |row| row.bg(cx.theme().accent))
                .child(content)
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |view, event: &MouseDownEvent, window, cx| {
                        // The list would otherwise take the focus back from the menu.
                        window.prevent_default();
                        cx.stop_propagation();
                        view.open_point_menu(position, event.position, window, cx);
                    }),
                ),
        )
    }

    /// A button for each action `point` offers, at the end of its row: Restore, which every
    /// point offers, in words, and the others as icons.
    fn point_action_buttons(&self, point: &BackupPoint, cx: &mut Context<Self>) -> gpui::Div {
        let blocked = self.backups.actions_blocked();
        let buttons = point_actions(point).map(|action| {
            let selector = action.selector(&point.id);
            let point = point.clone();
            let button = Button::new(SharedString::from(selector.clone()));
            div()
                .debug_selector({
                    let selector = selector.clone();
                    move || selector
                })
                .child(
                    match action {
                        PointAction::Restore => button.small().label(action.label()),
                        PointAction::CheckWithPasskey => button
                            .ghost()
                            .size(ACTION_SIZE)
                            .p_0()
                            .child(Icon::new(IconName::KeyRound).with_size(ACTION_ICON_SIZE))
                            .accessibility_label(action.label())
                            .tooltip(action.label()),
                    }
                    .disabled(blocked)
                    .on_click(cx.listener(move |view, _, _, cx| {
                        cx.emit(view.point_event(action, &point));
                    })),
                )
        });
        h_flex().flex_shrink_0().gap(COLUMN_GAP).children(buttons)
    }
}
