//! The virtualized grid of portrait cards and its keyboard cursor.

use std::ops::Range;
use std::rc::Rc;

use gpui::{
    Context, Pixels, Role, ScrollStrategy, SharedString, Window, div, prelude::*, px, size,
};
use gpui_component::{ActiveTheme as _, StyledExt as _, h_flex, v_flex, v_virtual_list};

use super::{
    CardKind, CursorDown, CursorLeft, CursorRight, CursorUp, EMPTY_SELECTOR, GAP, Library,
    LibraryEvent, OpenCard, PictureRequest, PictureTarget, card_label, card_selector,
    chat_count_label,
};
use crate::keyboard::LIBRARY_GRID_CONTEXT;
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

impl Library {
    fn move_cursor(&mut self, movement: Move, columns: usize, cx: &mut Context<Self>) {
        let Some(position) = moved(self.cursor, movement, self.filtered.len(), columns) else {
            return;
        };
        self.set_cursor(Some(position), cx);
        self.scroll
            .scroll_to_item(position / columns, ScrollStrategy::Nearest);
        cx.notify();
    }

    /// Selects the card, and in the narrow layout shows its details.
    fn open_card(
        &mut self,
        position: usize,
        narrow: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if position >= self.filtered.len() {
            return;
        }
        self.set_cursor(Some(position), cx);
        if narrow {
            self.detail_view = true;
            window.focus(&self.back_focus, cx);
        } else {
            window.focus(&self.grid_focus, cx);
        }
        cx.notify();
    }

    /// Asks once for the pictures of the cards at `positions`.
    fn request_pictures(
        &mut self,
        kind: CardKind,
        positions: Range<usize>,
        cx: &mut Context<Self>,
    ) {
        let requests: Vec<PictureRequest> = positions
            .filter_map(|position| self.entry(position))
            .filter_map(|entry| {
                Some(PictureRequest {
                    key: entry.picture_key.clone()?,
                    target: PictureTarget {
                        kind,
                        slug: entry.slug.clone(),
                    },
                })
            })
            .filter(|request| !self.pictures.contains_key(&request.target))
            .collect();
        if requests.is_empty() {
            return;
        }
        for request in &requests {
            self.pictures.insert(request.target.clone(), None);
        }
        cx.emit(LibraryEvent::LoadPictures(requests));
    }

    pub(super) fn grid(
        &self,
        cards: CardKind,
        width: Pixels,
        narrow: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let width = (width - RING * 2.).max(px(0.));
        let card_width = width.min(CARD_WIDTH);
        let columns = (((width + GAP) / (card_width + GAP)).floor() as usize).max(1);
        let rows = self.filtered.len().div_ceil(columns);
        let grid = div()
            .id("library-grid")
            .key_context(LIBRARY_GRID_CONTEXT)
            .track_focus(&self.grid_focus.clone().tab_stop(!self.filtered.is_empty()))
            .role(Role::Grid)
            .aria_label(self.kind.label())
            .aria_column_count(columns)
            .aria_row_count(rows)
            .w_full()
            .flex_1()
            .min_h_0()
            .map(|grid| theme::focus_ring(grid, false, cx))
            .focus(|style| theme::focus_ring(style, true, cx))
            .on_action(cx.listener(move |library, _: &CursorLeft, _, cx| {
                library.move_cursor(Move::Left, columns, cx);
            }))
            .on_action(cx.listener(move |library, _: &CursorRight, _, cx| {
                library.move_cursor(Move::Right, columns, cx);
            }))
            .on_action(cx.listener(move |library, _: &CursorUp, _, cx| {
                library.move_cursor(Move::Up, columns, cx);
            }))
            .on_action(cx.listener(move |library, _: &CursorDown, _, cx| {
                library.move_cursor(Move::Down, columns, cx);
            }))
            .on_action(cx.listener(move |library, _: &OpenCard, window, cx| {
                library.open_card(library.cursor.unwrap_or(0), narrow, window, cx);
            }));

        if let Some(status) = self.status(cards) {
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
                "library-rows",
                Rc::new(vec![size(width, row_height); rows]),
                move |library, visible, _, cx| {
                    let count = library.filtered.len();
                    library.request_pictures(
                        cards,
                        visible.start * columns..(visible.end * columns).min(count),
                        cx,
                    );
                    visible
                        .map(|row| {
                            let start = row * columns;
                            let end = (start + columns).min(count);
                            h_flex()
                                .id(("library-row", row))
                                .role(Role::Row)
                                .items_start()
                                .gap(GAP)
                                .h(row_height)
                                .children((start..end).filter_map(|position| {
                                    library.card(cards, position, card_width, narrow, cx)
                                }))
                        })
                        .collect()
                },
            )
            .track_scroll(&self.scroll),
        )
    }

    /// The line the grid shows instead of cards.
    fn status(&self, cards: CardKind) -> Option<SharedString> {
        match &self.entries {
            None => Some("Loading the Library\u{2026}".into()),
            Some(Err(error)) => Some(format!("The Library could not be read: {error}").into()),
            Some(Ok(_)) if self.entries().is_empty() => Some(cards.empty_label().into()),
            Some(Ok(_)) if self.filtered.is_empty() => Some("No matches".into()),
            Some(Ok(_)) => None,
        }
    }

    fn card(
        &self,
        cards: CardKind,
        position: usize,
        width: Pixels,
        narrow: bool,
        cx: &Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let entry = self.entry(position)?;
        let selected = self.cursor == Some(position);
        let selector = card_selector(cards.kind(), &entry.slug);
        let picture = self.card_picture(cards, &entry.slug).cloned();
        Some(
            v_flex()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector)
                .role(Role::GridCell)
                .aria_label(card_label(entry))
                .aria_selected(selected)
                .w(width)
                .h(card_height(width))
                .flex_shrink_0()
                .overflow_hidden()
                .rounded(cx.theme().radius)
                .cursor_pointer()
                .map(|card| theme::focus_ring(card, selected, cx))
                .when(selected, |card| card.bg(cx.theme().accent))
                .hover(|card| card.bg(cx.theme().accent))
                .child(portrait(&entry.name, picture, width - RING * 2.))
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
                .on_click(cx.listener(move |library, _, window, cx| {
                    library.open_card(position, narrow, window, cx);
                })),
        )
    }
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
