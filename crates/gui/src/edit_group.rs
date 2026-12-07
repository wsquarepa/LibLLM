//! Edit group…: a modal that changes an existing group, sized like the new-chat wizard. Its Cast
//! tab adds members up to eight and removes them down to two; its Settings tab holds the group's
//! [`GroupSettings`]. It has no persona control, because a group's persona is fixed when it is
//! created.
//!
//! The view owns the choices and reports Save and Cancel as an `EditGroupEvent`.
//! [`AppView`](crate::app_view::AppView) reads the stored group into it, stores what Save asks for
//! and closes it. Nothing is stored before Save, so Cancel leaves the stored values, which the
//! dialog opens with the next time.

use std::collections::HashMap;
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

use crate::confirm::{self, UnsavedChoice};
use crate::detail_panel::section_label;
use crate::dialog_controls::{
    DIALOG_BORDER, close_button, dialog_size, labelled_button, search_field,
};
use crate::group_settings::GroupSettings;
use crate::new_chat::DIALOG_MINIMUM_SIZE;
use crate::portrait::portrait;
use crate::theme::type_scale::{HEADING_SIZE, SUPPORTING_SIZE};

pub const EDIT_GROUP_SELECTOR: &str = "edit-group";
pub const EDIT_GROUP_CAST_TAB_SELECTOR: &str = "edit-group-cast-tab";
pub const EDIT_GROUP_SETTINGS_TAB_SELECTOR: &str = "edit-group-settings-tab";
pub const EDIT_GROUP_SAVE_SELECTOR: &str = "edit-group-save";
pub const EDIT_GROUP_CANCEL_SELECTOR: &str = "edit-group-cancel";
pub const EDIT_GROUP_CLOSE_SELECTOR: &str = "edit-group-close";
pub const EDIT_GROUP_ERROR_SELECTOR: &str = "edit-group-error";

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

pub(crate) enum EditGroupEvent {
    /// Answered by closing the dialog, or by [`EditGroupDialog::fail`].
    Save(GroupChoices),
    /// The choices are dropped and the dialog closes.
    Cancel,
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

/// The stored group, once read.
struct Loaded {
    /// Every character that can join: the readable stored cards, in the Library's order.
    joinable: Vec<Listed>,
    pictures: HashMap<CharacterId, Arc<Image>>,
    /// What the dialog opened with, which Escape compares against before closing.
    opening: GroupChoices,
}

pub struct EditGroupDialog {
    tab: EditTab,
    /// `None` while the group is read, and the reason when it cannot be.
    loaded: Option<Result<Loaded, SharedString>>,
    /// In cast order.
    members: Vec<Listed>,
    settings: Entity<GroupSettings>,
    filter: Entity<InputState>,
    /// Why the last Save failed.
    failure: Option<SharedString>,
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
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let settings = cx.new(|cx| GroupSettings::new(window, cx));
        // The tab lays itself out around the settings, whose Scenario field can expand.
        let settings_changed = cx.observe(&settings, |_, _, cx| cx.notify());
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder(FILTER_LABEL));
        let filtering = cx.subscribe(&filter, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        Self {
            tab: EditTab::Cast,
            loaded: None,
            members: Vec::new(),
            settings,
            filter,
            failure: None,
            focus: cx.focus_handle(),
            _subscriptions: [settings_changed, filtering],
        }
    }

    /// Shows the stored group, or why it could not be read.
    pub(crate) fn load(
        &mut self,
        stored: anyhow::Result<StoredGroup>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let stored = match stored {
            Ok(stored) => stored,
            Err(error) => {
                self.loaded = Some(Err(format!("{error:#}").into()));
                cx.notify();
                return;
            }
        };
        self.members = stored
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
        self.settings.update(cx, |settings, cx| {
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
        self.loaded = Some(Ok(Loaded {
            joinable,
            pictures: stored.pictures,
            opening: self.choices(cx),
        }));
        cx.notify();
    }

    /// Whether the stored group, or the reason it cannot be read, has arrived.
    pub fn is_loaded(&self) -> bool {
        self.loaded.is_some()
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

    /// Why the group could not be read or the last Save failed.
    pub fn error(&self) -> Option<&str> {
        match &self.loaded {
            Some(Err(reason)) => Some(reason),
            _ => self.failure.as_deref(),
        }
    }

    pub(crate) fn fail(&mut self, message: String, cx: &mut Context<Self>) {
        self.failure = Some(message.into());
        cx.notify();
    }

    /// The control the dialog starts on.
    pub(crate) fn initial_focus(&self, cx: &App) -> FocusHandle {
        self.filter.read(cx).focus_handle(cx)
    }

    fn choices(&self, cx: &App) -> GroupChoices {
        let settings = self.settings.read(cx);
        GroupChoices {
            members: self.members(),
            talkativeness: settings.talkativeness(),
            chat_mode: settings.chat_mode(),
            scenario: settings.scenario(cx),
        }
    }

    /// Whether anything differs from what the dialog opened with.
    fn is_dirty(&self, cx: &App) -> bool {
        match &self.loaded {
            Some(Ok(loaded)) => self.choices(cx) != loaded.opening,
            _ => false,
        }
    }

    /// Escape or the close button: closes a dialog with nothing changed, and otherwise asks
    /// whether to save the changes first. Returns whether the dialog may close now.
    pub(crate) fn dismissed(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.is_dirty(cx) {
            return true;
        }
        let dialog = cx.entity().downgrade();
        confirm::unsaved_changes(TITLE, window, cx, move |choice, _, cx| {
            dialog
                .update(cx, |dialog, cx| match choice {
                    UnsavedChoice::Save => dialog.save(cx),
                    UnsavedChoice::Discard => cx.emit(EditGroupEvent::Cancel),
                    UnsavedChoice::Cancel => {}
                })
                .ok();
        });
        false
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.loaded, Some(Ok(_))) {
            return;
        }
        self.failure = None;
        cx.emit(EditGroupEvent::Save(self.choices(cx)));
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

    fn picture(&self, id: &CharacterId) -> Option<Arc<Image>> {
        match &self.loaded {
            Some(Ok(loaded)) => loaded.pictures.get(id).cloned(),
            _ => None,
        }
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
                self.picture(&listed.id),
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

    fn cast_tab(&self, loaded: &Loaded, cx: &Context<Self>) -> AnyElement {
        let query = self.filter.read(cx).value().trim().to_lowercase();
        let joinable: Vec<Div> = loaded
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
        let Some(Ok(loaded)) = &self.loaded else {
            return div().into_any_element();
        };
        let panel = match self.tab {
            EditTab::Cast => self.cast_tab(loaded, cx),
            EditTab::Settings => self.settings.clone().into_any_element(),
        };
        div()
            .id("edit-group-panel")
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
        let cancel = labelled_button(EDIT_GROUP_CANCEL_SELECTOR, None, "Cancel", None)
            .ghost()
            .on_click(cx.listener(|_, _, _, cx| cx.emit(EditGroupEvent::Cancel)));
        let save = labelled_button(EDIT_GROUP_SAVE_SELECTOR, None, "Save", None)
            .primary()
            .disabled(!matches!(self.loaded, Some(Ok(_))))
            .on_click(cx.listener(|dialog, _, _, cx| dialog.save(cx)));
        h_flex()
            .flex_shrink_0()
            .gap(BAR_GAP)
            .px(BAR_PADDING_X)
            .py(BAR_PADDING_Y)
            .border_t_1()
            .border_color(cx.theme().border)
            .child(div().flex_1())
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

impl Render for EditGroupDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let height = dialog_size(DIALOG_MINIMUM_SIZE, window, cx).height;
        let expanded = self.tab == EditTab::Settings && self.settings.read(cx).is_expanded(cx);
        v_flex()
            .id(EDIT_GROUP_SELECTOR)
            .debug_selector(|| EDIT_GROUP_SELECTOR.to_owned())
            .role(Role::Group)
            .aria_label(TITLE)
            .track_focus(&self.focus)
            .w_full()
            .h(height - DIALOG_BORDER * 2.)
            .child(self.header(cx))
            // An expanded Scenario field fills the body alone.
            .when(!expanded, |dialog| dialog.child(self.tabs(cx)))
            .child(self.body(cx))
            .children(self.error().map(|error| {
                div()
                    .id(EDIT_GROUP_ERROR_SELECTOR)
                    .debug_selector(|| EDIT_GROUP_ERROR_SELECTOR.to_owned())
                    .role(Role::Alert)
                    .flex_shrink_0()
                    .px(BAR_PADDING_X)
                    .pb(BAR_GAP)
                    .text_size(SUPPORTING_SIZE)
                    .text_color(cx.theme().danger)
                    .child(error.to_owned())
            }))
            .child(self.footer(cx))
    }
}
