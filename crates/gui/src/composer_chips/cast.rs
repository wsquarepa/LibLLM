//! The Cast chip's menu, which the Character chip opens in a group: a row for each member with
//! its portrait, its talkativeness bar and the "Next likely" and "Speaking" marks, the speaker
//! mode, and Edit group…. Picking a member's row, its Edit action or F2 on it opens the member in
//! the Library's editor; the menu changes nothing itself.

use std::sync::Arc;

use adamantine_core::character::CharacterId;
use adamantine_core::group_chat::ChatMode;
use gpui::{
    AnyElement, App, Div, Image, InteractiveElement as _, IntoElement, ParentElement as _, Pixels,
    SharedString, Styled as _, WeakEntity, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit_assets::IconName as ExtraIcon;
use uuid::Uuid;

use super::menu::{
    Check, MenuRow, ROW_PADDING_X, RowInfo, SECTION_PADDING, action_row, divider, leave_for,
    muted_line,
};
use super::roles::{EditChoice, edit_action};
use super::{
    ChainTurn, ChipEvent, ChosenGroup, ComposerChips, MENU_PORTRAIT_WIDTH, NAME_LINE_HEIGHT,
    TEXT_LINES_GAP,
};
use crate::group_settings::mode_label;
use crate::keyboard::ROLE_MENU_CONTEXT;
use crate::portrait::portrait;
use crate::theme::type_scale::SECONDARY_SIZE;

/// Names the Edit group… row of the Cast menu.
pub const CAST_EDIT_GROUP_SELECTOR: &str = "cast-edit-group";
const EDIT_GROUP_LABEL: &str = "Edit group\u{2026}";
const NEXT_LIKELY: &str = "Next likely";
const SPEAKING: &str = "Speaking";
const BAR_WIDTH: Pixels = px(64.);
const BAR_HEIGHT: Pixels = px(4.);
const MARKS_GAP: Pixels = px(4.);
const MARK_PADDING_X: Pixels = px(6.);

/// Names a member's row of the Cast menu.
pub fn cast_member_selector(id: Uuid) -> String {
    format!("cast-member-{id}")
}

/// Names the "Next likely" mark on a member's row.
pub fn cast_next_likely_selector(id: Uuid) -> String {
    format!("cast-next-likely-{id}")
}

/// Names the "Speaking" mark on a member's row.
pub fn cast_speaking_selector(id: Uuid) -> String {
    format!("cast-speaking-{id}")
}

/// A member's row as the menu draws it.
#[derive(Clone)]
pub(super) struct CastRow {
    id: CharacterId,
    name: SharedString,
    talkativeness: f32,
    picture: Option<Arc<Image>>,
    next_likely: bool,
    speaking: bool,
    /// Why the member's card cannot be read, which leaves it nothing to edit.
    problem: Option<SharedString>,
}

impl CastRow {
    pub(super) fn info(&self) -> RowInfo {
        let mut announced = format!(
            "{}, talkativeness {}%",
            self.name,
            (self.talkativeness * 100.).round()
        );
        for (marked, mark) in [(self.next_likely, NEXT_LIKELY), (self.speaking, SPEAKING)] {
            if marked {
                announced.push_str(", ");
                announced.push_str(&mark.to_lowercase());
            }
        }
        RowInfo {
            label: self.name.clone(),
            announced: Some(announced.into()),
            pickable: self.problem.is_none(),
        }
    }

    /// What picking the row reports: the member's editor, unless its card cannot be read.
    pub(super) fn event(&self) -> Option<ChipEvent> {
        self.problem
            .is_none()
            .then(|| ChipEvent::EditStoredCharacter(self.id.clone()))
    }
}

impl ComposerChips {
    /// The open group's members as the Cast menu lists them, in cast order.
    pub(super) fn cast_rows(&self, group: &ChosenGroup) -> Vec<CastRow> {
        group
            .cast
            .iter()
            .map(|member| CastRow {
                id: member.id.clone(),
                name: member.name.clone().into(),
                talkativeness: member.talkativeness,
                picture: self.pictures.characters.get(&member.id).cloned(),
                next_likely: self.chain == ChainTurn::Idle
                    && group.next_likely.as_ref() == Some(&member.id),
                speaking: matches!(
                    &self.chain,
                    ChainTurn::Running { speaking: Some(speaking) } if *speaking == member.id
                ),
                problem: self
                    .characters
                    .iter()
                    .find(|entry| entry.id == member.id)
                    .and_then(|entry| entry.problem.clone())
                    .map(Into::into),
            })
            .collect()
    }
}

/// The menu's rows, one per member.
pub(super) fn rows(cast: &[CastRow], chips: &WeakEntity<ComposerChips>, cx: &App) -> Vec<MenuRow> {
    cast.iter().map(|member| row(member, chips, cx)).collect()
}

fn row(member: &CastRow, chips: &WeakEntity<ComposerChips>, cx: &App) -> MenuRow {
    let uuid = member.id.uuid();
    let marks = h_flex()
        .flex_shrink_0()
        .gap(MARKS_GAP)
        .when(member.next_likely, |marks| {
            marks.child(mark(cast_next_likely_selector(uuid), NEXT_LIKELY, cx))
        })
        .when(member.speaking, |marks| {
            marks.child(mark(cast_speaking_selector(uuid), SPEAKING, cx))
        });
    MenuRow {
        info: member.info(),
        check: Check::Unchecked,
        boxed: false,
        selector: cast_member_selector(uuid),
        content: [
            portrait(&member.name, member.picture.clone(), MENU_PORTRAIT_WIDTH).into_any_element(),
            name_and_bar(member, cx).into_any_element(),
            marks.into_any_element(),
        ]
        .into_iter()
        .chain(
            member
                .problem
                .is_none()
                .then(|| edit_action(member.id.clone(), &member.name, chips, cx)),
        )
        .collect(),
    }
}

/// The member's name over a bar as long as its talkativeness.
fn name_and_bar(member: &CastRow, cx: &App) -> Div {
    let theme = cx.theme();
    v_flex()
        .flex_1()
        .min_w_0()
        .gap(TEXT_LINES_GAP)
        .child(
            div()
                .truncate()
                .text_size(theme.font_size)
                .line_height(NAME_LINE_HEIGHT)
                .child(member.name.clone()),
        )
        .child(
            div()
                .w(BAR_WIDTH)
                .h(BAR_HEIGHT)
                .rounded_full()
                .bg(theme.muted)
                .child(
                    div()
                        .h_full()
                        .w(BAR_WIDTH * member.talkativeness.clamp(0., 1.))
                        .rounded_full()
                        .bg(theme.primary),
                ),
        )
}

fn mark(selector: String, text: &'static str, cx: &App) -> Div {
    div()
        .debug_selector(move || selector)
        .px(MARK_PADDING_X)
        .rounded_full()
        .bg(cx.theme().accent)
        .text_size(SECONDARY_SIZE)
        .child(text)
}

/// The speaker mode and the Edit group… row under the members.
pub(super) fn below_rows(
    chat_mode: ChatMode,
    chips: &WeakEntity<ComposerChips>,
    cx: &App,
) -> Vec<AnyElement> {
    let mode = div()
        .px(ROW_PADDING_X)
        .py(SECTION_PADDING)
        .child(muted_line(
            format!("Speaker mode: {}", mode_label(chat_mode)).into(),
            cx,
        ));
    [divider(cx).into_any_element(), mode.into_any_element()]
        .into_iter()
        .chain([action_row(
            CAST_EDIT_GROUP_SELECTOR,
            ExtraIcon::Pencil,
            EDIT_GROUP_LABEL,
            ChipEvent::EditGroup,
            chips,
            cx,
        )])
        .collect()
}

/// Adds F2, which edits the highlighted member, to the Cast menu.
pub(super) fn with_actions(
    menu: Div,
    chips: &WeakEntity<ComposerChips>,
) -> impl IntoElement + use<> {
    let editing = chips.clone();
    div()
        .key_context(ROLE_MENU_CONTEXT)
        .on_action(move |_: &EditChoice, window: &mut Window, cx: &mut App| {
            let event = editing
                .update(cx, |chips, _| chips.highlighted_cast_edit())
                .ok()
                .flatten();
            if let Some(event) = event {
                leave_for(&editing, event, window, cx);
            }
        })
        .child(menu)
}

impl ComposerChips {
    fn highlighted_cast_edit(&self) -> Option<ChipEvent> {
        let row = self.menu.as_ref()?.state.highlighted?;
        let group = self.cast_menu_group()?;
        self.cast_rows(group).get(row)?.event()
    }
}
