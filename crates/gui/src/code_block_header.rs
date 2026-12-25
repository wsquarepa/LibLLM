//! The header over each code block of read-only Markdown: its Copy button, and the language on
//! its fence, if it names one.

use std::sync::Arc;

use gpui::{
    AnyElement, App, DispatchPhase, Empty, Entity, Hitbox, HitboxBehavior, InteractiveElement as _,
    IntoElement, MouseExitEvent, MouseMoveEvent, ParentElement as _, Pixels, Rems, ScrollEvent,
    SharedString, StyleRefinement, Styled as _, Window, canvas, div, prelude::FluentBuilder as _,
    px, rems,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{ActiveTheme as _, Sizable as _, h_flex};

use crate::copy_feedback::{
    CopyState, SHOWN_CODE_COPY_SELECTOR, code_block_header_selector, code_block_language_selector,
    copied_status,
};
use crate::link_reveal::is_no_link;
use crate::theme::type_scale::SECONDARY_SIZE;

/// Where gpui-base draws a code block's actions: this far in from its top right corner,
/// its `top_2`.
const TOOLKIT_ACTIONS_INSET: Rems = rems(0.5);
/// The height of a code block's header, that of its extra-small Copy button, the toolkit's
/// `h_5`.
const CODE_BLOCK_HEADER_HEIGHT: Rems = rems(1.25);
/// The space between a code block's header and its first line of code.
const CODE_BLOCK_HEADER_CLEARANCE: Rems = rems(0.375);
const CODE_BLOCK_HEADER_GAP: Pixels = px(8.);
const COPY_LABEL: &str = "Copy";

/// Runs when a code block's Copy is pressed, with where the block starts in the rendered
/// markdown and its code.
pub(crate) type CopyCodeFn = dyn Fn(usize, SharedString, &mut Window, &mut App) + Send + Sync;

/// The header over each code block: its Copy button, then the language on its fence, if any,
/// which the toolkit's placing keeps at the block's right edge whatever the Copy shows. A
/// Copy shows while its block is hovered or has focus inside it, and whenever the owner shows
/// them all. What a copy does is the owner's.
pub(crate) struct CodeBlockHeader {
    /// Whether the owner shows every Copy button. A hidden one stays a Tab stop, transparent
    /// rather than invisible, so the focus reaching it can be what shows it.
    pub(crate) shown: bool,
    /// Where the block whose Copy shows a check starts in the rendered markdown.
    pub(crate) copied: Option<usize>,
    pub(crate) on_copy: Arc<CopyCodeFn>,
}

impl CodeBlockHeader {
    /// The header of the fenced code block that starts at `start` in the rendered markdown. A
    /// block that is not fenced, or has no place in the markdown as one drawn from an HTML
    /// `<pre>`, has none.
    pub(crate) fn render(
        &self,
        start: Option<usize>,
        lang: Option<SharedString>,
        code: SharedString,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let Some(start) = start else {
            return Empty.into_any_element();
        };
        let lang = lang.filter(|lang| !lang.is_empty());
        let copy_state = CopyState::of(self.copied.as_ref(), &start);
        let on_copy = self.on_copy.clone();
        let pointer =
            window.use_keyed_state(("code-block-pointer", start), cx, |_, _| Pointer::Elsewhere);
        let focus = window
            .use_keyed_state(("code-block-copy", start), cx, |_, cx| cx.focus_handle())
            .read(cx)
            .clone();
        let shown = self.shown || *pointer.read(cx) == Pointer::Over || focus.is_focused(window);
        let copy = Button::new("copy-code")
            .ghost()
            .xsmall()
            .track_focus(&focus)
            .icon(copy_state.icon())
            .label(COPY_LABEL)
            .accessibility_label(code_block_copy_label(lang.as_deref()))
            .on_click(move |_, window, cx| on_copy(start, code.clone(), window, cx));
        let theme = cx.theme();
        h_flex()
            .debug_selector(|| code_block_header_selector(start))
            .h(CODE_BLOCK_HEADER_HEIGHT)
            .gap(CODE_BLOCK_HEADER_GAP)
            .font_family(theme.font_family.clone())
            .text_size(SECONDARY_SIZE)
            .text_color(theme.muted_foreground)
            .child(block_hover(pointer))
            .child(
                // The announcement goes in here, where no gap of the header's makes room for it.
                is_no_link(h_flex())
                    .map(|button| {
                        if shown {
                            button.debug_selector(|| SHOWN_CODE_COPY_SELECTOR.to_owned())
                        } else {
                            button.opacity(0.)
                        }
                    })
                    .child(copy)
                    .when(copy_state == CopyState::Confirming, |button| {
                        button.child(copied_status())
                    }),
            )
            .children(lang.map(|lang| {
                div()
                    .debug_selector(|| code_block_language_selector(start))
                    .child(lang)
            }))
            .into_any_element()
    }
}

/// Where the pointer is relative to a code block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pointer {
    Over,
    Elsewhere,
    /// Out of the window, which keeps the last position the pointer had inside it, so a frame
    /// must not read that position as the pointer still being there.
    Gone,
}

impl Pointer {
    fn of(block: &Hitbox, window: &Window) -> Self {
        if block.is_hovered(window) {
            Self::Over
        } else {
            Self::Elsewhere
        }
    }
}

/// Keeps `pointer` up to date with whether the pointer is over the code block this is drawn in,
/// which [`below_the_header`] clips to its bounds. It takes no room in the header.
// gpui-base tells the header nothing of its block's bounds; they are known here only
// because it draws the header inside the block. Ceiling: a toolkit that drew the header
// elsewhere would make this the hover of that other area. A block-hover hook or the block's
// bounds in `CodeBlock` would replace this.
fn block_hover(pointer: Entity<Pointer>) -> impl IntoElement {
    canvas(
        |_, window, _| window.insert_hitbox(window.content_mask().bounds, HitboxBehavior::Normal),
        move |_, block, window, cx| {
            let current = *pointer.read(cx);
            let set = move |to: Pointer, cx: &mut App| {
                if *pointer.read(cx) != to {
                    pointer.update(cx, |pointer, cx| {
                        *pointer = to;
                        cx.notify();
                    });
                }
            };
            // A scroll or a change of layout moves the block under a still pointer, which sends
            // no MouseMove, so each frame checks too.
            if current != Pointer::Gone {
                let to = Pointer::of(&block, window);
                if to != current {
                    let set = set.clone();
                    window.defer(cx, move |_, cx| set(to, cx));
                }
            }
            let on_move = set.clone();
            window.on_mouse_event(move |_: &MouseMoveEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture {
                    on_move(Pointer::of(&block, window), cx);
                }
            });
            // A scroll proves the pointer is in the window, and the frame it causes places it.
            let on_scroll = set.clone();
            window.on_mouse_event(move |_: &ScrollEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture {
                    on_scroll(Pointer::Elsewhere, cx);
                }
            });
            // The pointer can leave the window without a final MouseMove.
            window.on_mouse_event(move |_: &MouseExitEvent, phase, _, cx| {
                if phase == DispatchPhase::Bubble {
                    set(Pointer::Gone, cx);
                }
            });
        },
    )
    .absolute()
}

/// What the Copy button of a code block whose fence names `lang` is called.
pub(crate) fn code_block_copy_label(lang: Option<&str>) -> String {
    match lang {
        Some(lang) => format!("Copy {lang} code"),
        None => "Copy code".to_owned(),
    }
}

/// The code block style that keeps the first line of code below the header, which the toolkit
/// draws over the block. The room is in rems, as the toolkit's inset and button height are, so
/// it scales with them. The block clips what it holds, which leaves its code alone, since long
/// lines wrap and the block grows to their height, and which tells [`block_hover`] the block's
/// bounds.
pub(crate) fn below_the_header() -> StyleRefinement {
    StyleRefinement::default()
        .pt(rems(
            TOOLKIT_ACTIONS_INSET.0 + CODE_BLOCK_HEADER_HEIGHT.0 + CODE_BLOCK_HEADER_CLEARANCE.0,
        ))
        .overflow_hidden()
}

#[cfg(test)]
mod tests {
    use super::code_block_copy_label;

    #[test]
    fn a_copy_button_is_named_for_its_blocks_language_as_written() {
        assert_eq!(code_block_copy_label(Some("Python")), "Copy Python code");
        assert_eq!(code_block_copy_label(None), "Copy code");
    }
}
