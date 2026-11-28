//! The virtualized grid of portrait cards with its keyboard cursor and name filter. The Library
//! and the new-chat wizard both show their cards through it, as a [`CardGridHost`].

use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use adamantine_app::characters::LibraryEntry;
use gpui::{
    App, Context, FocusHandle, Image, Pixels, Render, Role, ScrollStrategy, SharedString, Window,
    div, prelude::*, px, size,
};
use gpui_component::{
    ActiveTheme as _, Icon, IconName, StyledExt as _, VirtualListScrollHandle, h_flex, v_flex,
    v_virtual_list,
};

use super::{
    CardKind, CursorDown, CursorLeft, CursorRight, CursorUp, EMPTY_SELECTOR, GAP, OpenCard,
    PictureRequest, PictureTarget, card_label, chat_count_label,
};
use crate::keyboard::CARD_GRID_CONTEXT;
use crate::portrait::portrait;
use crate::theme;

const CARD_WIDTH: Pixels = px(116.);
/// The name and chat count under a card's portrait.
const CAPTION_HEIGHT: Pixels = px(44.);
/// The inset the focus ring reserves on each side of the grid and of a card.
const RING: Pixels = px(2.);

#[derive(Clone, Copy)]
enum Move {
    Left,
    Right,
    Up,
    Down,
}

/// Where the cursor goes among `count` cards in rows of `columns`. The first move places it on
/// the first card. It stops at the grid's edges; moving down into a shorter last row lands on
/// that row's last card.
fn moved(cursor: Option<usize>, movement: Move, count: usize, columns: usize) -> Option<usize> {
    let last = count.checked_sub(1)?;
    let Some(at) = cursor else {
        return Some(0);
    };
    Some(match movement {
        Move::Left => at.saturating_sub(1),
        Move::Right => (at + 1).min(last),
        Move::Up => at.checked_sub(columns).unwrap_or(at),
        Move::Down if at / columns < last / columns => (at + columns).min(last),
        Move::Down => at,
    })
}

/// Positions of the entries whose name contains `query`, ignoring case.
pub(crate) fn matching_positions(entries: &[LibraryEntry], query: &str) -> Vec<usize> {
    let query = query.to_lowercase();
    entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| entry.name.to_lowercase().contains(&query))
        .map(|(position, _)| position)
        .collect()
}

/// What a grid keeps between frames: the entries the filter kept, the keyboard cursor and the
/// pictures it asked for. The entries themselves stay with the host.
pub(crate) struct CardGrid {
    /// Positions in the host's entries of those listed.
    filtered: Vec<usize>,
    /// The cursor's position among the listed cards.
    cursor: Option<usize>,
    /// An entry is present once its picture was asked for, and holds it once it arrived.
    pictures: HashMap<PictureTarget, Option<Arc<Image>>>,
    focus: FocusHandle,
    scroll: VirtualListScrollHandle,
}

impl CardGrid {
    pub(crate) fn new(cx: &mut App) -> Self {
        Self {
            filtered: Vec::new(),
            cursor: None,
            pictures: HashMap::new(),
            focus: cx.focus_handle(),
            scroll: VirtualListScrollHandle::new(),
        }
    }

    pub(crate) fn focus(&self) -> &FocusHandle {
        &self.focus
    }

    /// Moves or removes the cursor, which the host does through
    /// [`CardGridHost::set_card_cursor`] so that what follows the cursor follows.
    pub(crate) fn place_cursor(&mut self, cursor: Option<usize>) {
        self.cursor = cursor;
    }

    /// Lists the entries at `positions`, scrolled to the top.
    pub(crate) fn list(&mut self, positions: Vec<usize>) {
        self.filtered = positions;
        self.scroll.base_handle().set_offset(gpui::Point::default());
    }

    /// The entry of the card at `position` among the listed ones.
    pub(crate) fn entry<'a>(
        &self,
        entries: &'a [LibraryEntry],
        position: usize,
    ) -> Option<&'a LibraryEntry> {
        entries.get(*self.filtered.get(position)?)
    }

    /// The accessible labels of the listed cards, in order.
    pub(crate) fn labels(&self, entries: &[LibraryEntry]) -> Vec<String> {
        (0..self.filtered.len())
            .filter_map(|position| self.entry(entries, position))
            .map(card_label)
            .collect()
    }

    pub(crate) fn picture(&self, kind: CardKind, slug: &str) -> Option<&Arc<Image>> {
        self.pictures
            .get(&PictureTarget {
                kind,
                slug: slug.to_owned(),
            })?
            .as_ref()
    }

    /// Records a picture read for a request, and says whether it is the one now shown. A
    /// picture that arrived in the meantime, from a change, is newer and is kept.
    pub(crate) fn show_loaded_picture(
        &mut self,
        target: PictureTarget,
        picture: Option<Arc<Image>>,
    ) -> bool {
        let shown = self.pictures.entry(target).or_default();
        if shown.is_some() {
            return false;
        }
        *shown = picture;
        true
    }

    pub(crate) fn replace_picture(&mut self, target: PictureTarget, picture: Option<Arc<Image>>) {
        self.pictures.insert(target, picture);
    }
}

/// A view that shows a [`CardGrid`] over its own entries.
pub(crate) trait CardGridHost: Render {
    fn card_grid(&self) -> &CardGrid;

    fn card_grid_mut(&mut self) -> &mut CardGrid;

    /// The entries the grid draws from, `None` while they load, or why they cannot be read.
    fn stored_cards(&self) -> Option<Result<&[LibraryEntry], &str>>;

    /// Names an object's card so headless tests can find it.
    fn card_element_selector(&self, kind: CardKind, slug: &str) -> String;

    /// In a grid that selects apart from its cursor, whether the object is selected. `None`
    /// makes the card at the cursor the selected one.
    fn card_mark(&self, _slug: &str) -> Option<bool> {
        None
    }

    fn set_card_cursor(&mut self, cursor: Option<usize>, cx: &mut Context<Self>);

    /// The user activated the card at `position`, with Enter or a click. `narrow` is whether
    /// the grid was drawn in a narrow layout.
    fn open_card(
        &mut self,
        position: usize,
        narrow: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    );

    /// Reads these pictures and hands each to [`CardGrid::show_loaded_picture`].
    fn load_card_pictures(&mut self, requests: Vec<PictureRequest>, cx: &mut Context<Self>);

    fn listed_cards(&self) -> &[LibraryEntry] {
        self.stored_cards().and_then(Result::ok).unwrap_or_default()
    }

    /// The entry of the card at the cursor.
    fn cursor_card(&self) -> Option<&LibraryEntry> {
        let grid = self.card_grid();
        grid.entry(self.listed_cards(), grid.cursor?)
    }
}

fn move_cursor<H: CardGridHost>(host: &mut H, movement: Move, columns: usize, cx: &mut Context<H>) {
    let grid = host.card_grid();
    let Some(position) = moved(grid.cursor, movement, grid.filtered.len(), columns) else {
        return;
    };
    host.set_card_cursor(Some(position), cx);
    host.card_grid()
        .scroll
        .scroll_to_item(position / columns, ScrollStrategy::Nearest);
    cx.notify();
}

/// Asks once for the pictures of the cards at `positions`.
fn request_pictures<H: CardGridHost>(
    host: &mut H,
    kind: CardKind,
    positions: Range<usize>,
    cx: &mut Context<H>,
) {
    let grid = host.card_grid();
    let entries = host.listed_cards();
    let requests: Vec<PictureRequest> = positions
        .filter_map(|position| grid.entry(entries, position))
        .filter_map(|entry| {
            Some(PictureRequest {
                key: entry.picture_key.clone()?,
                target: PictureTarget {
                    kind,
                    slug: entry.slug.clone(),
                },
            })
        })
        .filter(|request| !grid.pictures.contains_key(&request.target))
        .collect();
    if requests.is_empty() {
        return;
    }
    for request in &requests {
        host.card_grid_mut()
            .pictures
            .insert(request.target.clone(), None);
    }
    host.load_card_pictures(requests, cx);
}

/// The host's cards of `cards`, in as many columns as `width` holds.
pub(crate) fn render_card_grid<H: CardGridHost>(
    host: &H,
    cards: CardKind,
    width: Pixels,
    narrow: bool,
    cx: &Context<H>,
) -> impl IntoElement + use<H> {
    let width = (width - RING * 2.).max(px(0.));
    let card_width = width.min(CARD_WIDTH);
    let columns = (((width + GAP) / (card_width + GAP)).floor() as usize).max(1);
    let state = host.card_grid();
    let rows = state.filtered.len().div_ceil(columns);
    let grid = div()
        .id("card-grid")
        .key_context(CARD_GRID_CONTEXT)
        .track_focus(&state.focus.clone().tab_stop(!state.filtered.is_empty()))
        .role(Role::Grid)
        .aria_label(cards.kind().label())
        .aria_column_count(columns)
        .aria_row_count(rows)
        .w_full()
        .flex_1()
        .min_h_0()
        .map(|grid| theme::focus_ring(grid, false, cx))
        .focus(|style| theme::focus_ring(style, true, cx))
        .on_action(cx.listener(move |host: &mut H, _: &CursorLeft, _, cx| {
            move_cursor(host, Move::Left, columns, cx);
        }))
        .on_action(cx.listener(move |host: &mut H, _: &CursorRight, _, cx| {
            move_cursor(host, Move::Right, columns, cx);
        }))
        .on_action(cx.listener(move |host: &mut H, _: &CursorUp, _, cx| {
            move_cursor(host, Move::Up, columns, cx);
        }))
        .on_action(cx.listener(move |host: &mut H, _: &CursorDown, _, cx| {
            move_cursor(host, Move::Down, columns, cx);
        }))
        .on_action(cx.listener(move |host: &mut H, _: &OpenCard, window, cx| {
            let position = host.card_grid().cursor.unwrap_or(0);
            host.open_card(position, narrow, window, cx);
        }));

    if let Some(status) = status(host, cards) {
        return grid.child(
            div()
                .debug_selector(|| EMPTY_SELECTOR.to_owned())
                .text_color(cx.theme().muted_foreground)
                .child(status),
        );
    }

    let row_height = card_height(card_width) + GAP;
    grid.child(
        v_virtual_list(
            cx.entity(),
            "card-rows",
            Rc::new(vec![size(width, row_height); rows]),
            move |host: &mut H, visible, _, cx| {
                let count = host.card_grid().filtered.len();
                request_pictures(
                    host,
                    cards,
                    visible.start * columns..(visible.end * columns).min(count),
                    cx,
                );
                visible
                    .map(|row| {
                        let start = row * columns;
                        let end = (start + columns).min(count);
                        h_flex()
                            .id(("card-row", row))
                            .role(Role::Row)
                            .items_start()
                            .gap(GAP)
                            .h(row_height)
                            .children((start..end).filter_map(|position| {
                                card(host, cards, position, card_width, narrow, cx)
                            }))
                    })
                    .collect()
            },
        )
        .track_scroll(&state.scroll),
    )
}

/// The line the grid shows instead of cards.
fn status<H: CardGridHost>(host: &H, cards: CardKind) -> Option<SharedString> {
    match host.stored_cards() {
        None => Some("Loading the Library\u{2026}".into()),
        Some(Err(error)) => Some(format!("The Library could not be read: {error}").into()),
        Some(Ok([])) => Some(cards.empty_label().into()),
        Some(Ok(_)) if host.card_grid().filtered.is_empty() => Some("No matches".into()),
        Some(Ok(_)) => None,
    }
}

fn card<H: CardGridHost>(
    host: &H,
    cards: CardKind,
    position: usize,
    width: Pixels,
    narrow: bool,
    cx: &Context<H>,
) -> Option<impl IntoElement + use<H>> {
    let grid = host.card_grid();
    let entry = grid.entry(host.listed_cards(), position)?;
    let at_cursor = grid.cursor == Some(position);
    let mark = host.card_mark(&entry.slug);
    let selector = host.card_element_selector(cards, &entry.slug);
    let picture = grid.picture(cards, &entry.slug).cloned();
    Some(
        v_flex()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector)
            .role(Role::GridCell)
            .aria_label(card_label(entry))
            .aria_selected(mark.unwrap_or(at_cursor))
            .w(width)
            .h(card_height(width))
            .flex_shrink_0()
            .overflow_hidden()
            .rounded(cx.theme().radius)
            .cursor_pointer()
            .map(|card| theme::focus_ring(card, at_cursor, cx))
            .when(at_cursor, |card| card.bg(cx.theme().accent))
            .hover(|card| card.bg(cx.theme().accent))
            .child(
                div()
                    .relative()
                    .child(portrait(&entry.name, picture, width - RING * 2.))
                    .when(mark == Some(true), |face| face.child(check_badge(cx))),
            )
            .child(
                div()
                    .px_1()
                    .text_sm()
                    .truncate()
                    .font_medium()
                    .child(entry.name.clone()),
            )
            .child(
                div()
                    .px_1()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(chat_count_label(entry.chat_count)),
            )
            .on_click(cx.listener(move |host: &mut H, _, window, cx| {
                host.open_card(position, narrow, window, cx);
            })),
    )
}

/// The check on a selected card's portrait.
fn check_badge(cx: &App) -> impl IntoElement + use<> {
    div()
        .absolute()
        .top_1()
        .right_1()
        .p_1()
        .rounded_full()
        .bg(cx.theme().primary)
        .text_color(cx.theme().primary_foreground)
        .child(Icon::new(IconName::Check))
}

fn card_height(width: Pixels) -> Pixels {
    (width - RING * 2.) * 1.5 + CAPTION_HEIGHT + RING * 2.
}

#[cfg(test)]
mod tests {
    use super::{Move, moved};

    #[test]
    fn the_grid_cursor_stops_at_edges_and_reaches_a_short_last_row() {
        // Seven cards in rows of three: 0 1 2 / 3 4 5 / 6.
        let cases = [
            (None, Move::Down, Some(0)),
            (Some(0), Move::Left, Some(0)),
            (Some(6), Move::Right, Some(6)),
            (Some(2), Move::Right, Some(3)),
            (Some(2), Move::Up, Some(2)),
            (Some(4), Move::Up, Some(1)),
            (Some(1), Move::Down, Some(4)),
            (Some(5), Move::Down, Some(6)),
            (Some(6), Move::Down, Some(6)),
        ];
        for (cursor, movement, expected) in cases {
            assert_eq!(moved(cursor, movement, 7, 3), expected, "from {cursor:?}");
        }
        assert_eq!(moved(None, Move::Down, 0, 3), None);
    }
}
