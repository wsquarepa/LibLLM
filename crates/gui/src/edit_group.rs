//! Edit group…: a modal that changes an existing group, sized like the new-chat wizard. Its Cast
//! tab adds members up to eight and removes them down to two; its Settings tab holds the group's
//! [`GroupSettings`]. It has no persona control, because a group's persona is fixed when it is
//! created.
//!
//! The view owns the choices, asks about changed ones before anything but Cancel leaves them, and
//! reports the answer as an `EditGroupEvent`. [`AppView`] reads the stored group, opens the view
//! on it, stores what Save asks for and closes it. Nothing is stored before Save, so Cancel leaves
//! the stored values, which the dialog opens with the next time.

use std::collections::HashMap;
use std::mem;
use std::rc::Rc;
use std::sync::Arc;

use adamantine_app::characters::CharacterEntry;
use adamantine_core::character::CharacterId;
use adamantine_core::group_chat::{ChatMode, MAX_GROUP_SIZE, MIN_GROUP_SIZE};
use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, EventEmitter, FocusHandle, Focusable,
    Image, Pixels, Render, Role, SharedString, Subscription, Window, div, prelude::*, px,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::input::{InputEvent, InputState};
use gpui_component::tab::{Tab, TabBar};
use gpui_component::{ActiveTheme as _, Disableable as _, StyledExt as _, h_flex, v_flex};
use uuid::Uuid;

use crate::app_view::AppView;
use crate::confirm::{self, UnsavedChoice};
use crate::detail_panel::section_label;
use crate::dialog_controls::{
    CutLine, DIALOG_BORDER, close_button, dialog_size, labelled_button, search_field,
};
use crate::group_settings::GroupSettings;
use crate::keyboard::EDIT_GROUP_CONTEXT;
use crate::new_chat::DIALOG_MINIMUM_SIZE;
use crate::portrait::portrait;
use crate::theme::type_scale::{HEADING_SIZE, SUPPORTING_SIZE};

pub const EDIT_GROUP_SELECTOR: &str = "edit-group";
/// The shown tab's contents.
pub const EDIT_GROUP_PANEL_SELECTOR: &str = "edit-group-panel";
pub const EDIT_GROUP_FOOTER_SELECTOR: &str = "edit-group-footer";
pub const EDIT_GROUP_CAST_TAB_SELECTOR: &str = "edit-group-cast-tab";
pub const EDIT_GROUP_SETTINGS_TAB_SELECTOR: &str = "edit-group-settings-tab";
pub const EDIT_GROUP_SAVE_SELECTOR: &str = "edit-group-save";
pub const EDIT_GROUP_CANCEL_SELECTOR: &str = "edit-group-cancel";
pub const EDIT_GROUP_CLOSE_SELECTOR: &str = "edit-group-close";
pub const EDIT_GROUP_ERROR_SELECTOR: &str = "edit-group-error";
pub const EDIT_GROUP_ERROR_DETAILS_SELECTOR: &str = "edit-group-error-details";

const TITLE: &str = "Edit group";
const CAST_TAB: &str = "Cast";
const SETTINGS_TAB: &str = "Settings";
const MEMBERS_HEADING: &str = "IN THE GROUP";
const ADD_HEADING: &str = "ADD A CHARACTER";
const FILTER_LABEL: &str = "Filter characters";
const AT_LEAST_TWO: &str = "A group keeps at least two members";
const AT_MOST_EIGHT: &str = "A group takes at most eight members";
const NOTHING_TO_ADD: &str = "No other character can join";

const BAR_PADDING_X: Pixels = px(16.);
const BAR_PADDING_Y: Pixels = px(12.);
const BAR_GAP: Pixels = px(8.);
const BODY_PADDING: Pixels = px(20.);
const COLUMN_GAP: Pixels = px(24.);
const LIST_GAP: Pixels = px(6.);
const ROW_GAP: Pixels = px(10.);
const PORTRAIT_WIDTH: Pixels = px(32.);

/// Names the Add button of a character the Cast tab offers.
pub fn edit_group_add_selector(id: Uuid) -> String {
    format!("edit-group-add-{id}")
}

/// Names the Remove button of a member on the Cast tab.
pub fn edit_group_remove_selector(id: Uuid) -> String {
    format!("edit-group-remove-{id}")
}

/// A stored group as the dialog opens with it.
pub(crate) struct StoredGroup {
    /// In cast order, each with its stored name and talkativeness.
    pub(crate) members: Vec<(CharacterId, String, f32)>,
    pub(crate) chat_mode: ChatMode,
    /// Empty for none.
    pub(crate) scenario: String,
    /// Every stored character, members included, in the Library's order.
    pub(crate) characters: Vec<CharacterEntry>,
    pub(crate) pictures: HashMap<CharacterId, Arc<Image>>,
}

/// What the dialog shows chosen, as Save stores it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct GroupChoices {
    /// In cast order.
    pub(crate) members: Vec<CharacterId>,
    /// By member name.
    pub(crate) talkativeness: HashMap<String, f32>,
    pub(crate) chat_mode: ChatMode,
    pub(crate) scenario: String,
}

/// What the app goes on to from the dialog, which is still open then so that what takes its place
/// takes over where the focus returns to. It closes afterwards if nothing has.
pub(crate) type Next = Rc<dyn Fn(&mut AppView, &mut Window, &mut Context<AppView>)>;

/// Nothing is next: the dialog closes.
fn only_close() -> Next {
    Rc::new(|_, _, _| {})
}

pub(crate) enum EditGroupEvent {
    /// Answered by leaving the dialog for what is next, or by [`EditGroupDialog::fail`], which
    /// drops it.
    Save(GroupChoices, Next),
    /// The choices are dropped, and the dialog is left for what is next.
    Discard(Next),
}

/// What the dialog waits for.
enum Progress {
    Editing,
    /// The answer of the unsaved-changes guard.
    Asking,
    /// What Save asked for to be stored. The dialog takes no input meanwhile, as the answer drops
    /// what it shows. It holds what had the focus.
    Saving(FocusHandle),
    /// What is next to take its place, now that the change is discarded.
    Leaving,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EditTab {
    Cast,
    Settings,
}

impl EditTab {
    const ALL: [EditTab; 2] = [EditTab::Cast, EditTab::Settings];

    fn label(self) -> &'static str {
        match self {
            Self::Cast => CAST_TAB,
            Self::Settings => SETTINGS_TAB,
        }
    }

    fn selector(self) -> &'static str {
        match self {
            Self::Cast => EDIT_GROUP_CAST_TAB_SELECTOR,
            Self::Settings => EDIT_GROUP_SETTINGS_TAB_SELECTOR,
        }
    }
}

/// A character as the Cast tab lists it.
#[derive(Clone)]
struct Listed {
    id: CharacterId,
    name: SharedString,
}

pub struct EditGroupDialog {
    tab: EditTab,
    /// In cast order.
    members: Vec<Listed>,
    /// Every character that can join: the readable stored cards, in the Library's order.
    joinable: Vec<Listed>,
    pictures: HashMap<CharacterId, Arc<Image>>,
    /// What the dialog opened with, which Escape compares against before closing.
    opening: GroupChoices,
    settings: Entity<GroupSettings>,
    filter: Entity<InputState>,
    /// Why the last Save failed.
    failure: Option<SharedString>,
    progress: Progress,
    focus: FocusHandle,
    _subscriptions: [Subscription; 2],
}

impl EventEmitter<EditGroupEvent> for EditGroupDialog {}

impl Focusable for EditGroupDialog {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl EditGroupDialog {
    /// Shows `stored` on the Cast tab.
    pub(crate) fn new(stored: StoredGroup, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let settings = cx.new(|cx| GroupSettings::new(window, cx));
        // The tab lays itself out around the settings, whose Scenario field can expand.
        let settings_changed = cx.observe(&settings, |_, _, cx| cx.notify());
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder(FILTER_LABEL));
        let filtering = cx.subscribe(&filter, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        let members: Vec<Listed> = stored
            .members
            .iter()
            .map(|(id, name, _)| Listed {
                id: id.clone(),
                name: name.clone().into(),
            })
            .collect();
        let seeded = stored
            .members
            .into_iter()
            .map(|(id, name, talkativeness)| (id, name.into(), talkativeness))
            .collect();
        settings.update(cx, |settings, cx| {
            settings.seed(seeded, stored.chat_mode, &stored.scenario, window, cx);
        });
        let joinable = stored
            .characters
            .into_iter()
            .filter(|entry| entry.problem.is_none())
            .map(|entry| Listed {
                id: entry.id,
                name: entry.name.into(),
            })
            .collect();
        let opening = choices(&members, settings.read(cx), cx);
        Self {
            tab: EditTab::Cast,
            members,
            joinable,
            pictures: stored.pictures,
            opening,
            settings,
            filter,
            failure: None,
            progress: Progress::Editing,
            focus: cx.focus_handle(),
            _subscriptions: [settings_changed, filtering],
        }
    }

    /// The members, in cast order.
    pub fn members(&self) -> Vec<CharacterId> {
        self.members
            .iter()
            .map(|member| member.id.clone())
            .collect()
    }

    /// Whether a member can be removed, which it cannot once the group is down to two.
    pub fn can_remove(&self) -> bool {
        self.members.len() > MIN_GROUP_SIZE
    }

    /// The sliders, speaker mode and scenario of the Settings tab.
    pub fn settings(&self) -> &Entity<GroupSettings> {
        &self.settings
    }

    /// Why the last Save failed.
    pub fn error(&self) -> Option<&str> {
        self.failure.as_deref()
    }

    /// Says why what Save asked for could not be stored, and takes input again.
    pub(crate) fn fail(&mut self, message: String, window: &mut Window, cx: &mut Context<Self>) {
        self.failure = Some(message.into());
        if let Progress::Saving(focus) = mem::replace(&mut self.progress, Progress::Editing)
            && self.focus.is_focused(window)
        {
            window.focus(&focus, cx);
        }
        cx.notify();
    }

    /// The control the dialog starts on.
    pub(crate) fn initial_focus(&self, cx: &App) -> FocusHandle {
        self.filter.read(cx).focus_handle(cx)
    }

    fn choices(&self, cx: &App) -> GroupChoices {
        choices(&self.members, self.settings.read(cx), cx)
    }

    /// Whether anything differs from what the dialog opened with.
    fn is_dirty(&self, cx: &App) -> bool {
        self.choices(cx) != self.opening
    }

    /// Escape or the close button: closes a dialog with nothing changed, and otherwise asks
    /// whether to save the changes first. Returns whether the dialog may close now, which it may
    /// not while a Save runs.
    pub(crate) fn dismissed(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        !self.is_saving() && !self.asks_before(only_close(), window, cx)
    }

    /// Whether the unsaved-changes guard asks about a change that is not being saved, before
    /// anything else takes the dialog's place. Discarding the change, or storing it, goes on to
    /// `next`. A guard already open keeps what its own answer goes on to.
    pub(crate) fn asks_before(
        &mut self,
        next: Next,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match self.progress {
            Progress::Editing => {}
            Progress::Asking => return true,
            Progress::Saving(_) | Progress::Leaving => return false,
        }
        if !self.is_dirty(cx) {
            return false;
        }
        self.progress = Progress::Asking;
        let dialog = cx.entity().downgrade();
        confirm::unsaved_changes(TITLE, window, cx, move |choice, window, cx| {
            dialog
                .update(cx, |dialog, cx| match choice {
                    UnsavedChoice::Save => dialog.save(next.clone(), window, cx),
                    UnsavedChoice::Discard => {
                        dialog.progress = Progress::Leaving;
                        cx.emit(EditGroupEvent::Discard(next.clone()));
                    }
                    UnsavedChoice::Cancel => dialog.progress = Progress::Editing,
                })
                .ok();
        });
        true
    }

    fn is_saving(&self) -> bool {
        matches!(self.progress, Progress::Saving(_))
    }

    fn save(&mut self, next: Next, window: &mut Window, cx: &mut Context<Self>) {
        self.failure = None;
        let focused = window.focused(cx).unwrap_or_else(|| self.initial_focus(cx));
        self.progress = Progress::Saving(focused);
        window.focus(&self.focus, cx);
        cx.emit(EditGroupEvent::Save(self.choices(cx), next));
        cx.notify();
    }

    fn add(&mut self, member: Listed, cx: &mut Context<Self>) {
        if self.members.len() >= MAX_GROUP_SIZE
            || self.members.iter().any(|listed| listed.id == member.id)
        {
            return;
        }
        self.members.push(member);
        self.cast_changed(cx);
    }

    fn remove(&mut self, id: &CharacterId, cx: &mut Context<Self>) {
        if !self.can_remove() {
            return;
        }
        self.members.retain(|member| member.id != *id);
        self.cast_changed(cx);
    }

    fn cast_changed(&mut self, cx: &mut Context<Self>) {
        let members = self
            .members
            .iter()
            .map(|member| (member.id.clone(), member.name.clone()))
            .collect();
        self.settings
            .update(cx, |settings, cx| settings.set_members(members, cx));
        cx.notify();
    }

    fn header(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let close = close_button(EDIT_GROUP_CLOSE_SELECTOR, cx.theme().foreground).on_click(
            |_, window, cx| {
                window.dispatch_action(Box::new(gpui_component::dialog::Cancel), cx);
            },
        );
        h_flex()
            .flex_shrink_0()
            .gap(BAR_GAP)
            .px(BAR_PADDING_X)
            .py(BAR_PADDING_Y)
            .border_b_1()
            .border_color(cx.theme().border)
            .child(div().text_size(HEADING_SIZE).font_semibold().child(TITLE))
            .child(div().flex_1())
            .child(
                div()
                    .debug_selector(|| EDIT_GROUP_CLOSE_SELECTOR.to_owned())
                    .child(close),
            )
    }

    fn tabs(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let selected = EditTab::ALL
            .iter()
            .position(|tab| *tab == self.tab)
            .unwrap_or_default();
        div().px(BAR_PADDING_X).flex_shrink_0().child(
            TabBar::new("edit-group-tabs")
                .underline()
                .selected_index(selected)
                .on_click(cx.listener(|dialog, index: &usize, _, cx| {
                    if let Some(&tab) = EditTab::ALL.get(*index) {
                        dialog.tab = tab;
                        cx.notify();
                    }
                }))
                .children(EditTab::ALL.map(|tab| {
                    Tab::new()
                        .debug_selector(move || tab.selector().to_owned())
                        .label(tab.label())
                })),
        )
    }

    fn member_row(&self, member: &Listed, cx: &Context<Self>) -> Div {
        let id = member.id.clone();
        let selector = edit_group_remove_selector(member.id.uuid());
        let remove = labelled_button(SharedString::from(selector.clone()), None, "Remove", None)
            .ghost()
            .accessibility_label(format!("Remove {}", member.name))
            .disabled(!self.can_remove())
            .on_click(cx.listener(move |dialog, _, _, cx| dialog.remove(&id, cx)));
        self.character_row(member)
            .child(div().debug_selector(move || selector).child(remove))
    }

    fn joinable_row(&self, listed: &Listed, cx: &Context<Self>) -> Div {
        let joining = listed.clone();
        let selector = edit_group_add_selector(listed.id.uuid());
        let add = labelled_button(SharedString::from(selector.clone()), None, "Add", None)
            .ghost()
            .accessibility_label(format!("Add {}", listed.name))
            .disabled(self.members.len() >= MAX_GROUP_SIZE)
            .on_click(cx.listener(move |dialog, _, _, cx| dialog.add(joining.clone(), cx)));
        self.character_row(listed)
            .child(div().debug_selector(move || selector).child(add))
    }

    fn character_row(&self, listed: &Listed) -> Div {
        h_flex()
            .gap(ROW_GAP)
            .child(portrait(
                &listed.name,
                self.pictures.get(&listed.id).cloned(),
                PORTRAIT_WIDTH,
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(listed.name.clone()),
            )
    }

    fn cast_tab(&self, cx: &Context<Self>) -> AnyElement {
        let query = self.filter.read(cx).value().trim().to_lowercase();
        let joinable: Vec<Div> = self
            .joinable
            .iter()
            .filter(|listed| !self.members.iter().any(|member| member.id == listed.id))
            .filter(|listed| listed.name.to_lowercase().contains(&query))
            .map(|listed| self.joinable_row(listed, cx))
            .collect();
        let note = |text: &'static str| {
            div()
                .text_size(SUPPORTING_SIZE)
                .text_color(cx.theme().muted_foreground)
                .child(text)
        };
        let members = v_flex()
            .flex_1()
            .min_w_0()
            .gap(LIST_GAP)
            .child(section_label(MEMBERS_HEADING, cx))
            .child(
                div()
                    .text_size(SUPPORTING_SIZE)
                    .text_color(cx.theme().muted_foreground)
                    .child(format!(
                        "{} of {MAX_GROUP_SIZE} members",
                        self.members.len()
                    )),
            )
            .children(
                self.members
                    .iter()
                    .map(|member| self.member_row(member, cx)),
            )
            .when(!self.can_remove(), |list| list.child(note(AT_LEAST_TWO)))
            .when(self.members.len() >= MAX_GROUP_SIZE, |list| {
                list.child(note(AT_MOST_EIGHT))
            });
        let nothing_to_add = joinable.is_empty();
        let adding = v_flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .gap(LIST_GAP)
            .child(section_label(ADD_HEADING, cx))
            .child(search_field(&self.filter, FILTER_LABEL, cx))
            .child(
                v_flex()
                    .id("edit-group-joinable")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .gap(LIST_GAP)
                    .children(joinable)
                    .when(nothing_to_add, |list| list.child(note(NOTHING_TO_ADD))),
            );
        h_flex()
            .size_full()
            .items_start()
            .gap(COLUMN_GAP)
            .child(members)
            .child(adding)
            .into_any_element()
    }

    fn body(&self, cx: &Context<Self>) -> AnyElement {
        let panel = match self.tab {
            EditTab::Cast => self.cast_tab(cx),
            EditTab::Settings => self.settings.clone().into_any_element(),
        };
        div()
            .id(EDIT_GROUP_PANEL_SELECTOR)
            .debug_selector(|| EDIT_GROUP_PANEL_SELECTOR.to_owned())
            .role(Role::TabPanel)
            .aria_label(self.tab.label())
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .p(BODY_PADDING)
            .child(panel)
            .into_any_element()
    }

    fn footer(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let saving = self.is_saving();
        let cancel = labelled_button(EDIT_GROUP_CANCEL_SELECTOR, None, "Cancel", None)
            .ghost()
            .disabled(saving)
            .on_click(cx.listener(|_, _, _, cx| cx.emit(EditGroupEvent::Discard(only_close()))));
        let save = labelled_button(EDIT_GROUP_SAVE_SELECTOR, None, "Save", None)
            .primary()
            .disabled(saving)
            .on_click(cx.listener(|dialog, _, window, cx| dialog.save(only_close(), window, cx)));
        h_flex()
            .debug_selector(|| EDIT_GROUP_FOOTER_SELECTOR.to_owned())
            .flex_shrink_0()
            .gap(BAR_GAP)
            .px(BAR_PADDING_X)
            .py(BAR_PADDING_Y)
            .border_t_1()
            .border_color(cx.theme().border)
            .map(|footer| match self.error() {
                Some(reason) => footer.child(CutLine {
                    failed: true,
                    selector: EDIT_GROUP_ERROR_SELECTOR,
                    details_selector: EDIT_GROUP_ERROR_DETAILS_SELECTOR,
                    title: TITLE,
                    reason: reason.to_owned().into(),
                    report: reason.to_owned().into(),
                }),
                None => footer.child(div().flex_1()),
            })
            .child(
                div()
                    .debug_selector(|| EDIT_GROUP_CANCEL_SELECTOR.to_owned())
                    .child(cancel),
            )
            .child(
                div()
                    .debug_selector(|| EDIT_GROUP_SAVE_SELECTOR.to_owned())
                    .child(save),
            )
    }
}

fn choices(members: &[Listed], settings: &GroupSettings, cx: &App) -> GroupChoices {
    GroupChoices {
        members: members.iter().map(|member| member.id.clone()).collect(),
        talkativeness: settings.talkativeness(),
        chat_mode: settings.chat_mode(),
        scenario: settings.scenario(cx),
    }
}

impl Render for EditGroupDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let height = dialog_size(DIALOG_MINIMUM_SIZE, window, cx).height;
        let expanded = self.tab == EditTab::Settings && self.settings.read(cx).is_expanded(cx);
        v_flex()
            .id(EDIT_GROUP_SELECTOR)
            .debug_selector(|| EDIT_GROUP_SELECTOR.to_owned())
            .role(Role::Group)
            .aria_label(TITLE)
            .key_context(EDIT_GROUP_CONTEXT)
            .track_focus(&self.focus)
            .w_full()
            .h(height - DIALOG_BORDER * 2.)
            .child(self.header(cx))
            // An expanded Scenario field fills the body alone.
            .when(!expanded, |dialog| dialog.child(self.tabs(cx)))
            .child(self.body(cx))
            .child(self.footer(cx))
            .when(self.is_saving(), |dialog| {
                dialog
                    // Tab would take the focus from the dialog itself into what it shows.
                    .capture_key_down(|_, _, cx| cx.stop_propagation())
                    .child(div().absolute().inset_0().occlude())
            })
    }
}
