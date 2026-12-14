use std::path::{Path, PathBuf};
use std::rc::Rc;

use adamantine_app::macro_migration::MacroMigrationReport;
use adamantine_app::unimported_regex::UnimportedRegexRules;
use adamantine_core::preset::RejectedPresetFile;
use adamantine_core::regex_rules::RegexRule;
use adamantine_core::text::error_chain;
use gpui::{
    Anchor, AnyWindowHandle, App, ClipboardItem, Context, Global, InteractiveElement as _,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, WeakEntity,
    Window, div, px,
};
use gpui_component::button::Button;
use gpui_component::notification::{Notification, NotificationType as Level};
use gpui_component::{Theme, WindowExt as _};

use super::AppView;
use crate::edit_group::Next;
use crate::settings_modal::Section;
use crate::theme::{Fallback, FallbackCause, InvalidTheme};

pub const FEEDBACK_DETAILS_SELECTOR: &str = "feedback-details";
pub const FEEDBACK_REVEAL_SELECTOR: &str = "feedback-reveal";
pub const FEEDBACK_REPORT_SELECTOR: &str = "feedback-report";
pub const FEEDBACK_REPORT_COPY_SELECTOR: &str = "feedback-report-copy";
pub const REMEMBERED_DEVICE_SETTINGS_SELECTOR: &str = "remembered-device-settings";
pub const BACKUP_INDEX_SETTINGS_SELECTOR: &str = "backup-index-settings";
pub const REGEX_RULES_SKIPPED_SELECTOR: &str = "regex-rules-skipped";
pub const MACROS_MIGRATED_SELECTOR: &str = "macros-migrated";

const BACKUP_INDEX_UNAVAILABLE: &str = "Backups are paused: an interrupted passkey change left the \
     backup index unable to open. Data & security has the steps to fix it.";

#[doc(hidden)]
#[derive(Debug, PartialEq, Eq)]
pub enum FeedbackText {
    Toast(SharedString),
    Report {
        title: &'static str,
        body: SharedString,
    },
    Question {
        title: &'static str,
        body: SharedString,
    },
}

struct FeedbackTextObserver(Box<dyn Fn(FeedbackText)>);

impl Global for FeedbackTextObserver {}

/// Lets headless tests inspect the text passed to the toolkit's feedback controls.
#[doc(hidden)]
pub fn observe_feedback_text(cx: &mut App, observer: impl Fn(FeedbackText) + 'static) {
    cx.set_global(FeedbackTextObserver(Box::new(observer)));
}

struct PathRevealObserver(Box<dyn Fn(&Path)>);

impl Global for PathRevealObserver {}

/// Lets headless tests see which paths Show in folder reveals, in place of the platform's file
/// manager, which a headless platform cannot open.
#[doc(hidden)]
pub fn observe_path_reveals(cx: &mut App, observer: impl Fn(&Path) + 'static) {
    cx.set_global(PathRevealObserver(Box::new(observer)));
}

pub(super) fn reveal(path: &Path, cx: &App) {
    match cx.try_global::<PathRevealObserver>() {
        Some(observer) => (observer.0)(path),
        None => cx.reveal_path(path),
    }
}

fn observe(cx: &App, text: impl FnOnce() -> FeedbackText) {
    if let Some(observer) = cx.try_global::<FeedbackTextObserver>() {
        (observer.0)(text());
    }
}

/// Records a question asked in a modal, for the same observer as the other feedback.
pub(crate) fn asked(cx: &App, title: &'static str, body: &SharedString) {
    observe(cx, || FeedbackText::Question {
        title,
        body: body.clone(),
    });
}

/// Records why the work a question started failed, as the question's dialog shows it.
pub(crate) fn asked_and_failed(cx: &App, title: &'static str, body: &SharedString) {
    observe(cx, || FeedbackText::Report {
        title,
        body: body.clone(),
    });
}

pub(crate) fn configure(cx: &mut App) {
    let settings = &mut Theme::global_mut(cx).notification;
    settings.placement = Anchor::TopRight;
    settings.width = px(360.);
}

pub(super) const THEMES_NOT_LOADED: &str = "themes-not-loaded";
pub(super) const THEME_FALLBACK: &str = "theme-fallback";
const WAIT_FOR_THE_SCREEN: &str = "wait-for-the-screen";
const BACKUP_INDEX_UNAVAILABLE_NAME: &str = "backup-index-unavailable";

type Click = Rc<dyn Fn(&mut Window, &mut App)>;

/// The one button of a toast.
struct ToastAction {
    selector: &'static str,
    label: &'static str,
    on_click: Click,
}

impl ToastAction {
    fn details(title: &'static str, report: SharedString) -> Self {
        Self {
            selector: FEEDBACK_DETAILS_SELECTOR,
            label: "Details",
            on_click: Rc::new(move |window, cx| show_report(title, report.clone(), window, cx)),
        }
    }

    fn show_in_folder(path: PathBuf) -> Self {
        Self {
            selector: FEEDBACK_REVEAL_SELECTOR,
            label: "Show in folder",
            on_click: Rc::new(move |_, cx| reveal(&path, cx)),
        }
    }

    /// Runs `act` on `view` once the unsaved-changes guard has asked about a change in Edit
    /// group…. `act` opens a modal, so while none can open the button says what to wait for
    /// instead.
    fn opens(
        view: WeakEntity<AppView>,
        selector: &'static str,
        label: &'static str,
        act: impl Fn(&mut AppView, &mut Window, &mut Context<AppView>) + 'static,
    ) -> Self {
        let act: Next = Rc::new(act);
        Self {
            selector,
            label,
            on_click: Rc::new(move |window, cx| {
                view.update(cx, |view, cx| {
                    if view.holds_screen(cx) {
                        Toast::new(
                            Level::Info,
                            "Wait for the work on screen to finish, then try again.",
                        )
                        .id(WAIT_FOR_THE_SCREEN)
                        .show(window, cx);
                    } else {
                        view.after_edit_group(act.clone(), window, cx);
                    }
                })
                .ok();
            }),
        }
    }

    fn opens_themes(view: WeakEntity<AppView>, selector: &'static str) -> Self {
        Self::opens(view, selector, "Open Themes", AppView::open_themes)
    }

    fn opens_data_security(view: WeakEntity<AppView>, selector: &'static str) -> Self {
        Self::opens(view, selector, "Open Settings", |view, window, cx| {
            view.open_settings(Section::DataSecurity, window, cx);
        })
    }

    fn button(&self) -> Button {
        let (selector, on_click) = (self.selector, self.on_click.clone());
        Button::new(selector)
            .debug_selector(move || selector.to_owned())
            .label(self.label)
            .on_click(move |_, window, cx| on_click(window, cx))
    }
}

/// A toast as plain data, which [`Toast::show`] raises. Its `level` picks the icon, `heading`
/// goes above `message`, and a toast with an `id` replaces the one of that name already shown.
/// A toast with an action stays until dismissed, as does a sticky one; any other disappears by
/// itself.
pub(crate) struct Toast {
    level: Level,
    heading: Option<&'static str>,
    message: SharedString,
    sticky: bool,
    id: Option<&'static str>,
    action: Option<ToastAction>,
}

impl Toast {
    fn new(level: Level, message: impl Into<SharedString>) -> Self {
        Self {
            level,
            heading: None,
            message: message.into(),
            sticky: false,
            id: None,
            action: None,
        }
    }

    fn heading(self, heading: &'static str) -> Self {
        Self {
            heading: Some(heading),
            ..self
        }
    }

    fn sticky(self) -> Self {
        Self {
            sticky: true,
            ..self
        }
    }

    fn id(self, id: &'static str) -> Self {
        Self {
            id: Some(id),
            ..self
        }
    }

    fn action(self, action: ToastAction) -> Self {
        Self {
            action: Some(action),
            ..self
        }
    }

    /// Raises the toast in `window`, top right, above the ones shown before it.
    pub(crate) fn show(self, window: &mut Window, cx: &mut App) {
        observe(cx, || FeedbackText::Toast(self.message.clone()));
        let mut notification = Notification::new()
            .message(self.message)
            .with_type(self.level)
            .autohide(!self.sticky);
        if let Some(heading) = self.heading {
            notification = notification.title(heading);
        }
        if let Some(id) = self.id {
            notification = notification.id1::<Self>(id);
        }
        if let Some(action) = self.action {
            notification = notification.action(move |_, _, _| action.button());
        }
        window.push_notification(notification, cx);
    }

    /// Withdraws the toast of the name `id` from `window`, if it is shown.
    pub(super) fn withdraw(id: &'static str, window: &mut Window, cx: &mut App) {
        window.remove_notification1::<Self>(id, cx);
    }

    /// A toast of `level` named `title` whose Details shows `report`.
    pub(super) fn reported(
        level: Level,
        title: &'static str,
        report: impl Into<SharedString>,
    ) -> Self {
        Self::new(level, title).action(ToastAction::details(title, report.into()))
    }

    /// A finished file output: `message`, which names the full `path`, and Show in folder.
    /// `level` is [`Level::Warning`] when the message says what is wrong with the written file.
    pub(super) fn file_written(
        level: Level,
        message: impl Into<SharedString>,
        path: PathBuf,
    ) -> Self {
        Self::new(level, message).action(ToastAction::show_in_folder(path))
    }
}

pub(super) fn success(message: impl Into<SharedString>, window: &mut Window, cx: &mut App) {
    Toast::new(Level::Success, message).show(window, cx);
}

pub(crate) fn failure(
    title: &'static str,
    report: impl Into<SharedString>,
    window: &mut Window,
    cx: &mut App,
) {
    Toast::reported(Level::Error, title, report).show(window, cx);
}

/// The toast action that reveals `path` in the platform's file manager.
pub(crate) fn show_in_folder_button(path: &Path) -> Button {
    ToastAction::show_in_folder(path.to_path_buf()).button()
}

/// A renamed theme whose old file at `path` could not be removed still holds the theme under its
/// old name, so it stays in the folder as a theme of its own.
pub(super) fn theme_file_left_over(path: PathBuf) -> Toast {
    Toast::new(
        Level::Warning,
        format!(
            "The theme was renamed, but its old file {} could not be removed and stays as a theme \
             of its own",
            path.display()
        ),
    )
    .sticky()
    .action(ToastAction::show_in_folder(path))
}

/// The toast for a commit that `ended` after the Library closed: what it did, as an error when a
/// row failed or the commit was aborted, such as by a failed guarding backup. Its Details runs
/// `details` to show the result again.
pub(super) fn import_ended(
    ended: Result<String, String>,
    details: impl Fn(&mut AppView, &mut Window, &mut Context<AppView>) + 'static,
    view: WeakEntity<AppView>,
) -> Toast {
    let (level, message) = match ended {
        Ok(message) => (Level::Success, message),
        Err(message) => (Level::Error, message),
    };
    Toast::new(level, message).action(ToastAction::opens(
        view,
        FEEDBACK_DETAILS_SELECTOR,
        "Details",
        details,
    ))
}

/// One failure toast that names every preset file the import left on disk, and why.
pub(super) fn presets_not_imported(rejected: &[RejectedPresetFile]) -> Toast {
    const TITLE: &str = "Preset files were not imported";
    let files: Vec<String> = rejected
        .iter()
        .map(|file| format!("{}: {}", file.path.display(), error_chain(&file.reason)))
        .collect();
    let report: SharedString = format!("These files stay on disk.\n{}", files.join("\n")).into();
    Toast::new(Level::Error, report.clone())
        .heading(TITLE)
        .action(ToastAction::details(TITLE, report))
}

/// One sticky failure toast that names every `[[regex]]` entry removed from `config.toml` without
/// being imported, with what it takes to add it again. When their text was saved to a file, the
/// toast names it and offers Show in folder; when it could not be, the entries stay in
/// `config.toml` and the toast says why.
pub(super) fn regex_rules_not_imported(report: &UnimportedRegexRules) -> Toast {
    let listing = |rules: &[RegexRule]| {
        rules
            .iter()
            .map(|rule| format!("{}: {:?} → {:?}", rule.name, rule.pattern, rule.replacement))
            .collect::<Vec<_>>()
            .join("\n")
    };
    match report {
        UnimportedRegexRules::Saved { rules, file } => Toast::new(
            Level::Error,
            format!(
                "Regex rules live in the database now, so these [[regex]] entries were removed \
                 from config.toml without being imported. Their original text is saved in {}. \
                 Add them again in Library › Regex rules.\n{}",
                file.display(),
                listing(rules)
            ),
        )
        .heading("Regex rules were removed from config.toml")
        .sticky()
        .action(ToastAction::show_in_folder(file.clone())),
        UnimportedRegexRules::Kept { rules, error } => Toast::new(
            Level::Error,
            format!(
                "Regex rules live in the database now, so these [[regex]] entries in config.toml \
                 are not applied, and they stay there because their text could not be saved \
                 first: {}\n{}",
                error_chain(error),
                listing(rules)
            ),
        )
        .heading("Regex rules could not be saved")
        .sticky(),
    }
}

/// One sticky toast that names every `[macros]` entry the import renamed and every entry removed
/// from `config.toml` without being imported, with an action that opens Library › Macros.
pub(super) fn macros_migrated(report: &MacroMigrationReport, view: WeakEntity<AppView>) -> Toast {
    Toast::new(Level::Warning, report.lines().join("\n"))
        .heading("Macros were renamed or not imported")
        .sticky()
        .action(ToastAction::opens(
            view,
            MACROS_MIGRATED_SELECTOR,
            "Open Macros",
            AppView::open_macros,
        ))
}

/// The toast for `count` enabled regex rules whose patterns do not compile and so are skipped,
/// with an action that opens Library › Regex rules where they carry the Invalid marker
/// (ADR-0012).
pub(super) fn regex_rules_skipped(count: usize, view: WeakEntity<AppView>) -> Toast {
    let noun = if count == 1 { "rule" } else { "rules" };
    Toast::new(Level::Warning, format!("{count} regex {noun} skipped")).action(ToastAction::opens(
        view,
        REGEX_RULES_SKIPPED_SELECTOR,
        "Open Regex rules",
        AppView::open_regex_rules,
    ))
}

/// The sticky toast for the `invalid` files of the themes folder; raise it only when there is at
/// least one (ADR-0012).
pub(super) fn themes_not_loaded(invalid: &[Rc<InvalidTheme>], view: WeakEntity<AppView>) -> Toast {
    let count = invalid.len();
    let noun = if count == 1 { "theme" } else { "themes" };
    Toast::new(
        Level::Warning,
        format!("{count} {noun} could not be loaded"),
    )
    .sticky()
    .id(THEMES_NOT_LOADED)
    .action(ToastAction::opens_themes(
        view,
        "themes-not-loaded-open-themes",
    ))
}

/// The sticky toast for a configured theme that is missing or invalid, naming it and the
/// built-in shown instead (ADR-0012).
pub(super) fn theme_fallback(fallback: &Fallback, view: WeakEntity<AppView>) -> Toast {
    let Fallback {
        configured,
        built_in,
        cause,
    } = fallback;
    let reason = match cause {
        FallbackCause::Missing => "is missing",
        FallbackCause::Invalid => "could not be loaded",
    };
    Toast::new(
        Level::Warning,
        format!("The theme \"{configured}\" {reason}, so {built_in} is shown"),
    )
    .sticky()
    .id(THEME_FALLBACK)
    .action(ToastAction::opens_themes(
        view,
        "theme-fallback-open-themes",
    ))
}

/// Shows `report` in a dialog under the heading `title`, with a button that copies it.
pub(crate) fn show_report(
    title: &'static str,
    report: SharedString,
    window: &mut Window,
    cx: &mut App,
) {
    observe(cx, || FeedbackText::Report {
        title,
        body: report.clone(),
    });
    window.open_dialog(cx, move |dialog, _, _| {
        let copied = report.to_string();
        let copy = Button::new(FEEDBACK_REPORT_COPY_SELECTOR)
            .label("Copy")
            .on_click(move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
            });
        dialog
            .title(title)
            .child(
                div()
                    .id(FEEDBACK_REPORT_SELECTOR)
                    .debug_selector(|| FEEDBACK_REPORT_SELECTOR.to_owned())
                    .max_h(px(320.))
                    .overflow_y_scroll()
                    .child(report.clone()),
            )
            .child(
                div()
                    .self_end()
                    .mt_2()
                    .debug_selector(|| FEEDBACK_REPORT_COPY_SELECTOR.to_owned())
                    .child(copy),
            )
    });
}

pub(super) fn remembered_device_problem(message: String, view: WeakEntity<AppView>) -> Toast {
    Toast::new(Level::Warning, message).action(ToastAction::opens_data_security(
        view,
        REMEMBERED_DEVICE_SETTINGS_SELECTOR,
    ))
}

/// The toast for a backup index that cannot open, leading to the steps that fix it.
fn backup_index_unavailable(view: WeakEntity<AppView>) -> Toast {
    Toast::new(Level::Warning, BACKUP_INDEX_UNAVAILABLE)
        .id(BACKUP_INDEX_UNAVAILABLE_NAME)
        .action(ToastAction::opens_data_security(
            view,
            BACKUP_INDEX_SETTINGS_SELECTOR,
        ))
}

/// Raises the toast of [`backup_index_unavailable`] in `window` once the update of `view` that
/// asks has ended, as [`withdraw_backup_index_unavailable`] withdraws it.
pub(super) fn raise_backup_index_unavailable(
    window: AnyWindowHandle,
    view: WeakEntity<AppView>,
    cx: &mut App,
) {
    cx.defer(move |cx| {
        window
            .update(cx, |_, window, cx| {
                backup_index_unavailable(view).show(window, cx)
            })
            .ok();
    });
}

/// Withdraws the toast of [`backup_index_unavailable`] from `window`, if it is shown. The view
/// asking holds `window` while it updates, so the toast goes once that update ends; a window
/// closed by then has no toast left to withdraw.
pub(super) fn withdraw_backup_index_unavailable(window: AnyWindowHandle, cx: &mut App) {
    cx.defer(move |cx| {
        window
            .update(cx, |_, window, cx| {
                Toast::withdraw(BACKUP_INDEX_UNAVAILABLE_NAME, window, cx);
            })
            .ok();
    });
}

#[cfg(test)]
mod tests {
    use adamantine_app::unimported_regex::SaveRegexRulesError;
    use adamantine_core::preset::PresetFileError;

    use super::*;

    /// `level, heading, whether it stays without an action, its name, its action`.
    fn shape(toast: &Toast) -> String {
        let action = toast.action.as_ref().map_or("none".to_owned(), |action| {
            format!("{}, {}", action.selector, action.label)
        });
        format!(
            "{:?}, {:?}, {}, {:?}, {action}",
            toast.level, toast.heading, toast.sticky, toast.id
        )
    }

    /// Pins each toast's level, heading, stickiness, name and action, which no rendered test
    /// can read back from the toolkit's notification.
    #[test]
    fn every_toast_keeps_its_level_heading_stickiness_name_and_action() {
        let view = WeakEntity::<AppView>::new_invalid();
        let fallback = Fallback {
            configured: "Dusk".into(),
            built_in: "Light".into(),
            cause: FallbackCause::Missing,
        };
        let rejected = RejectedPresetFile {
            path: "a.json".into(),
            reason: PresetFileError::NameNotUtf8,
        };
        let saved = UnimportedRegexRules::Saved {
            rules: Vec::new(),
            file: "rules.toml".into(),
        };
        let kept = UnimportedRegexRules::Kept {
            rules: Vec::new(),
            error: SaveRegexRulesError {
                directory: "d".into(),
                source: std::io::Error::other("full"),
            },
        };
        let macros = MacroMigrationReport {
            renamed: Vec::new(),
            unheld: Vec::new(),
        };
        let cases = [
            (
                Toast::new(Level::Success, "Done"),
                "Success, None, false, None, none",
            ),
            (
                Toast::reported(Level::Error, "Failed", "why"),
                "Error, None, false, None, feedback-details, Details",
            ),
            (
                Toast::reported(Level::Success, "Done", "report"),
                "Success, None, false, None, feedback-details, Details",
            ),
            (
                Toast::file_written(Level::Warning, "Exported", "a".into()),
                "Warning, None, false, None, feedback-reveal, Show in folder",
            ),
            (
                theme_file_left_over("a".into()),
                "Warning, None, true, None, feedback-reveal, Show in folder",
            ),
            (
                import_ended(Ok("ok".into()), |_, _, _| {}, view.clone()),
                "Success, None, false, None, feedback-details, Details",
            ),
            (
                import_ended(Err("no".into()), |_, _, _| {}, view.clone()),
                "Error, None, false, None, feedback-details, Details",
            ),
            (
                presets_not_imported(&[rejected]),
                "Error, Some(\"Preset files were not imported\"), false, None, \
                 feedback-details, Details",
            ),
            (
                regex_rules_not_imported(&saved),
                "Error, Some(\"Regex rules were removed from config.toml\"), true, None, feedback-reveal, Show in folder",
            ),
            (
                regex_rules_not_imported(&kept),
                "Error, Some(\"Regex rules could not be saved\"), true, None, none",
            ),
            (
                macros_migrated(&macros, view.clone()),
                "Warning, Some(\"Macros were renamed or not imported\"), true, None, \
                 macros-migrated, Open Macros",
            ),
            (
                regex_rules_skipped(2, view.clone()),
                "Warning, None, false, None, regex-rules-skipped, Open Regex rules",
            ),
            (
                themes_not_loaded(&[], view.clone()),
                "Warning, None, true, Some(\"themes-not-loaded\"), themes-not-loaded-open-themes, Open Themes",
            ),
            (
                theme_fallback(&fallback, view.clone()),
                "Warning, None, true, Some(\"theme-fallback\"), theme-fallback-open-themes, Open Themes",
            ),
            (
                remembered_device_problem("m".into(), view.clone()),
                "Warning, None, false, None, \
                 remembered-device-settings, Open Settings",
            ),
            (
                backup_index_unavailable(view),
                "Warning, None, false, Some(\"backup-index-unavailable\"), backup-index-settings, Open Settings",
            ),
        ];
        for (toast, expected) in cases {
            assert_eq!(shape(&toast), expected, "{}", toast.message);
        }
    }
}
