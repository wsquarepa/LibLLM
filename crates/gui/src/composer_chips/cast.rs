//! The Cast chip's menu, which the Character chip opens in a group: a row for each member with
//! its portrait, its talkativeness bar and the "Next likely" and "Speaking" marks, the speaker
//! mode, and Edit group…. Picking a member's row, or F2 on it, opens the member in the Library's
//! editor; the menu changes nothing itself. The rows carry no Edit action, which would only repeat
//! the pick.

use adamantine_app::sessions::NextSpeaker;
use adamantine_core::group_chat::ChatMode;
use gpui::{
    AnyElement, App, Div, InteractiveElement as _, IntoElement as _, ParentElement as _, Pixels,
    SharedString, Styled as _, WeakEntity, div, px,
};
use gpui_component::{ActiveTheme as _, v_flex};
use gpui_kit_assets::IconName as ExtraIcon;
use uuid::Uuid;

use super::menu::{
    Footer, Mark, Menu, Picture, ROW_PADDING_X, Row, RowAction, SECTION_PADDING, SecondLine,
    action_row, divider, muted_line,
};
use super::{
    CastMember, ChainTurn, ChipEvent, ChosenGroup, ComposerChips, NAME_LINE_HEIGHT, Roles,
    TEXT_LINES_GAP,
};
use crate::group_settings::mode_label;
use crate::theme::type_scale::SECONDARY_SIZE;

/// Names the Edit group… row of the Cast menu.
pub const CAST_EDIT_GROUP_SELECTOR: &str = "cast-edit-group";
const EDIT_GROUP_LABEL: &str = "Edit group\u{2026}";
const BAR_WIDTH: Pixels = px(64.);
const BAR_HEIGHT: Pixels = px(4.);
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

/// One row per member, in cast order, marked by where the turn `chain` is. Picking a row and F2 on
/// it both open the member's editor, unless its card cannot be read. A cast of at most eight goes
/// without a filter.
pub(super) fn menu(group: &ChosenGroup, roles: &Roles, chain: &ChainTurn) -> Menu {
    let row = |member: &CastMember| {
        let uuid = member.id.uuid();
        let (mark, said) = match chain {
            ChainTurn::Idle if group.next_speaker == NextSpeaker::Likely(member.id.clone()) => {
                (Mark::NextLikely(uuid), ", next likely")
            }
            ChainTurn::Running {
                speaking: Some(speaking),
            } if *speaking == member.id => (Mark::Speaking(uuid), ", speaking"),
            ChainTurn::Idle | ChainTurn::Running { .. } => (Mark::Unmarked, ""),
        };
        let unreadable = roles
            .characters
            .iter()
            .any(|entry| entry.id == member.id && entry.problem.is_some());
        let editor = (!unreadable).then(|| ChipEvent::EditStoredCharacter(member.id.clone()));
        Row {
            selector: cast_member_selector(uuid),
            label: member.name.clone().into(),
            announced: Some(
                format!(
                    "{}, talkativeness {}%{said}",
                    member.name,
                    (member.talkativeness * 100.).round()
                )
                .into(),
            ),
            picture: Some(Picture(roles.pictures.characters.get(&member.id).cloned())),
            second: Some(SecondLine::Talkativeness(member.talkativeness)),
            mark: Some(mark),
            pick: editor.clone(),
            edit: editor.map(|event| RowAction {
                button: None,
                event,
            }),
            ..Row::default()
        }
    };
    Menu {
        heading: "CAST",
        filter: None,
        multi_select: false,
        rows: group.cast.iter().map(row).collect(),
        new: None,
        footer: Footer::SpeakerMode(group.chat_mode),
    }
}

/// A member's name over a bar as long as its talkativeness.
pub(super) fn name_and_bar(name: SharedString, talkativeness: f32, cx: &App) -> Div {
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
                .child(name),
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
                        .w(BAR_WIDTH * talkativeness.clamp(0., 1.))
                        .rounded_full()
                        .bg(theme.primary),
                ),
        )
}

pub(super) fn next_likely_mark(member: Uuid, cx: &App) -> Div {
    mark(cast_next_likely_selector(member), "Next likely", cx)
}

pub(super) fn speaking_mark(member: Uuid, cx: &App) -> Div {
    mark(cast_speaking_selector(member), "Speaking", cx)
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
pub(super) fn footer(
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
    let edit_group = action_row(
        CAST_EDIT_GROUP_SELECTOR,
        ExtraIcon::Pencil,
        EDIT_GROUP_LABEL,
        ChipEvent::EditGroup,
        chips,
        cx,
    );
    vec![
        divider(cx).into_any_element(),
        mode.into_any_element(),
        edit_group,
    ]
}
