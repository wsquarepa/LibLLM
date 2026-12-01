//! The Backups group of Data & security: Back up now with its progress or failure, Replace
//! database from file…, and the backup point list with each point's actions.
//!
//! [`AppView`](crate::app_view::AppView) takes the backups and reads the list; this module shows
//! what it hands over. Whether Back up now can run, and the progress it shows, come from the
//! app's [`DataOperations`], so a Settings opened while a backup runs shows it too.

use std::rc::Rc;

use adamantine_app::backup_points::{BackupPoint, KeyStatus};
use adamantine_app::data_operation::{DataOperation, DataOperations};
use gpui::{
    AnyElement, App, Context, Entity, FocusHandle, KeyContext, MouseButton, MouseDownEvent, Pixels,
    Point, Role, ScrollStrategy, SharedString, Window, div, point, prelude::*, px, size,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::menu::PopupMenuItem;
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, VirtualListScrollHandle, h_flex,
    v_flex, v_virtual_list,
};
use gpui_kit_assets::IconName;

use super::{SettingsEvent, SettingsModal};
use crate::keyboard::{
    CursorDirection, NextItem, OpenContextMenu, PreviousItem, ROW_MENU_CONTEXT,
    SETTINGS_BACKUPS_CONTEXT, cursor_index,
};
use crate::row_menu::RowMenu;
use crate::theme::{self, type_scale::SECONDARY_SIZE};

pub const BACK_UP_NOW_SELECTOR: &str = "settings-back-up-now";
pub const REPLACE_DATABASE_SELECTOR: &str = "settings-replace-database";
const BACKUP_NOTE_ID: &str = "settings-back-up-now-note";

const POINT_ROW_HEIGHT: Pixels = px(32.);
/// The list grows with its points up to this many rows, then scrolls.
const VISIBLE_POINTS: usize = 6;
const COLUMN_GAP: Pixels = px(8.);
const KIND_WIDTH: Pixels = px(36.);
const SIZE_WIDTH: Pixels = px(64.);
const ENCRYPTION_WIDTH: Pixels = px(92.);
const KEY_STATUS_WIDTH: Pixels = px(156.);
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

/// What can be done to a backup point, from its row and from its context menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PointAction {
    Restore,
    CheckWithPasskey,
}

impl PointAction {
    /// Every action, in the order rows and menus show them.
    const ALL: [PointAction; 2] = [PointAction::Restore, PointAction::CheckWithPasskey];

    fn label(self) -> &'static str {
        match self {
            PointAction::Restore => "Restore…",
            PointAction::CheckWithPasskey => "Check with its passkey…",
        }
    }

    fn icon(self) -> IconName {
        match self {
            PointAction::Restore => IconName::RotateCcw,
            PointAction::CheckWithPasskey => IconName::KeyRound,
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
            PointAction::CheckWithPasskey => matches!(
                point.key_status,
                KeyStatus::Archived(_) | KeyStatus::ArchivedUnknown
            ),
        }
    }

    fn event(self, point: &BackupPoint) -> SettingsEvent {
        match self {
            PointAction::Restore => SettingsEvent::Restore(point.clone()),
            PointAction::CheckWithPasskey => SettingsEvent::CheckWithPasskey(point.id.clone()),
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
    /// `None` until the backup points have been read.
    points: Option<Result<Vec<BackupPoint>, String>>,
    /// Why the last Back up now failed.
    failure: Option<String>,
    /// The selected row.
    cursor: Option<usize>,
    focus: FocusHandle,
    scroll: VirtualListScrollHandle,
    row_menu: Entity<RowMenu>,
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
            row_menu: cx.new(|_| RowMenu::default()),
        }
    }

    /// Whether a data operation runs, which Back up now has to wait for.
    pub(super) fn busy(&self) -> bool {
        self.operations.running().is_some()
    }

    /// The data operation that runs, if any.
    pub(super) fn running(&self) -> Option<DataOperation> {
        self.operations.running()
    }

    /// The context menu of the point rows, drawn once by the modal.
    pub(super) fn row_menu(&self) -> &Entity<RowMenu> {
        &self.row_menu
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

    /// The focus of the backup point list, which the arrow keys move through.
    pub fn backup_points_focus(&self) -> &FocusHandle {
        &self.backups.focus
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

    /// Opens the context menu of the point at `position` in the list at `at`, in window
    /// coordinates, with the point's actions. A point with none opens no menu.
    fn open_point_menu(
        &mut self,
        position: usize,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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
                    modal.update(cx, |_, cx| cx.emit(action.event(&point))).ok();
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
        // every row is `POINT_ROW_HEIGHT` tall from the top of the list's viewport.
        let viewport = self.backups.scroll.bounds();
        let top =
            viewport.top() + POINT_ROW_HEIGHT * position as f32 + self.backups.scroll.offset().y;
        Some((position, point(viewport.left(), top.max(viewport.top()))))
    }

    /// The backup point list: a status line until there are points, then a virtualized list
    /// that the arrow keys move through.
    pub(super) fn backup_point_list(&self, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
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
            .w_full()
            .map(|list| theme::focus_ring(list, false, cx))
            .focus(|style| theme::focus_ring(style, true, cx))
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

    fn backup_point_row(
        &self,
        position: usize,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let point = self.backups.listed().get(position)?;
        let selected = self.backups.cursor == Some(position);
        let selector = backup_point_selector(&point.id);
        let when = point.when_label();
        let key_status = point.key_status_label();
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
                .child(column(KEY_STATUS_WIDTH, key_status.into()))
                .child(self.point_action_buttons(point, cx))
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

    /// A button for each action `point` offers, at the end of its row. Every row keeps the room
    /// for all of them, so the columns line up.
    fn point_action_buttons(&self, point: &BackupPoint, cx: &mut Context<Self>) -> gpui::Div {
        let busy = self.backups.busy();
        let buttons = point_actions(point).map(|action| {
            let selector = action.selector(&point.id);
            let event = action.event(point);
            div()
                .debug_selector({
                    let selector = selector.clone();
                    move || selector
                })
                .child(
                    Button::new(SharedString::from(selector))
                        .ghost()
                        .size(ACTION_SIZE)
                        .p_0()
                        .child(Icon::new(action.icon()).with_size(ACTION_ICON_SIZE))
                        .accessibility_label(action.label())
                        .tooltip(action.label())
                        .disabled(busy)
                        .on_click(cx.listener(move |_, _, _, cx| cx.emit(event.clone()))),
                )
        });
        h_flex()
            .w(ACTION_SIZE * PointAction::ALL.len() as f32)
            .flex_shrink_0()
            .justify_end()
            .children(buttons)
    }
}
