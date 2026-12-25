//! The virtualized grid of portrait cards with its keyboard cursor and name filter. The Library
//! and the new-chat wizard both show their cards through it, as a [`CardGridHost`].

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use adamantine_app::characters::LibraryEntry;
use gpui::{
    App, ClickEvent, Context, FocusHandle, Image, MouseButton, MouseDownEvent, Pixels, Point,
    Render, Role, ScrollStrategy, SharedString, Window, div, point, prelude::*, px, size,
};
use gpui_component::{ActiveTheme as _, VirtualListScrollHandle, h_flex, v_virtual_list};

use super::{
    CardKind, CursorDown, CursorLeft, CursorRight, CursorUp, EMPTY_SELECTOR, GAP, OpenCard,
    PictureRequest, ShowItemMenu, card_label,
};
use crate::cut_text::kept_cut;
use crate::keyboard::{CARD_GRID_CONTEXT, PickCard};
use crate::portrait::{Face, PortraitId};
use crate::portrait_card::{self, CardState, portrait_card};
use crate::theme;
use crate::tooltip::tooltipped;

/// How a view lays out a list and the details of what it selects.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Layout {
    /// The details stand beside the list.
    Wide,
    /// The list stands alone. The Library shows the details in its place, the picker of a new
    /// session not at all.
    Narrow,
}

/// The inset the focus ring reserves on each side of the grid.
pub(crate) const RING: Pixels = px(2.);

#[derive(Clone, Copy)]
enum CardMove {
    Left,
    Right,
    Up,
    Down,
}

/// Where the cursor goes among `count` cards in rows of `columns`. The first move places it on
/// the first card. It stops at the grid's edges; moving down into a shorter last row lands on
/// that row's last card.
fn moved(cursor: Option<usize>, movement: CardMove, count: usize, columns: usize) -> Option<usize> {
    let last = count.checked_sub(1)?;
    let Some(at) = cursor else {
        return Some(0);
    };
    Some(match movement {
        CardMove::Left => at.saturating_sub(1),
        CardMove::Right => (at + 1).min(last),
        CardMove::Up => at.checked_sub(columns).unwrap_or(at),
        CardMove::Down if at / columns < last / columns => (at + columns).min(last),
        CardMove::Down => at,
    })
}

/// How many cards of `card_width`, [`GAP`] apart, a row of `width` holds. A row holds at least
/// one.
fn column_count(width: Pixels, card_width: Pixels) -> usize {
    (((width + GAP) / (card_width + GAP)).floor() as usize).max(1)
}

/// The width of each of the `columns` cards that fill a row of `width`, [`GAP`] apart, in whole
/// pixels so that no card is drawn between two.
fn shared_width(width: Pixels, columns: usize) -> Pixels {
    ((width - GAP * (columns - 1) as f32) / columns as f32).floor()
}

/// Whether `name` contains `query`, ignoring case.
pub(crate) fn name_matches(name: &str, query: &str) -> bool {
    name.to_lowercase().contains(&query.to_lowercase())
}

/// Positions of the entries whose name [matches](name_matches) `query`.
pub(crate) fn matching_positions<Id>(entries: &[LibraryEntry<Id>], query: &str) -> Vec<usize> {
    entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| name_matches(&entry.name, query))
        .map(|(position, _)| position)
        .collect()
}

/// A picture a grid asked for.
struct AskedPicture {
    /// The stored content key it was asked for by.
    key: String,
    answer: Answer,
}

/// What became of the read of a picture asked for.
enum Answer {
    Reading,
    /// `None` is a picture that cannot be read.
    Read(Option<Arc<Image>>),
}

/// What a grid keeps between frames: the entries the filter kept, the keyboard cursor and the
/// pictures it asked for. The entries themselves stay with the host.
pub(crate) struct CardGrid {
    /// Positions in the host's entries of those listed.
    filtered: Vec<usize>,
    /// The cursor's position among the listed cards.
    cursor: Option<usize>,
    pictures: HashMap<PortraitId, AskedPicture>,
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

    /// The cursor's position among the listed cards.
    pub(crate) fn cursor(&self) -> Option<usize> {
        self.cursor
    }

    /// Moves or removes the cursor, which the host does through
    /// [`CardGridHost::set_card_cursor`] so that what follows the cursor follows.
    pub(crate) fn place_cursor(&mut self, cursor: Option<usize>) {
        self.cursor = cursor;
    }

    /// Whether the grid lists no cards.
    pub(crate) fn is_empty(&self) -> bool {
        self.filtered.is_empty()
    }

    /// Lists the entries at `positions`, scrolled to the top.
    pub(crate) fn list(&mut self, positions: Vec<usize>) {
        self.filtered = positions;
        self.scroll.base_handle().set_offset(gpui::Point::default());
    }

    /// The position among the listed cards of the entry `id`.
    pub(crate) fn position_of<Id: PartialEq>(
        &self,
        entries: &[LibraryEntry<Id>],
        id: &Id,
    ) -> Option<usize> {
        self.filtered
            .iter()
            .position(|&at| entries.get(at).is_some_and(|entry| entry.id == *id))
    }

    /// The entry of the card at `position` among the listed ones.
    pub(crate) fn entry<'a, Id>(
        &self,
        entries: &'a [LibraryEntry<Id>],
        position: usize,
    ) -> Option<&'a LibraryEntry<Id>> {
        entries.get(*self.filtered.get(position)?)
    }

    pub(crate) fn picture(&self, portrait: &PortraitId) -> Option<&Arc<Image>> {
        match &self.pictures.get(portrait)?.answer {
            Answer::Reading => None,
            Answer::Read(image) => image.as_ref(),
        }
    }

    /// What the portrait of `entry` shows, on its card and in the details. An entry with a
    /// picture waits for the answer, so that its initials do not show and then give way.
    pub(crate) fn face<Id: Clone + Into<Option<PortraitId>>>(
        &self,
        entry: &LibraryEntry<Id>,
    ) -> Face {
        let Some(portrait) = entry.id.clone().into() else {
            return Face::Nobody;
        };
        match self.pictures.get(&portrait) {
            Some(AskedPicture {
                answer: Answer::Read(image),
                ..
            }) => Face::Of(image.clone()),
            _ if entry.picture_key.is_some() => Face::Waiting,
            _ => Face::Of(None),
        }
    }

    /// Records as asked for the pictures of `requests` that were not before, and returns those.
    fn ask(&mut self, mut requests: Vec<PictureRequest>) -> Vec<PictureRequest> {
        requests.retain(|request| !self.pictures.contains_key(&request.target));
        for PictureRequest { target, key } in requests.iter().cloned() {
            let answer = Answer::Reading;
            self.pictures.insert(target, AskedPicture { key, answer });
        }
        requests
    }

    /// Records the picture read for `request`, and says whether it is the one now shown: the
    /// stored one can have changed in the meantime.
    pub(crate) fn show_loaded_picture(
        &mut self,
        request: &PictureRequest,
        picture: Option<Arc<Image>>,
    ) -> bool {
        match self.pictures.get_mut(&request.target) {
            Some(asked) if asked.key == request.key => {
                asked.answer = Answer::Read(picture);
                true
            }
            _ => false,
        }
    }

    /// Shows `image` as the picture stored under `key` for `target`.
    pub(crate) fn replace_picture(
        &mut self,
        PictureRequest { target, key }: PictureRequest,
        image: Option<Arc<Image>>,
    ) {
        let answer = Answer::Read(image);
        self.pictures.insert(target, AskedPicture { key, answer });
    }

    /// Drops the pictures that are no longer the stored ones of `entries`, listed anew, so that
    /// the stored ones are asked for.
    pub(crate) fn drop_changed_pictures<Id: Clone + Into<Option<PortraitId>>>(
        &mut self,
        entries: &[LibraryEntry<Id>],
    ) {
        for entry in entries {
            if let Some(target) = entry.id.clone().into()
                && let Some(asked) = self.pictures.get(&target)
                && entry.picture_key.as_ref() != Some(&asked.key)
            {
                self.pictures.remove(&target);
            }
        }
    }
}

/// How the user activated a card.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Activation {
    /// A single click, or the key that picks.
    Click,
    /// Enter, or the second click of a double click.
    Open,
}

/// A view that shows a [`CardGrid`] over its own entries.
pub(crate) trait CardGridHost: Render {
    /// The id of the objects the grid shows, which names the portrait a card draws,
    /// unless the card stands for none.
    type Id: Clone + PartialEq + Into<Option<PortraitId>> + 'static;

    fn card_grid(&self) -> &CardGrid;

    fn card_grid_mut(&mut self) -> &mut CardGrid;

    /// The entries the grid draws from, or why they cannot be read.
    fn stored_cards(&self) -> Result<&[LibraryEntry<Self::Id>], &str>;

    /// Names an object's card so headless tests can find it.
    fn card_element_selector(&self, kind: CardKind, id: &Self::Id) -> String;

    /// What assistive technology reads for a card.
    fn card_label(&self, entry: &LibraryEntry<Self::Id>) -> String {
        card_label(entry)
    }

    /// [`Self::card_label`] of each listed card, in order.
    fn listed_labels(&self) -> Vec<String> {
        let (grid, entries) = (self.card_grid(), self.all_cards());
        (0..grid.filtered.len())
            .filter_map(|position| grid.entry(entries, position))
            .map(|entry| self.card_label(entry))
            .collect()
    }

    /// In a grid that selects apart from its cursor, whether the object is selected. `None`
    /// makes the card at the cursor the selected one.
    fn card_mark(&self, _id: &Self::Id) -> Option<bool> {
        None
    }

    /// The narrowest a card is drawn. The cards of a row share what width it leaves over.
    fn card_min_width(&self) -> Pixels;

    fn set_card_cursor(&mut self, cursor: Option<usize>, cx: &mut Context<Self>);

    /// The user activated the card at `position` in a grid drawn in `layout`.
    fn open_card(
        &mut self,
        position: usize,
        activation: Activation,
        layout: Layout,
        window: &mut Window,
        cx: &mut Context<Self>,
    );

    /// The user asked for the menu of the card at `position` among the listed ones, to open at
    /// `at` in window coordinates. A grid whose cards have no menu does nothing.
    fn show_card_menu(
        &mut self,
        _position: usize,
        _at: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) {
    }

    /// Reads these pictures and hands each to [`CardGrid::show_loaded_picture`], `None` for one
    /// that cannot be read: a card waits for that answer before it draws initials.
    fn load_card_pictures(&mut self, requests: Vec<PictureRequest>, cx: &mut Context<Self>);

    /// Every stored entry, listed or filtered out; empty when they cannot be read.
    fn all_cards(&self) -> &[LibraryEntry<Self::Id>] {
        self.stored_cards().unwrap_or_default()
    }

    /// Where the object is among the listed cards, which may have changed since they were drawn.
    fn listed_position(&self, id: &Self::Id) -> Option<usize> {
        self.card_grid().position_of(self.all_cards(), id)
    }

    /// The entry of the card at the cursor.
    fn cursor_card(&self) -> Option<&LibraryEntry<Self::Id>> {
        let grid = self.card_grid();
        grid.entry(self.all_cards(), grid.cursor?)
    }
}

fn move_cursor<H: CardGridHost>(
    host: &mut H,
    movement: CardMove,
    columns: usize,
    cx: &mut Context<H>,
) {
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

/// What to read for the picture of `card`, unless it has none.
pub(crate) fn picture_request<Id: Clone + Into<Option<PortraitId>>>(
    card: &LibraryEntry<Id>,
) -> Option<PictureRequest> {
    Some(PictureRequest {
        key: card.picture_key.clone()?,
        target: card.id.clone().into()?,
    })
}

/// Asks for the pictures of `requests` that were not asked for before.
pub(crate) fn request_pictures<H: CardGridHost>(
    host: &mut H,
    requests: Vec<PictureRequest>,
    cx: &mut Context<H>,
) {
    let requests = host.card_grid_mut().ask(requests);
    if !requests.is_empty() {
        host.load_card_pictures(requests, cx);
    }
}

/// The host's cards of `cards`, in as many columns as `width` holds.
pub(crate) fn render_card_grid<H: CardGridHost>(
    host: &H,
    cards: CardKind,
    width: Pixels,
    layout: Layout,
    cx: &Context<H>,
) -> impl IntoElement + use<H> {
    let width = (width - RING * 2.).max(px(0.));
    let columns = column_count(width, host.card_min_width());
    let card_width = shared_width(width, columns);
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
        .rounded(cx.theme().radius)
        .map(|grid| theme::focus_ring(grid, false, cx))
        .focus_visible(|style| theme::focus_ring(style, true, cx))
        .on_action(cx.listener(move |host: &mut H, _: &CursorLeft, _, cx| {
            move_cursor(host, CardMove::Left, columns, cx);
        }))
        .on_action(cx.listener(move |host: &mut H, _: &CursorRight, _, cx| {
            move_cursor(host, CardMove::Right, columns, cx);
        }))
        .on_action(cx.listener(move |host: &mut H, _: &CursorUp, _, cx| {
            move_cursor(host, CardMove::Up, columns, cx);
        }))
        .on_action(cx.listener(move |host: &mut H, _: &CursorDown, _, cx| {
            move_cursor(host, CardMove::Down, columns, cx);
        }))
        .on_action(cx.listener(move |host: &mut H, _: &OpenCard, window, cx| {
            let position = host.card_grid().cursor.unwrap_or(0);
            host.open_card(position, Activation::Open, layout, window, cx);
        }))
        .on_action(
            cx.listener(move |host: &mut H, _: &ShowItemMenu, window, cx| {
                if let Some(position) = host.card_grid().cursor {
                    let at = menu_origin(host, position, columns, card_width);
                    host.show_card_menu(position, at, window, cx);
                }
            }),
        )
        .on_action(cx.listener(move |host: &mut H, _: &PickCard, window, cx| {
            if let Some(position) = host.card_grid().cursor {
                host.open_card(position, Activation::Click, layout, window, cx);
            } else {
                move_cursor(host, CardMove::Down, columns, cx);
            }
        }));

    if let Some(status) = status(host, cards) {
        return grid.child(
            div()
                .debug_selector(|| EMPTY_SELECTOR.to_owned())
                .text_color(cx.theme().muted_foreground)
                .child(status),
        );
    }

    let row_height = portrait_card::HEIGHT + GAP;
    grid.child(
        v_virtual_list(
            cx.entity(),
            "card-rows",
            Rc::new(vec![size(width, row_height); rows]),
            move |host: &mut H, visible, window, cx| {
                let count = host.card_grid().filtered.len();
                let (grid, entries) = (host.card_grid(), host.all_cards());
                let drawn = (visible.start * columns..(visible.end * columns).min(count))
                    .filter_map(|position| picture_request(grid.entry(entries, position)?))
                    .collect();
                request_pictures(host, drawn, cx);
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
                                card(host, cards, position, card_width, layout, window, cx)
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
        Err(error) => Some(format!("Could not read the Library: {error}").into()),
        Ok([]) => Some(cards.kind().empty_label().into()),
        Ok(_) if host.card_grid().filtered.is_empty() => Some("No matches".into()),
        Ok(_) => None,
    }
}

/// Where a menu opened by key goes for the card at `position` in rows of `columns`: the top left
/// corner of the card, kept below the top of the grid when the card is scrolled above it.
fn menu_origin<H: CardGridHost>(
    host: &H,
    position: usize,
    columns: usize,
    card_width: Pixels,
) -> Point<Pixels> {
    let grid = host.card_grid();
    let scroll = grid.scroll.base_handle();
    let bounds = scroll.bounds();
    let row = position / columns;
    let left = bounds.left() + (card_width + GAP) * (position % columns) as f32;
    let top = bounds.top() + scroll.offset().y + (portrait_card::HEIGHT + GAP) * row as f32;
    point(left, top.max(bounds.top()))
}

fn card<H: CardGridHost>(
    host: &H,
    cards: CardKind,
    position: usize,
    width: Pixels,
    layout: Layout,
    window: &mut Window,
    cx: &mut Context<H>,
) -> Option<impl IntoElement + use<H>> {
    let grid = host.card_grid();
    let entry = grid.entry(host.all_cards(), position)?;
    let mark = host.card_mark(&entry.id);
    let at_cursor = grid.cursor == Some(position);
    let state = CardState {
        highlighted: at_cursor,
        mark,
    };
    let selector = host.card_element_selector(cards, &entry.id);
    let face = grid.face(entry);
    let (clicked, pressed) = (entry.id.clone(), entry.id.clone());
    let name = SharedString::from(entry.name.clone());
    let label = host.card_label(entry);
    let (tile, name_layout) = portrait_card(&entry.name, face, width, state, cx);
    let cut_key = SharedString::from(format!("{selector}-cut"));
    let (name_is_cut, watch) = kept_cut(cut_key.into(), name_layout, name.clone(), window, cx);
    Some(tooltipped(
        format!("{selector}-name"),
        name_is_cut.then_some(name),
        tile.child(watch)
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector)
            .role(Role::GridCell)
            .aria_label(label)
            .aria_selected(mark.unwrap_or(at_cursor))
            .on_click(
                cx.listener(move |host: &mut H, event: &ClickEvent, window, cx| {
                    let activation = if event.click_count() == 2 {
                        Activation::Open
                    } else {
                        Activation::Click
                    };
                    if let Some(position) = host.listed_position(&clicked) {
                        host.open_card(position, activation, layout, window, cx);
                    }
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |host: &mut H, event: &MouseDownEvent, window, cx| {
                    // A press inside the grid would otherwise take focus back from the menu.
                    window.prevent_default();
                    cx.stop_propagation();
                    if let Some(position) = host.listed_position(&pressed) {
                        host.show_card_menu(position, event.position, window, cx);
                    }
                }),
            ),
    ))
}

#[cfg(test)]
mod tests {
    use adamantine_app::characters::LibraryEntry;
    use adamantine_core::character::CharacterId;
    use gpui::TestAppContext;
    use uuid::Uuid;

    use super::{CardGrid, CardMove, moved, picture_request};
    use crate::portrait::{Face, PortraitId, shown_picture};

    #[gpui::test]
    fn a_picture_shows_initials_only_once_the_answer_says_there_is_none(cx: &mut TestAppContext) {
        let entry = |number: u128, picture_key: Option<&str>| LibraryEntry {
            id: PortraitId::Character(CharacterId::from_uuid(Uuid::from_u128(number))),
            name: "Ada Lovelace".to_owned(),
            chat_count: 0,
            about: None,
            first_message: None,
            picture_key: picture_key.map(str::to_owned),
        };
        let with_key = entry(1, Some("key"));
        let request = picture_request(&with_key).expect("it has a picture");
        let mut grid = cx.update(CardGrid::new);

        grid.ask(vec![request.clone()]);
        assert!(matches!(grid.face(&with_key), Face::Waiting), "asked for");

        grid.show_loaded_picture(&request, None);
        assert!(matches!(grid.face(&with_key), Face::Of(None)), "unreadable");

        grid.replace_picture(request, Some(shown_picture(vec![1])));
        assert!(matches!(grid.face(&with_key), Face::Of(Some(_))));

        let without_key = entry(2, None);
        assert!(matches!(grid.face(&without_key), Face::Of(None)));
    }

    #[test]
    fn the_grid_cursor_stops_at_edges_and_reaches_a_short_last_row() {
        // Seven cards in rows of three: 0 1 2 / 3 4 5 / 6.
        let cases = [
            (None, CardMove::Down, Some(0)),
            (Some(0), CardMove::Left, Some(0)),
            (Some(6), CardMove::Right, Some(6)),
            (Some(2), CardMove::Right, Some(3)),
            (Some(2), CardMove::Up, Some(2)),
            (Some(4), CardMove::Up, Some(1)),
            (Some(1), CardMove::Down, Some(4)),
            (Some(5), CardMove::Down, Some(6)),
            (Some(6), CardMove::Down, Some(6)),
        ];
        for (cursor, movement, expected) in cases {
            assert_eq!(moved(cursor, movement, 7, 3), expected, "from {cursor:?}");
        }
        assert_eq!(moved(None, CardMove::Down, 0, 3), None);
    }
}
