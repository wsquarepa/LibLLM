//! The confirmation of Restore…: a danger question naming the backup point and what restoring
//! it does, with a masked field for the passkey when the point's chain is archived.
//!
//! The form owns its input and reports a [`RestoreEvent`];
//! [`AppView`](crate::app_view::AppView) shows it in a dialog over Settings, checks the passkey,
//! runs the restore and tells the form how the passkey check went. Focus starts on Cancel, and
//! Enter activates nothing but the focused button, so the restore never starts by default. The
//! typed passkey leaves the field when it is taken, so the form never holds it while it is
//! checked.

use adamantine_app::backup_points::{BackupPoint, KeyStatus};
use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, InteractiveElement as _, IntoElement,
    ParentElement, Render, SharedString, Styled, Window, div,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputState};
use gpui_component::{Disableable as _, h_flex, v_flex};
use zeroize::Zeroizing;

use crate::feedback_line::{Tone, feedback_line, kept_line};
use crate::keyboard::CONFIRMATION_CONTEXT;
use crate::screens::{passkey_input, take_text};

pub const RESTORE_DIALOG_SELECTOR: &str = "restore-dialog";
pub const RESTORE_PASSKEY_SELECTOR: &str = "restore-passkey";
pub const RESTORE_ERROR_SELECTOR: &str = "restore-error";
pub const RESTORE_CONFIRM_SELECTOR: &str = "restore-confirm";
pub const RESTORE_CANCEL_SELECTOR: &str = "restore-cancel";

/// The title of the confirmation, as the dialog shows it.
pub const RESTORE_TITLE: &str = "Restore backup point";

const EMPTY_PROMPT: &str = "Enter the passkey this chain was made with.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RestoreEvent {
    Submit,
    Cancel,
}

pub struct RestoreDialog {
    /// The backup point to restore.
    point_id: String,
    consequence: SharedString,
    /// The field for the passkey of an archived chain; `None` for a point whose chain the
    /// current keys open.
    passkey: Option<Entity<InputState>>,
    cancel_focus: FocusHandle,
    error: Option<SharedString>,
    busy: bool,
}

impl EventEmitter<RestoreEvent> for RestoreDialog {}

/// What the confirmation says about restoring `point`.
fn consequence(point: &BackupPoint) -> String {
    format!(
        "Restore the backup point from {} ({}, {}, {})? Your current data is replaced, and kept \
         as a safety copy until the next restore.",
        point.when_label(),
        point.kind_label(),
        point.size_label(),
        point.key_status_label(),
    )
}

impl RestoreDialog {
    pub fn new(point: &BackupPoint, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let archived = matches!(
            point.key_status,
            KeyStatus::Archived(_) | KeyStatus::ArchivedUnknown
        );
        Self {
            point_id: point.id.clone(),
            consequence: consequence(point).into(),
            passkey: archived.then(|| passkey_input("Passkey", window, cx)),
            cancel_focus: cx.focus_handle().tab_stop(true),
            error: None,
            busy: false,
        }
    }

    pub fn point_id(&self) -> &str {
        &self.point_id
    }

    /// What the confirmation says, as it was asked.
    pub fn consequence(&self) -> &SharedString {
        &self.consequence
    }

    /// Whether the point's chain is archived, so Restore needs the passkey it was made with.
    pub fn needs_passkey(&self) -> bool {
        self.passkey.is_some()
    }

    /// Whether the passkey is being checked.
    pub fn is_busy(&self) -> bool {
        self.busy
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn is_masked(&self, cx: &App) -> bool {
        self.passkey
            .as_ref()
            .is_some_and(|passkey| passkey.read(cx).presentation().is_masked())
    }

    /// Where the focus starts: Cancel.
    pub fn cancel_focus(&self) -> &FocusHandle {
        &self.cancel_focus
    }

    /// Hands over the typed passkey of an archived chain, clears the field and enters the busy
    /// state. An empty field is refused in the form and gives `None`, and so does a point that
    /// asks for no passkey.
    pub fn take_passkey(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Zeroizing<String>> {
        let passkey = self.passkey.clone()?;
        if passkey.read(cx).text().len() == 0 {
            self.error = Some(EMPTY_PROMPT.into());
            cx.notify();
            return None;
        }
        self.busy = true;
        self.error = None;
        cx.notify();
        Some(take_text(&passkey, window, cx))
    }

    /// Leaves the busy state and shows why the restore did not start, with the focus in the
    /// passkey field when there is one.
    pub fn fail(
        &mut self,
        message: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.busy = false;
        self.error = Some(message.into());
        if let Some(passkey) = &self.passkey {
            passkey.update(cx, |state, cx| state.focus(window, cx));
        }
        cx.notify();
    }

    fn passkey_field(&self) -> Option<impl IntoElement + use<>> {
        let passkey = self.passkey.as_ref()?;
        Some(
            v_flex()
                .gap_1()
                .child(
                    "The passkey this chain was made with. It is used for this restore only \
                        and is not kept.",
                )
                .child(
                    div()
                        .debug_selector(|| RESTORE_PASSKEY_SELECTOR.to_owned())
                        .child(
                            Input::new(passkey)
                                .disabled(self.busy)
                                .aria_label("Passkey of the chain"),
                        ),
                ),
        )
    }
}

impl Render for RestoreDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let error = kept_line(self.error.clone().map(|message| {
            feedback_line(
                format!("{RESTORE_ERROR_SELECTOR}-line"),
                "Restore",
                message,
                Tone::Failed,
                cx,
            )
        }))
        .debug_selector(|| RESTORE_ERROR_SELECTOR.to_owned());
        v_flex()
            .debug_selector(|| RESTORE_DIALOG_SELECTOR.to_owned())
            .key_context(CONFIRMATION_CONTEXT)
            .gap_3()
            .child(self.consequence.clone())
            .children(self.passkey_field())
            .child(error)
            .child(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .child(
                        div()
                            .debug_selector(|| RESTORE_CANCEL_SELECTOR.to_owned())
                            .child(
                                Button::new(RESTORE_CANCEL_SELECTOR)
                                    .label("Cancel")
                                    .track_focus(&self.cancel_focus)
                                    .disabled(self.busy)
                                    .on_click(cx.listener(|_, _, _, cx| {
                                        cx.emit(RestoreEvent::Cancel);
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .debug_selector(|| RESTORE_CONFIRM_SELECTOR.to_owned())
                            .child(
                                Button::new(RESTORE_CONFIRM_SELECTOR)
                                    .danger()
                                    .label("Restore")
                                    .loading(self.busy)
                                    .disabled(self.busy)
                                    .on_click(cx.listener(|dialog, _, _, cx| {
                                        if !dialog.busy {
                                            cx.emit(RestoreEvent::Submit);
                                        }
                                    })),
                            ),
                    ),
            )
    }
}
