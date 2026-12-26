use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use adamantine_app::macro_migration::MacroMigrationReport;
use adamantine_app::unimported_regex::UnimportedRegexRules;
use adamantine_core::preset::RejectedPresetFile;
use adamantine_core::regex_rules::RegexRule;
use adamantine_core::text::error_chain;
use gpui::{
    Anchor, AnyWindowHandle, App, AppContext as _, ClickEvent, Context, FocusHandle, Global,
    InteractiveElement as _, IntoElement, ParentElement as _, Rems, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, WeakEntity, Window, div,
    prelude::FluentBuilder as _, px, rems,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::dialog::DialogId;
use gpui_component::notification::{Notification, NotificationType as Level};
use gpui_component::{
    ActiveTheme as _, Icon, IconName, Sizable as _, StyledExt as _, Theme, WindowExt as _, h_flex,
    scroll::ScrollableElement as _, v_flex,
};

use super::AppView;
use crate::confirm::scroll_by_key;
use crate::copy_feedback::CopyTextButton;
use crate::library::Kind;
use crate::open_dialogs::{close_top_dialog, open_dialog};
use crate::panes::CHAT_MIN_WIDTH;
use crate::settings_modal::Section;
use crate::theme::{Fallback, FallbackCause};

pub const FEEDBACK_TOAST_SELECTOR: &str = "feedback-toast";
pub const FEEDBACK_MESSAGE_SELECTOR: &str = "feedback-message";
pub const FEEDBACK_CLOSE_SELECTOR: &str = "feedback-close";
pub const FEEDBACK_DETAILS_SELECTOR: &str = "feedback-details";
pub const FEEDBACK_REVEAL_SELECTOR: &str = "feedback-reveal";
pub const FEEDBACK_REPORT_SELECTOR: &str = "feedback-report";
pub const FEEDBACK_REPORT_COPY_SELECTOR: &str = "feedback-report-copy";
pub const REMEMBERED_DEVICE_SETTINGS_SELECTOR: &str = "remembered-device-settings";
pub const BACKUP_INDEX_SETTINGS_SELECTOR: &str = "backup-index-settings";
pub const REGEX_RULES_SKIPPED_SELECTOR: &str = "regex-rules-skipped";
pub const MACROS_MIGRATED_SELECTOR: &str = "macros-migrated";

/// Said when a backup found the last full one lost.
pub(crate) const TAKEN_IN_FULL: &str = "A new full backup was taken, because the last one cannot \
     be read. Check backups shows which points are lost.";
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

/// Places the toasts top right, as wide as fits over the chat at its narrowest, so that they never
/// cover the sidebar.
pub(crate) fn configure(cx: &mut App) {
    let settings = &mut Theme::global_mut(cx).notification;
    settings.placement = Anchor::TopRight;
    settings.width = px(CHAT_MIN_WIDTH) - settings.margins.right * 2.;
}

pub(super) const THEMES_NOT_LOADED: &str = "themes-not-loaded";
pub(super) const THEME_FALLBACK: &str = "theme-fallback";
pub(super) const SETTINGS_FAILED: &str = "settings-failed";
const WAIT_FOR_THE_SCREEN: &str = "wait-for-the-screen";
const BACKUP_INDEX_UNAVAILABLE_NAME: &str = "backup-index-unavailable";

type Click = Rc<dyn Fn(&mut Window, &mut App)>;

/// What a toast whose button was pressed waits for before it goes.
type LeadsTo = Rc<RefCell<Option<Arrived>>>;

/// Says whether what a toast's button leads to is on screen by now.
type Arrived = Rc<dyn Fn(&App) -> bool>;

/// Does what a toast's button is for. It gives what tells that this is done, which closes the
/// toast, or `None` when the toast stays: it could not begin, or the text is still needed.
type Press = Rc<dyn Fn(&mut Window, &mut App) -> Option<Arrived>>;

/// The one button of a toast.
struct ToastAction {
    selector: &'static str,
    label: &'static str,
    on_click: Press,
}

impl ToastAction {
    fn details(title: &'static str, report: SharedString) -> Self {
        Self {
            selector: FEEDBACK_DETAILS_SELECTOR,
            label: "Details",
            on_click: Rc::new(move |window, cx| {
                show_report(title, report.clone(), window, cx);
                Some(Rc::new(|_| true))
            }),
        }
    }

    /// The toast stays, as nothing tells whether the file manager opened.
    fn show_in_folder(path: PathBuf) -> Self {
        Self {
            selector: FEEDBACK_REVEAL_SELECTOR,
            label: "Show in folder",
            on_click: Rc::new(move |_, cx| {
                reveal(&path, cx);
                None
            }),
        }
    }

    /// Leaves the toast up, for one with what the user needs once the action is done: what to do
    /// there, or the only copy of a text of theirs.
    fn keeps_toast(self) -> Self {
        let on_click = self.on_click;
        Self {
            on_click: Rc::new(move |window, cx| {
                on_click(window, cx);
                None
            }),
            ..self
        }
    }

    /// Runs `act` on `view` once the unsaved-changes guard has asked about a change in Edit
    /// group…. `act` opens a modal, so while none can open the button says what to wait for
    /// instead. The modal may open later, once a read is over or a question about a draft is
    /// answered, or not at all: `shown` says whether it shows what the button leads to.
    fn opens(
        view: WeakEntity<AppView>,
        selector: &'static str,
        label: &'static str,
        act: impl Fn(&mut AppView, &mut Window, &mut Context<AppView>) + 'static,
        shown: impl Fn(&AppView, &App) -> bool + 'static,
    ) -> Self {
        let arrived: Arrived = {
            let view = view.clone();
            Rc::new(move |cx| view.upgrade().is_some_and(|view| shown(view.read(cx), cx)))
        };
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
                        None
                    } else {
                        act(view, window, cx);
                        Some(arrived.clone())
                    }
                })
                .ok()
                .flatten()
            }),
        }
    }

    /// [`Self::opens`] for the Library's list of `kind`.
    fn opens_list(
        view: WeakEntity<AppView>,
        selector: &'static str,
        label: &'static str,
        kind: Kind,
        act: impl Fn(&mut AppView, &mut Window, &mut Context<AppView>) + 'static,
    ) -> Self {
        Self::opens(view, selector, label, act, move |view, cx| {
            view.library().is_some_and(|library| {
                let library = library.read(cx);
                library.kind() == kind && !library.holds_editor_or_import()
            })
        })
    }

    fn opens_themes(view: WeakEntity<AppView>, selector: &'static str) -> Self {
        Self::opens_list(
            view,
            selector,
            "Open Themes",
            Kind::Theme,
            AppView::open_themes,
        )
    }

    fn opens_data_security(view: WeakEntity<AppView>, selector: &'static str) -> Self {
        Self::opens(
            view,
            selector,
            "Open Settings",
            |view, window, cx| view.open_settings(Section::DataSecurity, window, cx),
            |view, cx| {
                view.settings_modal().is_some_and(|settings| {
                    settings.read(cx).shown_section(cx) == Some(Section::DataSecurity)
                })
            },
        )
    }

    /// The button, which hands `pressed` what each press gives.
    fn button(&self, pressed: impl Fn(Option<Arrived>, &mut App) + 'static) -> Button {
        let (selector, on_click) = (self.selector, self.on_click.clone());
        Button::new(selector)
            .debug_selector(move || selector.to_owned())
            .label(self.label)
            .on_click(move |_, window, cx| {
                let arrived = on_click(window, cx);
                pressed(arrived, cx);
            })
    }
}

/// A toast as plain data, which [`Toast::show`] raises. Its `level` picks the icon, `heading`
/// goes above `message`, and a toast with an `id` replaces the one of that name already shown.
///
/// A toast goes once its action has opened what it leads to, over which it would lie, unless its
/// text is needed after that. An error or a warning stays until then or until it is closed. Any
/// other toast hides by itself: after the toolkit's few seconds when it only says something, after
/// [`ACTION_STAYS`] when it has an action.
pub(crate) struct Toast {
    level: Level,
    heading: Option<&'static str>,
    message: SharedString,
    id: Option<&'static str>,
    action: Option<ToastAction>,
}

/// How long a toast with an action stays while neither the pointer nor the focus is on it: three
/// times the toolkit's time for a plain toast, enough to read it and reach the button.
const ACTION_STAYS: Duration = Duration::from_secs(15);

/// How often a toast with an action looks whether it is attended to.
const ATTENTION_CHECK: Duration = Duration::from_secs(1);

/// The line height of a toast's text, as the toolkit's own.
const LINE_HEIGHT: Rems = rems(1.25);

/// Hides `toast` after [`ACTION_STAYS`] without the pointer, as `hovered` says, or the focus on it,
/// which the toolkit cannot do: it has one fixed time for every toast. `focus` is of its card; the
/// focus may also be on the stack of toasts as a whole, which Tab reaches first.
fn hide_unattended(
    toast: WeakEntity<Notification>,
    hovered: Rc<Cell<bool>>,
    focus: FocusHandle,
    window: &mut Window,
    cx: &mut App,
) {
    window
        .spawn(cx, async move |cx| {
            let mut left = ACTION_STAYS;
            while !left.is_zero() {
                cx.background_executor().timer(ATTENTION_CHECK).await;
                // A toast closed meanwhile is gone, which ends this.
                let attended = toast.update_in(cx, |_, window, cx| {
                    hovered.get()
                        || focus.contains_focused(window, cx)
                        || focus.within_focused(window, cx)
                })?;
                if !attended {
                    left = left.saturating_sub(ATTENTION_CHECK);
                }
            }
            toast.update_in(cx, |toast, window, cx| toast.dismiss(window, cx))
        })
        .detach();
}

impl Toast {
    fn new(level: Level, message: impl Into<SharedString>) -> Self {
        Self {
            level,
            heading: None,
            message: message.into(),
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
        let stays = matches!(self.level, Level::Error | Level::Warning);
        let counts_down = !stays && self.action.is_some();
        let hovered = Rc::new(Cell::new(false));
        let focus = cx.focus_handle();
        let mut notification = Notification::new()
            .p_0()
            .border_0()
            // The card has a close button of its own, always shown.
            .closable(false)
            .autohide(!stays && !counts_down);
        if let Some(id) = self.id {
            notification = notification.id1::<Self>(id);
        }
        let (card_hovered, card_focus) = (hovered.clone(), focus.clone());
        let leads_to: LeadsTo = Rc::default();
        let scroll = ScrollHandle::new();
        window.push_notification(
            notification.content(move |_, window, cx| {
                // Asked as the card is drawn, which it is in each frame of the window, so also in
                // the first one of what the action opened.
                let arrived = leads_to.borrow().clone();
                if arrived.is_some_and(|arrived| arrived(cx)) {
                    leads_to.take();
                    cx.defer_in(window, |toast, window, cx| toast.dismiss(window, cx));
                }
                self.card(
                    card_hovered.clone(),
                    &card_focus,
                    &leads_to,
                    &scroll,
                    window,
                    cx,
                )
                .into_any_element()
            }),
            cx,
        );
        if counts_down && let Some(raised) = window.notifications(cx).last() {
            hide_unattended(raised.downgrade(), hovered, focus, window, cx);
        }
    }

    /// What the toast shows, over the whole of the toolkit's card, border included. It has the
    /// close button and takes the middle click that closes, as the toolkit's card is not closable.
    /// It is no higher than the window has room for: a longer text scrolls beside the buttons, also
    /// by key while the focus is on one of them.
    fn card(
        &self,
        hovered: Rc<Cell<bool>>,
        focus: &FocusHandle,
        leads_to: &LeadsTo,
        scroll: &ScrollHandle,
        window: &Window,
        cx: &Context<Notification>,
    ) -> impl IntoElement + use<> {
        let action = self.action.as_ref().map(|action| {
            let (toast, leads_to) = (cx.weak_entity(), leads_to.clone());
            action.button(move |arrived, cx| {
                leads_to.replace(arrived);
                toast.update(cx, |_, cx| cx.notify()).ok();
            })
        });
        let icon = match self.level {
            Level::Info => Icon::new(IconName::Info).text_color(cx.theme().info),
            Level::Success => Icon::new(IconName::CircleCheck).text_color(cx.theme().success),
            Level::Warning => Icon::new(IconName::TriangleAlert).text_color(cx.theme().warning),
            Level::Error => Icon::new(IconName::CircleX).text_color(cx.theme().danger),
        };
        let close = Button::new(FEEDBACK_CLOSE_SELECTOR)
            .debug_selector(|| FEEDBACK_CLOSE_SELECTOR.to_owned())
            .icon(IconName::Close)
            .accessibility_label("Close")
            .ghost()
            .xsmall()
            .on_click(cx.listener(|toast, _, window, cx| toast.dismiss(window, cx)));
        let margins = &cx.theme().notification.margins;
        let room = window.viewport_size().height - margins.top - margins.bottom;
        let text = div()
            .id("text")
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(scroll)
            .children(
                self.heading
                    .map(|heading| div().font_semibold().child(heading)),
            )
            .child(
                div()
                    .debug_selector(|| FEEDBACK_MESSAGE_SELECTOR.to_owned())
                    .child(self.message.clone()),
            );
        let keys_scroll = scroll.clone();
        h_flex()
            .id("toast")
            .debug_selector(|| FEEDBACK_TOAST_SELECTOR.to_owned())
            .track_focus(focus)
            .on_hover(move |inside, _, _| hovered.set(*inside))
            .on_aux_click(cx.listener(|toast, click: &ClickEvent, window, cx| {
                if click.is_middle_click() {
                    toast.dismiss(window, cx);
                }
            }))
            .on_key_down(move |pressed, window, cx| {
                scroll_by_key(&keys_scroll, &pressed.keystroke.key, window, cx);
            })
            .w_full()
            .max_h(room)
            .items_stretch()
            .border_1()
            .border_color(cx.theme().border)
            .rounded(cx.theme().radius_lg)
            .py_3p5()
            .pl_4()
            .pr_8()
            .gap_3()
            .text_sm()
            .line_height(LINE_HEIGHT)
            .child(h_flex().flex_none().self_start().h(LINE_HEIGHT).child(icon))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        v_flex()
                            .relative()
                            .min_h_0()
                            .child(text)
                            .vertical_scrollbar(scroll),
                    )
                    .children(
                        action.map(|button| h_flex().flex_none().pt_2().child(button.small())),
                    ),
            )
            .child(div().absolute().top_1().right_1().child(close))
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

/// A toast that stays until it is closed, for something to set right that stopped nothing.
pub(super) fn warning(message: impl Into<SharedString>, window: &mut Window, cx: &mut App) {
    Toast::new(Level::Warning, message).show(window, cx);
}

pub(crate) fn failure(
    title: &'static str,
    report: impl Into<SharedString>,
    window: &mut Window,
    cx: &mut App,
) {
    Toast::reported(Level::Error, title, report).show(window, cx);
}

/// [`failure`] for a `report` with the only copy of a message, a reply or an edit that was not
/// stored. The toast stays when its Details is closed, so that the text can be read again.
pub(crate) fn text_not_stored(
    title: &'static str,
    report: impl Into<SharedString>,
    window: &mut Window,
    cx: &mut App,
) {
    Toast::new(Level::Error, title)
        .action(ToastAction::details(title, report.into()).keeps_toast())
        .show(window, cx);
}

/// The toast for all that Settings asked for and that failed once Settings was closed, as
/// [`super::settings_failures::SettingsFailures`] tells it.
pub(super) fn settings_failed(title: &'static str, report: impl Into<SharedString>) -> Toast {
    Toast::reported(Level::Error, title, report).id(SETTINGS_FAILED)
}

/// The toast action that reveals `path` in the platform's file manager.
pub(crate) fn show_in_folder_button(path: &Path) -> Button {
    ToastAction::show_in_folder(path.to_path_buf()).button(|_, _| ())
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
    .action(ToastAction::show_in_folder(path))
}

/// The toast for a commit that ended after the Library closed: what it did, as an error when a row
/// failed or the commit was aborted, such as by a failed guarding backup. Its Details runs
/// `details` to show the result again, and `shown` says whether it is.
pub(super) fn import_ended(
    (level, message): (Level, String),
    details: impl Fn(&mut AppView, &mut Window, &mut Context<AppView>) + 'static,
    shown: impl Fn(&AppView, &App) -> bool + 'static,
    view: WeakEntity<AppView>,
) -> Toast {
    Toast::new(level, message).action(ToastAction::opens(
        view,
        FEEDBACK_DETAILS_SELECTOR,
        "Details",
        details,
        shown,
    ))
}

/// A sticky count with a report naming each preset file left on disk and why, which stays while
/// the user sets them right.
pub(super) fn presets_not_imported(rejected: &[RejectedPresetFile]) -> Toast {
    const TITLE: &str = "Preset files were not imported";
    let files: Vec<String> = rejected
        .iter()
        .map(|file| format!("{}: {}", file.path.display(), error_chain(&file.reason)))
        .collect();
    let summary = match rejected.len() {
        1 => "1 file stays on disk.".to_owned(),
        count => format!("{count} files stay on disk."),
    };
    let report = format!("{summary}\n{}", files.join("\n"));
    Toast::new(Level::Error, summary)
        .heading(TITLE)
        .action(ToastAction::details(TITLE, report.into()).keeps_toast())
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
        .heading("Regex rules could not be saved"),
    }
}

/// One sticky toast that names every `[macros]` entry the import renamed and every entry removed
/// from `config.toml` without being imported, with an action that opens Library › Macros, where
/// the user goes by what the toast says.
pub(super) fn macros_migrated(report: &MacroMigrationReport, view: WeakEntity<AppView>) -> Toast {
    Toast::new(Level::Warning, report.lines().join("\n"))
        .heading("Macros were renamed or not imported")
        .action(
            ToastAction::opens_list(
                view,
                MACROS_MIGRATED_SELECTOR,
                "Open Macros",
                Kind::Macro,
                AppView::open_macros,
            )
            .keeps_toast(),
        )
}

/// The toast for `count` enabled regex rules whose patterns do not compile and so are skipped,
/// with an action that opens Library › Regex rules where they carry the Invalid marker
/// (ADR-0012).
pub(super) fn regex_rules_skipped(count: usize, view: WeakEntity<AppView>) -> Toast {
    let noun = if count == 1 { "rule" } else { "rules" };
    let toast = Toast::new(Level::Warning, format!("{count} regex {noun} skipped"));
    toast.action(ToastAction::opens_list(
        view,
        REGEX_RULES_SKIPPED_SELECTOR,
        "Open Regex rules",
        Kind::RegexRule,
        AppView::open_regex_rules,
    ))
}

/// The sticky toast for the reportable count of invalid theme files (ADR-0012).
pub(super) fn themes_not_loaded(count: usize, view: WeakEntity<AppView>) -> Toast {
    let noun = if count == 1 { "theme" } else { "themes" };
    Toast::new(
        Level::Warning,
        format!("{count} {noun} could not be loaded"),
    )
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
    .id(THEME_FALLBACK)
    .action(ToastAction::opens_themes(
        view,
        "theme-fallback-open-themes",
    ))
}

/// The button that a report offers beside Copy. It closes the report and then runs `chosen`.
#[derive(Clone)]
pub(super) struct ReportAnswer {
    pub(super) label: &'static str,
    pub(super) selector: &'static str,
    pub(super) chosen: Click,
}

/// Shows `report` in a dialog under the heading `title`, with a button that copies it.
pub(crate) fn show_report(
    title: &'static str,
    report: SharedString,
    window: &mut Window,
    cx: &mut App,
) {
    open_report(title, report, None, None, window, cx);
}

/// [`show_report`] for a report whose columns line up only in the code font, such as the regex
/// compiler's, which marks a place in a pattern with `^` on the line under it.
pub(crate) fn show_code_report(
    title: &'static str,
    report: SharedString,
    window: &mut Window,
    cx: &mut App,
) {
    let code = cx.theme().mono_font_family.clone();
    open_report(title, report, Some(code), None, window, cx);
}

/// [`show_report`], with a button that goes on from what it reports.
pub(super) fn show_report_with_answer(
    title: &'static str,
    report: SharedString,
    answer: ReportAnswer,
    window: &mut Window,
    cx: &mut App,
) -> DialogId {
    open_report(title, report, None, Some(answer), window, cx)
}

fn open_report(
    title: &'static str,
    report: SharedString,
    font: Option<SharedString>,
    answer: Option<ReportAnswer>,
    window: &mut Window,
    cx: &mut App,
) -> DialogId {
    observe(cx, || FeedbackText::Report {
        title,
        body: report.clone(),
    });
    let copy = cx.new(|_| CopyTextButton::new(FEEDBACK_REPORT_COPY_SELECTOR, report.clone()));
    open_dialog(window, cx, move |dialog, _, _| {
        let answer = answer.clone().map(|answer| {
            div()
                .debug_selector(move || answer.selector.to_owned())
                .child(
                    Button::new(answer.selector)
                        .primary()
                        .label(answer.label)
                        .on_click(move |_, window, cx| {
                            close_top_dialog(window, cx);
                            (answer.chosen)(window, cx);
                        }),
                )
        });
        dialog
            .title(title)
            .child(
                div()
                    .debug_selector(|| FEEDBACK_REPORT_SELECTOR.to_owned())
                    .when_some(font.clone(), |body, font| body.font_family(font))
                    .child(report.clone()),
            )
            .footer(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .child(copy.clone())
                    .children(answer),
            )
    })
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
    use gpui::{Empty, Modifiers, Pixels, Point, TestAppContext, VisualTestContext, size};
    use gpui_component::Root;

    use super::*;

    /// A window with a toast that has an action, fully shown.
    fn window_with_toast(cx: &mut TestAppContext) -> VisualTestContext {
        cx.update(gpui_component::init);
        let window = cx.open_window(size(px(600.), px(400.)), |window, cx| {
            let nothing = cx.new(|_| Empty);
            Root::new(nothing, window, cx)
        });
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        visual.update(|window, cx| {
            Toast::reported(Level::Success, "Done", "All of it").show(window, cx);
        });
        step(&visual);
        visual
    }

    fn step(visual: &VisualTestContext) {
        visual.executor().advance_clock(ATTENTION_CHECK);
        visual.run_until_parked();
    }

    /// Moves the pointer onto the close button and returns where that is.
    fn point_at_close(visual: &mut VisualTestContext) -> Point<Pixels> {
        let close = visual
            .debug_bounds(FEEDBACK_CLOSE_SELECTOR)
            .expect("the close button is drawn")
            .center();
        visual.simulate_mouse_move(close, None, Modifiers::none());
        close
    }

    #[gpui::test]
    fn a_notification_closed_by_mouse_leaves_nothing_running(cx: &mut TestAppContext) {
        let mut visual = window_with_toast(cx);

        let close = point_at_close(&mut visual);
        visual.simulate_click(close, Modifiers::none());
        step(&visual);
        step(&visual);

        assert!(visual.update(|window, cx| window.notifications(cx).is_empty()));
        assert!(!visual.dispatcher.advance_clock_to_next_timer());
    }

    #[gpui::test]
    fn a_screen_reader_finds_one_close_button_on_a_notification(cx: &mut TestAppContext) {
        let mut visual = window_with_toast(cx);
        visual.simulate_accessibility_activation();
        visual.update(|window, _| window.refresh());
        visual.run_until_parked();

        let tree = visual
            .update(|window, _| window.debug_a11y_tree_json())
            .expect("the window has an accessibility tree");
        let tree: serde_json::Value = serde_json::from_str(&tree).expect("the tree is JSON");
        let nodes = tree["nodes"].as_object().expect("the tree has nodes");
        let close_buttons = nodes
            .values()
            .map(|node| &node["aria"])
            .filter(|aria| aria["role"] == "Button" && aria["label"] == "Close")
            .count();

        assert_eq!(close_buttons, 1);
    }

    #[gpui::test]
    fn the_pointer_over_a_notification_adds_no_second_close_button(cx: &mut TestAppContext) {
        let mut visual = window_with_toast(cx);
        let tab_stops = |visual: &mut VisualTestContext| {
            visual.update(|window, cx| {
                let mut stops = Vec::new();
                loop {
                    window.focus_next(cx);
                    let reached = window.focused(cx).expect("the toast has tab stops");
                    if stops.contains(&reached) {
                        return stops.len();
                    }
                    stops.push(reached);
                }
            })
        };
        let unattended = tab_stops(&mut visual);

        point_at_close(&mut visual);
        visual.update(|window, _| window.refresh());
        visual.run_until_parked();

        assert_eq!(tab_stops(&mut visual), unattended);
    }
}
