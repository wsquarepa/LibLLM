//! The portrait viewer: a dialog over the chat that shows an author's whole picture, which the
//! tile beside their messages crops to a small 2:3 window.

use gpui::{
    Context, InteractiveElement as _, ObjectFit, ParentElement as _, Pixels, SharedString, Size,
    StatefulInteractiveElement as _, Styled as _, StyledImage as _, Window, div, img, px,
};
use gpui_component::ActiveTheme as _;

use super::ChatView;
use crate::dialog_controls::open_dialog;

/// Names the picture the viewer shows.
pub const PORTRAIT_VIEWER_SELECTOR: &str = "portrait-viewer";

/// How much of the window's width and of its height the dialog may take.
const WINDOW_SHARE: f32 = 0.85;
/// What the dialog spends beside the picture: its padding at both sides.
const DIALOG_CHROME_WIDTH: Pixels = px(32.);
/// What the dialog spends above and below the picture: its padding, the title and the gap
/// under it.
const DIALOG_CHROME_HEIGHT: Pixels = px(72.);

/// The largest size with the aspect ratio of `natural` that fits in `bound`, enlarging a small
/// picture as well as shrinking a large one.
fn fitted(natural: Size<f32>, bound: Size<Pixels>) -> Size<Pixels> {
    let scale = (bound.width.as_f32() / natural.width).min(bound.height.as_f32() / natural.height);
    Size {
        width: px(natural.width * scale),
        height: px(natural.height * scale),
    }
}

impl ChatView {
    /// Opens the viewer on the picture of the author of row `index`, titled with their name, and
    /// gives the focus back to the row's portrait once it closes. Does nothing for an author
    /// with no picture.
    pub(super) fn open_portrait_viewer(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(header) = self.message_header(index, cx) else {
            return;
        };
        let (Some(picture), Some(return_focus)) = (
            header.picture,
            self.open.rows.get(index).map(|row| row.portrait.clone()),
        ) else {
            return;
        };
        let natural = match picture.to_image_data(cx.svg_renderer()) {
            Ok(data) => data.size(0),
            Err(error) => {
                tracing::warn!(
                    error = format!("{error:#}"),
                    "chat_view.portrait_unreadable"
                );
                return;
            }
        };
        let viewport = window.viewport_size();
        let bound = Size {
            width: viewport.width * WINDOW_SHARE - DIALOG_CHROME_WIDTH,
            height: viewport.height * WINDOW_SHARE - DIALOG_CHROME_HEIGHT,
        };
        let shown = fitted(
            Size {
                width: natural.width.0 as f32,
                height: natural.height.0 as f32,
            },
            bound,
        );
        let name = SharedString::from(header.name);
        let radius = cx.theme().radius;
        window.focus(&return_focus, cx);
        open_dialog(window, cx, move |dialog, _, _| {
            dialog
                .title(name.clone())
                .w(shown.width + DIALOG_CHROME_WIDTH)
                .child(
                    div()
                        .id("portrait-viewer-picture")
                        .debug_selector(|| PORTRAIT_VIEWER_SELECTOR.to_owned())
                        .role(gpui::Role::Image)
                        .aria_label(name.clone())
                        .w(shown.width)
                        .h(shown.height)
                        .child(
                            img(picture.clone())
                                .size_full()
                                .rounded(radius)
                                .object_fit(ObjectFit::Contain),
                        ),
                )
        });
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Size, px};

    use super::fitted;

    #[test]
    fn a_picture_is_scaled_to_the_bound_that_it_meets_first_keeping_its_shape() {
        let natural = Size {
            width: 100.,
            height: 150.,
        };
        let wide_short = Size {
            width: px(1000.),
            height: px(300.),
        };
        let narrow_tall = Size {
            width: px(50.),
            height: px(1000.),
        };

        assert_eq!(
            fitted(natural, wide_short),
            Size {
                width: px(200.),
                height: px(300.)
            }
        );
        assert_eq!(
            fitted(natural, narrow_tall),
            Size {
                width: px(50.),
                height: px(75.)
            }
        );
    }
}
