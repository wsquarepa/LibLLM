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
use gpui_component::notification::{Notification, NotificationType};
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

pub(super) fn success(message: impl Into<SharedString>, window: &mut Window, cx: &mut App) {
    let message = message.into();
    observe(cx, || FeedbackText::Toast(message.clone()));
    window.push_notification(Notification::success(message), cx);
}

pub(crate) fn failure(
    title: &'static str,
    report: impl Into<SharedString>,
    window: &mut Window,
    cx: &mut App,
) {
    observe(cx, || FeedbackText::Toast(title.into()));
    push_with_details(Notification::error(title), title, report.into(), window, cx);
}

/// The toast for a finished file output: `message`, which names the full `path`, and Show in
/// folder, which reveals the file in the platform's file manager. `level` is
/// [`NotificationType::Warning`] when the message says what is wrong with the written file.
pub(super) fn file_written(
    level: NotificationType,
    message: impl Into<SharedString>,
    path: PathBuf,
    window: &mut Window,
    cx: &mut App,
) {
    let message = message.into();
    observe(cx, || FeedbackText::Toast(message.clone()));
    let notification = Notification::new()
        .message(message)
        .with_type(level)
        .action(move |_, _, _| show_in_folder_button(&path));
    window.push_notification(notification, cx);
}

/// The toast action that reveals `path` in the platform's file manager.
pub(crate) fn show_in_folder_button(path: &Path) -> Button {
    let path = path.to_path_buf();
    Button::new(FEEDBACK_REVEAL_SELECTOR)
        .debug_selector(|| FEEDBACK_REVEAL_SELECTOR.to_owned())
        .label("Show in folder")
        .on_click(move |_, _, cx| reveal(&path, cx))
}

/// The sticky warning for a renamed theme whose old file at `path` could not be removed: the
/// file still holds the theme under its old name, so it stays in the folder as a theme of its
/// own. Show in folder reveals it.
pub(super) fn theme_file_left_over(path: PathBuf, window: &mut Window, cx: &mut App) {
    let message = SharedString::from(format!(
        "The theme was renamed, but its old file {} could not be removed and stays as a theme \
         of its own",
        path.display()
    ));
    observe(cx, || FeedbackText::Toast(message.clone()));
    let notification = Notification::warning(message)
        .autohide(false)
        .action(move |_, _, _| show_in_folder_button(&path));
    window.push_notification(notification, cx);
}

/// A success toast that also carries Details, for an outcome whose report is worth reading.
pub(super) fn success_with_details(
    title: &'static str,
    report: impl Into<SharedString>,
    window: &mut Window,
    cx: &mut App,
) {
    observe(cx, || FeedbackText::Toast(title.into()));
    push_with_details(
        Notification::success(title),
        title,
        report.into(),
        window,
        cx,
    );
}

/// The toast for a commit that finished after the Library closed: "Imported N of M", with
/// Details, which runs `details` to show the result again. It stays while any row failed.
pub(super) fn import_finished(
    imported: usize,
    total: usize,
    details: impl Fn(&mut AppView, &mut Window, &mut Context<AppView>) + 'static,
    window: &mut Window,
    cx: &mut Context<AppView>,
) {
    let message: SharedString = format!("Imported {imported} of {total}").into();
    observe(cx, || FeedbackText::Toast(message.clone()));
    let notification = if imported == total {
        Notification::success(message)
    } else {
        Notification::error(message)
    };
    push_with_import_details(notification, details, window, cx);
}

/// The toast for a commit that was aborted after the Library closed, such as by a failed
/// guarding backup: it says why, and its Details runs `details` to show the result again.
pub(super) fn import_aborted(
    reason: SharedString,
    details: impl Fn(&mut AppView, &mut Window, &mut Context<AppView>) + 'static,
    window: &mut Window,
    cx: &mut Context<AppView>,
) {
    observe(cx, || FeedbackText::Toast(reason.clone()));
    push_with_import_details(Notification::error(reason), details, window, cx);
}

/// Shows `notification` with a Details button, which runs `details`.
fn push_with_import_details(
    notification: Notification,
    details: impl Fn(&mut AppView, &mut Window, &mut Context<AppView>) + 'static,
    window: &mut Window,
    cx: &mut Context<AppView>,
) {
    let notification = with_view_action(
        notification,
        FEEDBACK_DETAILS_SELECTOR,
        "Details",
        details,
        cx,
    );
    window.push_notification(notification, cx);
}

/// One sticky failure toast that names every preset file the import left on disk, and why.
pub(super) fn presets_not_imported(
    rejected: &[RejectedPresetFile],
    window: &mut Window,
    cx: &mut App,
) {
    const TITLE: &str = "Preset files were not imported";
    let files: Vec<String> = rejected
        .iter()
        .map(|file| format!("{}: {}", file.path.display(), error_chain(&file.reason)))
        .collect();
    let report: SharedString = format!("These files stay on disk.\n{}", files.join("\n")).into();
    observe(cx, || FeedbackText::Toast(report.clone()));
    let notification = Notification::error(report.clone()).title(TITLE);
    push_with_details(notification, TITLE, report, window, cx);
}

/// One sticky failure toast that names every `[[regex]]` entry removed from `config.toml` without
/// being imported, with what it takes to add it again. When their text was saved to a file, the
/// toast names it and offers Show in folder; when it could not be, the entries stay in
/// `config.toml` and the toast says why.
pub(super) fn regex_rules_not_imported(
    report: &UnimportedRegexRules,
    window: &mut Window,
    cx: &mut App,
) {
    const TITLE: &str = "Regex rules were removed from config.toml";
    const KEPT_TITLE: &str = "Regex rules could not be saved";
    let listing = |rules: &[RegexRule]| {
        rules
            .iter()
            .map(|rule| format!("{}: {:?} → {:?}", rule.name, rule.pattern, rule.replacement))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let (title, message, saved_file) = match report {
        UnimportedRegexRules::Saved { rules, file } => (
            TITLE,
            format!(
                "Regex rules live in the database now, so these [[regex]] entries were removed \
                 from config.toml without being imported. Their original text is saved in {}. \
                 Add them again in Library › Regex rules.\n{}",
                file.display(),
                listing(rules)
            ),
            Some(file.clone()),
        ),
        UnimportedRegexRules::Kept { rules, error } => (
            KEPT_TITLE,
            format!(
                "Regex rules live in the database now, so these [[regex]] entries in config.toml \
                 are not applied, and they stay there because their text could not be saved \
                 first: {}\n{}",
                error_chain(error),
                listing(rules)
            ),
            None,
        ),
    };
    let message: SharedString = message.into();
    observe(cx, || FeedbackText::Toast(message.clone()));
    let notification = Notification::error(message).title(title).autohide(false);
    let notification = match saved_file {
        Some(file) => notification.action(move |_, _, _| show_in_folder_button(&file)),
        None => notification,
    };
    window.push_notification(notification, cx);
}

/// One sticky toast that names every `[macros]` entry the import renamed and every entry removed
/// from `config.toml` without being imported, with an action that opens Library › Macros.
pub(super) fn macros_migrated(
    report: &MacroMigrationReport,
    window: &mut Window,
    cx: &mut Context<AppView>,
) {
    const TITLE: &str = "Macros were renamed or not imported";
    let message = SharedString::from(report.lines().join("\n"));
    observe(cx, || FeedbackText::Toast(message.clone()));
    let notification = with_view_action(
        Notification::warning(message).title(TITLE).autohide(false),
        MACROS_MIGRATED_SELECTOR,
        "Open Macros",
        AppView::open_macros,
        cx,
    );
    window.push_notification(notification, cx);
}

/// The sticky toast for `count` enabled regex rules whose patterns do not compile and so are
/// skipped, with an action that opens Library › Regex rules where they carry the Invalid
/// marker (ADR-0012).
pub(super) fn regex_rules_skipped(count: usize, window: &mut Window, cx: &mut Context<AppView>) {
    let noun = if count == 1 { "rule" } else { "rules" };
    let message = SharedString::from(format!("{count} regex {noun} skipped"));
    observe(cx, || FeedbackText::Toast(message.clone()));
    let notification = with_view_action(
        Notification::warning(message),
        REGEX_RULES_SKIPPED_SELECTOR,
        "Open Regex rules",
        AppView::open_regex_rules,
        cx,
    );
    window.push_notification(notification, cx);
}

/// Names the toast of [`themes_not_loaded`], so raising it again replaces it.
struct ThemesNotLoadedToast;

/// The sticky toast for the `invalid` files of the themes folder; raise it only when there is at
/// least one (ADR-0012).
pub(super) fn themes_not_loaded(
    invalid: &[Rc<InvalidTheme>],
    window: &mut Window,
    cx: &mut Context<AppView>,
) {
    let count = invalid.len();
    let noun = if count == 1 { "theme" } else { "themes" };
    let message = SharedString::from(format!("{count} {noun} could not be loaded"));
    observe(cx, || FeedbackText::Toast(message.clone()));
    let notification = Notification::warning(message)
        .id::<ThemesNotLoadedToast>()
        .autohide(false);
    let notification = opens_themes(notification, "themes-not-loaded-open-themes", cx);
    window.push_notification(notification, cx);
}

pub(super) fn withdraw_themes_not_loaded(window: &mut Window, cx: &mut App) {
    window.remove_notification::<ThemesNotLoadedToast>(cx);
}

/// Names the toast of [`theme_fallback`], so it can be replaced and withdrawn.
struct ThemeFallbackToast;

/// The sticky toast for a configured theme that is missing or invalid, naming it and the
/// built-in shown instead (ADR-0012).
pub(super) fn theme_fallback(fallback: &Fallback, window: &mut Window, cx: &mut Context<AppView>) {
    let Fallback {
        configured,
        built_in,
        cause,
    } = fallback;
    let reason = match cause {
        FallbackCause::Missing => "is missing",
        FallbackCause::Invalid => "could not be loaded",
    };
    let message = SharedString::from(format!(
        "The theme \"{configured}\" {reason}, so {built_in} is shown"
    ));
    observe(cx, || FeedbackText::Toast(message.clone()));
    let notification = Notification::warning(message)
        .id::<ThemeFallbackToast>()
        .autohide(false);
    let notification = opens_themes(notification, "theme-fallback-open-themes", cx);
    window.push_notification(notification, cx);
}

fn opens_themes(
    notification: Notification,
    selector: &'static str,
    cx: &Context<AppView>,
) -> Notification {
    with_view_action(
        notification,
        selector,
        "Open Themes",
        AppView::open_themes,
        cx,
    )
}

/// Gives `notification` an action button named `selector` and labelled `label`, which runs
/// `act` on the view, once the unsaved-changes guard has asked about a change in Edit group….
fn with_view_action(
    notification: Notification,
    selector: &'static str,
    label: &'static str,
    act: impl Fn(&mut AppView, &mut Window, &mut Context<AppView>) + 'static,
    cx: &Context<AppView>,
) -> Notification {
    let view = cx.weak_entity();
    let act: Next = Rc::new(act);
    notification.action(move |_, _, _| {
        let view = view.clone();
        let act = act.clone();
        Button::new(selector)
            .debug_selector(move || selector.to_owned())
            .label(label)
            .on_click(move |_, window, cx| {
                view.update(cx, |view, cx| {
                    view.after_edit_group(act.clone(), window, cx)
                })
                .ok();
            })
    })
}

/// Withdraws the toast of [`theme_fallback`], if it is shown.
pub(super) fn withdraw_theme_fallback(window: &mut Window, cx: &mut App) {
    window.remove_notification::<ThemeFallbackToast>(cx);
}

/// Gives `notification` the Details button that shows `report`, which also keeps it on screen
/// until it is dismissed.
fn push_with_details(
    notification: Notification,
    title: &'static str,
    report: SharedString,
    window: &mut Window,
    cx: &mut App,
) {
    let notification = notification.action(move |_, _, _| {
        let report = report.clone();
        Button::new(FEEDBACK_DETAILS_SELECTOR)
            .debug_selector(|| FEEDBACK_DETAILS_SELECTOR.to_owned())
            .label("Details")
            .on_click(move |_, window, cx| show_report(title, report.clone(), window, cx))
    });
    window.push_notification(notification, cx);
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

pub(super) fn remembered_device_problem(
    message: String,
    window: &mut Window,
    cx: &mut Context<AppView>,
) {
    let message = SharedString::from(message);
    data_security_condition(
        Notification::warning(message.clone()),
        message,
        REMEMBERED_DEVICE_SETTINGS_SELECTOR,
        window,
        cx,
    );
}

/// Names the toast of [`backup_index_unavailable`], so it can be withdrawn.
struct BackupIndexUnavailableToast;

/// The sticky toast for a backup index that cannot open, leading to the steps that fix it.
pub(super) fn backup_index_unavailable(window: &mut Window, cx: &mut Context<AppView>) {
    let message = SharedString::from(BACKUP_INDEX_UNAVAILABLE);
    data_security_condition(
        Notification::warning(message.clone()).id::<BackupIndexUnavailableToast>(),
        message,
        BACKUP_INDEX_SETTINGS_SELECTOR,
        window,
        cx,
    );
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
                view.update(cx, |_, cx| backup_index_unavailable(window, cx))
                    .ok();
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
                window.remove_notification::<BackupIndexUnavailableToast>(cx);
            })
            .ok();
    });
}

/// A sticky toast for an app-level condition that is fixed in Data & security, which its Open
/// Settings action, named `selector`, opens (ADR-0012).
fn data_security_condition(
    notification: Notification,
    message: SharedString,
    selector: &'static str,
    window: &mut Window,
    cx: &mut Context<AppView>,
) {
    observe(cx, || FeedbackText::Toast(message));
    let notification = with_view_action(
        notification,
        selector,
        "Open Settings",
        |view, window, cx| {
            view.open_settings(Section::DataSecurity, window, cx);
        },
        cx,
    );
    window.push_notification(notification, cx);
}
