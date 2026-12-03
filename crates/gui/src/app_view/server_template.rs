//! The Server template match in the window: the template-match probe after each new model the
//! backend probe reports, the docked banner or the switch it leads to, the banner's buttons, and
//! the dismissed templates Settings › Generation counts and forgets.

use adamantine_app::presets::PresetKind;
use adamantine_app::server_template::{
    self, MatchSchedule, Suggestion, TemplateDecision, TemplateSuggestion,
};
use adamantine_app::settings::SettingChange;
use adamantine_core::config::{Config, ServerTemplateMatch};
use adamantine_core::preset::InstructPreset;
use adamantine_core::text::error_chain;
use gpui::{Context, Task, Window};
use uuid::Uuid;

use super::backend::ModelStatus;
use super::global_presets::PendingEditor;
use super::library::LibraryStart;
use super::settings::SettingsWrite;
use super::worker::{WorkSlot, read_database};
use super::{AppView, feedback};
use crate::chat_view::TemplateBannerAction;
use crate::library::{Arrival, Kind};
use crate::tokio_bridge;

static TEMPLATE_WORK: WorkSlot<TemplateWork> = WorkSlot {
    running: |view| &mut view.server_template.work,
    busy: "Another change to the dismissed template suggestions is under way. Try again once \
           it ends.",
};

/// A change to the dismissed templates under way.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum TemplateWork {
    Dismiss,
    Forget,
}

/// When the template-match probe runs, what it fetched, the probe and the decision under way,
/// and the change to the dismissed templates under way.
#[derive(Default)]
pub(super) struct ServerTemplate {
    schedule: MatchSchedule,
    /// The template the loaded model reported, kept so a changed instruct default is decided on
    /// again without asking the server. `None` until it reports one.
    fetched: Option<String>,
    /// Replacing it drops what the replaced probe would still have shown.
    fetch: Option<Task<()>>,
    /// Replacing it drops what the replaced decision would still have shown.
    decision: Option<Task<()>>,
    work: Option<TemplateWork>,
}

/// Which outcomes of a template decision are acted on.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Outcomes {
    All,
    /// The banner is shown or cleared; a Switch changes nothing.
    BannerOnly,
}

/// Whether a decision made under `decided` still holds under `saved`: the instruct preset in use
/// and the match behaviour are the same.
fn same_choices(decided: &Config, saved: &Config) -> bool {
    decided.instruct_preset == saved.instruct_preset
        && decided.server_template_match == saved.server_template_match
}

/// The toast that announces a switch made under Always.
fn switched_message(name: &str) -> String {
    format!("Switched instruct preset to {name} to match the loaded model.")
}

/// The preset a suggestion offers to switch to.
fn suggested_preset(suggestion: &TemplateSuggestion) -> Option<Uuid> {
    match suggestion.suggestion {
        Suggestion::Confident { preset, .. } | Suggestion::BestGuess { preset, .. } => Some(preset),
        Suggestion::NoMatch => None,
    }
}

impl AppView {
    /// Whether a template match has started and not yet been applied.
    #[doc(hidden)]
    pub fn server_template_busy(&self) -> bool {
        self.server_template.fetch.is_some() || self.server_template.decision.is_some()
    }

    /// A new connection is probed: what the former server's template led to no longer applies,
    /// and the next model reported is matched whatever its name.
    pub(super) fn forget_server_template(&mut self, cx: &mut Context<Self>) {
        self.server_template.schedule.connection_changed();
        self.end_template_match(cx);
    }

    /// Forgets the template fetched, drops the probe and the decision under way, and takes the
    /// banner away.
    fn end_template_match(&mut self, cx: &mut Context<Self>) {
        let state = &mut self.server_template;
        state.fetched = None;
        state.fetch = None;
        state.decision = None;
        self.show_template_suggestion(None, cx);
    }

    /// The backend probe reported `model`: the template-match probe runs unless the template of
    /// that model was matched already.
    pub(super) fn server_model_reported(
        &mut self,
        model: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.server_template.schedule.model_reported(model) {
            self.match_server_template(window, cx);
        }
    }

    /// The instruct default changed: moving off the preset that matches the loaded model raises
    /// a banner, and a banner on screen may now offer the preset in use or name the wrong one, so
    /// the template already fetched is decided on again. A Switch it leads to is left alone, so
    /// under Always the instruct preset the user just chose is not overwritten.
    pub(super) fn instruct_default_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.decide_server_template(Outcomes::BannerOnly, window, cx);
    }

    /// The match behaviour changed from `previous`: under Never the match ends and its banner
    /// goes; leaving Never asks the server again once it has reported a model; between Ask and
    /// Always the template already fetched is decided on again, so Always switches at once.
    pub(super) fn template_match_mode_changed(
        &mut self,
        previous: ServerTemplateMatch,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.saved_config.server_template_match == ServerTemplateMatch::Never {
            self.end_template_match(cx);
        } else if previous == ServerTemplateMatch::Never {
            if matches!(self.backend.model, ModelStatus::Ready(_)) {
                self.match_server_template(window, cx);
            }
        } else {
            self.decide_server_template(Outcomes::All, window, cx);
        }
    }

    /// Asks the server for the loaded model's template on the tokio runtime, unless the
    /// settings say never, then decides what to make of it. What the former model's template led
    /// to is taken away first, so a model that reports no template, or a server that does not
    /// answer, leaves no banner.
    fn match_server_template(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.end_template_match(cx);
        let Some(client) = self.client.clone() else {
            return;
        };
        let mode = self.saved_config.server_template_match;
        let fetching =
            tokio_bridge::spawn(
                cx,
                async move { server_template::probe(&client, mode).await },
            );
        let task = cx.spawn_in(window, async move |this, cx| {
            let template = fetching.await.unwrap_or_else(|error| {
                tracing::error!(error = %error_chain(&error), "app_view.template_probe");
                None
            });
            this.update_in(cx, |view, window, cx| {
                view.server_template.fetch = None;
                view.server_template.fetched = template;
                view.decide_server_template(Outcomes::All, window, cx);
            })
            .ok();
        });
        self.server_template.fetch = Some(task);
    }

    /// Decides on the database what the template fetched means under the settings as saved now,
    /// then applies it. Without a template or an open database there is nothing to decide, and
    /// no banner. A decision whose settings changed while it was made is made again. `outcomes`
    /// says whether a Switch it leads to is applied.
    fn decide_server_template(
        &mut self,
        outcomes: Outcomes,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(template), Some(location)) = (
            self.server_template.fetched.clone(),
            self.database_location(),
        ) else {
            self.server_template.decision = None;
            self.show_template_suggestion(None, cx);
            return;
        };
        let decided = self.saved_config.clone();
        let config = decided.clone();
        let deciding = read_database(cx, location, move |db| {
            server_template::decide(db, &config, &template)
        });
        let task = cx.spawn_in(window, async move |this, cx| {
            let decision = deciding.await;
            this.update_in(cx, |view, window, cx| {
                view.server_template.decision = None;
                if same_choices(&decided, &view.saved_config) {
                    view.apply_template_decision(decision, outcomes, window, cx);
                } else {
                    view.decide_server_template(outcomes, window, cx);
                }
            })
            .ok();
        });
        self.server_template.decision = Some(task);
    }

    fn apply_template_decision(
        &mut self,
        decision: anyhow::Result<TemplateDecision>,
        outcomes: Outcomes,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match decision {
            Ok(TemplateDecision::Quiet) => self.show_template_suggestion(None, cx),
            Ok(TemplateDecision::Ask(suggestion)) => {
                self.show_template_suggestion(Some(suggestion), cx);
            }
            Ok(TemplateDecision::Switch { .. }) if outcomes == Outcomes::BannerOnly => {}
            Ok(TemplateDecision::Switch { preset, name }) => {
                self.show_template_suggestion(None, cx);
                let change = SettingChange::DefaultPreset(PresetKind::Instruct, preset);
                let switched =
                    move |_: &mut Self, written, window: &mut Window, cx: &mut Context<Self>| {
                        if written == SettingsWrite::Saved {
                            feedback::success(switched_message(&name), window, cx);
                        }
                    };
                self.apply_settings(vec![change], switched, window, cx);
            }
            Err(error) => {
                tracing::error!(error = %error_chain(error.as_ref()), "app_view.template_decide");
                self.show_template_suggestion(None, cx);
            }
        }
    }

    fn show_template_suggestion(
        &mut self,
        suggestion: Option<TemplateSuggestion>,
        cx: &mut Context<Self>,
    ) {
        self.chat
            .update(cx, |chat, cx| chat.show_template_suggestion(suggestion, cx));
    }

    /// Acts on a button of the Server template banner.
    pub(super) fn template_banner_action(
        &mut self,
        action: TemplateBannerAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(suggestion) = self.chat.read(cx).template_suggestion().cloned() else {
            return;
        };
        match action {
            TemplateBannerAction::Switch => {
                let Some(preset) = suggested_preset(&suggestion) else {
                    return;
                };
                self.show_template_suggestion(None, cx);
                let change = SettingChange::DefaultPreset(PresetKind::Instruct, preset);
                let refused =
                    move |view: &mut Self, written, _: &mut Window, cx: &mut Context<Self>| {
                        if written == SettingsWrite::Refused {
                            view.show_template_suggestion(Some(suggestion), cx);
                        }
                    };
                self.apply_settings(vec![change], refused, window, cx);
            }
            TemplateBannerAction::Compare => {
                let Some(preset) = suggested_preset(&suggestion) else {
                    return;
                };
                let pending = PendingEditor::new::<InstructPreset>(preset, Arrival::Outside);
                self.open_library_editing(LibraryStart::GlobalPreset(pending), window, cx);
            }
            TemplateBannerAction::OpenInstructPresets => {
                self.open_library(window, cx);
                if let Some(library) = self.library.clone() {
                    library.update(cx, |library, cx| {
                        library.switch_kind(Kind::InstructPreset, window, cx);
                    });
                }
            }
            TemplateBannerAction::Dismiss => self.dismiss_template(suggestion, window, cx),
        }
    }

    /// Remembers the template `suggestion` is about, then closes its banner.
    fn dismiss_template(
        &mut self,
        suggestion: TemplateSuggestion,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let dismissed = suggestion.clone();
        self.request_work(
            &TEMPLATE_WORK,
            TemplateWork::Dismiss,
            move |db| server_template::dismiss(db, &suggestion),
            move |view, outcome, window, cx| match outcome {
                Ok(()) => {
                    if view.chat.read(cx).template_suggestion() == Some(&dismissed) {
                        view.show_template_suggestion(None, cx);
                    }
                }
                Err(error) => {
                    tracing::error!(error = %error_chain(error.as_ref()), "app_view.template_dismiss");
                    feedback::failure(
                        "Could not dismiss the suggestion",
                        error_chain(error.as_ref()),
                        window,
                        cx,
                    );
                }
            },
            window,
            cx,
        );
    }

    /// Shows the open Settings how many templates are dismissed, read off the foreground.
    pub(super) fn read_dismissed_templates(&self, cx: &mut Context<Self>) {
        let (Some(modal), Some(location)) = (self.settings_modal.clone(), self.database_location())
        else {
            return;
        };
        let reading = read_database(cx, location, server_template::dismissed_count);
        let modal = modal.downgrade();
        cx.spawn(async move |_, cx| match reading.await {
            Ok(count) => {
                modal
                    .update(cx, |modal, cx| modal.show_dismissed_templates(count, cx))
                    .ok();
            }
            Err(error) => {
                tracing::error!(error = %error_chain(error.as_ref()), "app_view.dismissed_templates");
            }
        })
        .detach();
    }

    /// Forgets every dismissed template, shows Settings the count of none, and decides on the
    /// template already fetched again, so a suggestion dismissed for it comes back. Dismissals
    /// never stop a switch under Always, so a Switch that decision leads to is left alone: acting
    /// on it would overwrite an instruct default the user chose after the first switch.
    pub(super) fn forget_dismissed_templates(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.request_work(
            &TEMPLATE_WORK,
            TemplateWork::Forget,
            |db| server_template::forget_dismissals(db),
            |view, outcome, window, cx| match outcome {
                Ok(_) => {
                    if let Some(modal) = &view.settings_modal {
                        modal.update(cx, |modal, cx| modal.show_dismissed_templates(0, cx));
                    }
                    view.decide_server_template(Outcomes::BannerOnly, window, cx);
                }
                Err(error) => {
                    tracing::error!(error = %error_chain(error.as_ref()), "app_view.template_forget");
                    view.show_settings_error(error_chain(error.as_ref()), cx);
                }
            },
            window,
            cx,
        );
    }
}
