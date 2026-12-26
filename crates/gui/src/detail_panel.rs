//! The grey panel beside a dialog's cards or rows, which describes one object, and the pieces
//! the Library and the new-chat wizard fill it with.

use std::sync::Arc;

use gpui::{
    AnyElement, App, ClipboardItem, Context, Div, Entity, EntityId, Pixels, ScrollHandle,
    SharedString, Window, div, prelude::*, px,
};
use gpui_component::button::{Button, ButtonCustomVariant, ButtonVariants as _};
use gpui_component::text::TextViewState;
use gpui_component::{ActiveTheme as _, StyledExt as _, h_flex, v_flex};

use crate::code_block_header::CodeBlockHeader;
use crate::copy_feedback::{Confirmation, confirm};
use crate::dialog_controls::{page, scroll_to_drawn};
use crate::link_reveal::{locates_links, reveals_links};
use crate::markdown::read_only_markdown;
use crate::portrait::{Face, face_tile};
use crate::theme;
use crate::theme::type_scale::{HEADING_SIZE, SECTION_LABEL_SIZE, SUPPORTING_SIZE};

/// The part of a panel that scrolls, above its actions.
pub const DETAIL_SCROLLED_SELECTOR: &str = "detail-scrolled";

const PADDING: Pixels = px(16.);
const GAP: Pixels = px(10.);
const FOOTER_GAP: Pixels = px(8.);
const SMALL_PICTURE_WIDTH: Pixels = px(24.);
const SMALL_PICTURE_RADIUS: Pixels = px(5.);
const MESSAGE_GAP: Pixels = px(8.);
const DIVIDER_HEIGHT: Pixels = px(1.);

/// How the picture and the lines beside it sit at the top of a panel.
pub(crate) struct IdentityShape {
    pub(crate) picture_width: Pixels,
    pub(crate) picture_radius: Pixels,
    /// Between the picture and the lines.
    pub(crate) gap: Pixels,
    /// Between one line and the next.
    pub(crate) line_gap: Pixels,
}

/// The code block of a panel's text whose Copy last copied.
#[derive(Clone, Copy)]
pub(crate) struct CopiedBlock {
    text: EntityId,
    /// Where the block starts in the text's rendered markdown.
    start: usize,
}

/// Copies the code of a block, and confirms that copy.
type CopyBlockFn = dyn Fn(CopiedBlock, SharedString, &mut App) + Send + Sync;

/// The Copy over the code blocks of a panel's texts, and the one of them showing its check.
pub(crate) struct CodeCopy {
    copied: Option<CopiedBlock>,
    on_copy: Arc<CopyBlockFn>,
}

impl CodeCopy {
    /// The Copy of a panel drawn by the view of `cx`, which keeps the copy it confirms in the
    /// slot `slot` picks, holding `confirmation` now.
    pub(crate) fn new<V: 'static>(
        confirmation: Option<&Confirmation<CopiedBlock>>,
        slot: fn(&mut V) -> &mut Option<Confirmation<CopiedBlock>>,
        cx: &Context<V>,
    ) -> Self {
        let view = cx.weak_entity();
        Self {
            copied: confirmation.map(|confirmation| confirmation.copy),
            on_copy: Arc::new(move |block, code, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(code.into()));
                // A view that is gone shows no check.
                view.update(cx, |view, cx| confirm(view, slot, block, cx))
                    .ok();
            }),
        }
    }

    fn header(&self, text: &Entity<TextViewState>) -> CodeBlockHeader {
        let text = text.entity_id();
        let on_copy = self.on_copy.clone();
        CodeBlockHeader {
            shown: false,
            copied: self
                .copied
                .filter(|copied| copied.text == text)
                .map(|copied| copied.start),
            on_copy: Arc::new(move |start, code, _, cx| {
                on_copy(CopiedBlock { text, start }, code, cx)
            }),
        }
    }
}

/// The empty panel, `width` wide. It stacks what [`scrolled`] and [`footer`] return.
pub(crate) fn column(width: Pixels, cx: &App) -> Div {
    v_flex()
        .w(width)
        .h_full()
        .flex_shrink_0()
        .bg(cx.theme().muted)
        .border_l_1()
        .border_color(cx.theme().border)
}

/// `contents` in the room the panel has left, scrolling when they do not fit. `id` keeps one
/// object's scroll position apart from another's.
pub(crate) fn scrolled(id: SharedString, contents: Vec<AnyElement>) -> impl IntoElement {
    Scrolled { id, contents }
}

#[derive(IntoElement)]
struct Scrolled {
    id: SharedString,
    contents: Vec<AnyElement>,
}

impl RenderOnce for Scrolled {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scroll = window
            .use_keyed_state(self.id.clone(), cx, |_, _| ScrollHandle::new())
            .read(cx)
            .clone();
        let contents = v_flex().p(PADDING).gap(GAP).children(self.contents);
        let page = page(self.id, &scroll, contents)
            .debug_selector(|| DETAIL_SCROLLED_SELECTOR.to_owned())
            .w_full();
        let view = scroll.clone();
        reveals_links(
            page,
            move || view.bounds().size.height,
            move |link, window, _| {
                scroll_to_drawn(&scroll, link);
                window.refresh();
            },
        )
    }
}

/// The actions that stay at the bottom of the panel, on as many lines as they need.
pub(crate) fn footer() -> Div {
    h_flex()
        .flex_wrap()
        .flex_shrink_0()
        .gap(FOOTER_GAP)
        .px(PADDING)
        .pt(GAP)
        .pb(PADDING)
}

/// The look of a button on the panel. In the dark theme the panel is filled with the secondary
/// button's own colour, so the button takes the window's background and a border, which stand
/// apart from the panel in both.
pub(crate) fn button_look(button: Button, cx: &App) -> Button {
    let theme = cx.theme();
    let fill = ButtonCustomVariant::new(cx)
        .color(theme.background)
        .foreground(theme.foreground)
        .hover(theme.secondary_hover)
        .active(theme.secondary_active);
    button
        .custom(fill)
        .bg(theme.background)
        .border_1()
        .border_color(theme.input)
}

/// The panel's line when there is nothing to describe.
pub(crate) fn hint(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_size(SUPPORTING_SIZE)
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

/// A label heading a section.
pub(crate) fn section_label(text: &'static str, cx: &App) -> Div {
    div()
        .text_size(SECTION_LABEL_SIZE)
        .font_semibold()
        .text_color(cx.theme().muted_foreground)
        .child(text)
}

/// The name that heads a panel.
pub(crate) fn heading(name: &str) -> Div {
    div()
        .text_size(HEADING_SIZE)
        .font_semibold()
        .child(name.to_owned())
}

/// The object's picture and name, with any `remarks` under the name.
pub(crate) fn identity(
    shape: IdentityShape,
    name: &str,
    face: Face,
    remarks: Vec<AnyElement>,
    cx: &App,
) -> Div {
    h_flex()
        .flex_shrink_0()
        .gap(shape.gap)
        .child(face_tile(
            name,
            face,
            shape.picture_width,
            shape.picture_radius,
            cx,
        ))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(shape.line_gap)
                .child(heading(name))
                .children(remarks),
        )
}

/// The markdown in `text`, or `missing` in the hint's muted look without any.
pub(crate) fn body_text(
    text: Option<&Entity<TextViewState>>,
    missing: &'static str,
    code_copy: &CodeCopy,
    window: &Window,
    cx: &App,
) -> Div {
    match text {
        Some(text) => markdown_text(text, code_copy, window, cx),
        None => hint(missing, cx),
    }
}

pub(crate) fn markdown_text(
    text: &Entity<TextViewState>,
    code_copy: &CodeCopy,
    window: &Window,
    cx: &App,
) -> Div {
    div().w_full().text_size(SUPPORTING_SIZE).child(
        // Lines the text up with the labels, outside the space its focus ring reserves.
        locates_links(div(), text)
            .m(-theme::FOCUS_RING_WIDTH)
            .child(read_only_markdown(text, code_copy.header(text), window, cx)),
    )
}

pub(crate) fn divider(cx: &App) -> Div {
    div()
        .flex_shrink_0()
        .h(DIVIDER_HEIGHT)
        .w_full()
        .bg(cx.theme().border)
}

/// A first message beside `face`, the small portrait of who says it.
pub(crate) fn first_message(
    name: &str,
    face: Face,
    message: &Entity<TextViewState>,
    code_copy: &CodeCopy,
    window: &Window,
    cx: &App,
) -> Div {
    h_flex()
        .items_start()
        .gap(MESSAGE_GAP)
        .child(face_tile(
            name,
            face,
            SMALL_PICTURE_WIDTH,
            SMALL_PICTURE_RADIUS,
            cx,
        ))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_color(cx.theme().muted_foreground)
                .child(markdown_text(message, code_copy, window, cx)),
        )
}
