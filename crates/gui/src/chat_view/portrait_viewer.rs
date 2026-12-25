//! The portrait viewer: a dialog over the chat that shows an author's whole picture, which the
//! tile beside their messages crops to a small 2:3 window.

use std::sync::Arc;

use adamantine_app::characters::picture_dimensions;
use adamantine_core::text::error_chain;
use gpui::{
    App, AppContext as _, Asset, Context, Image, InteractiveElement as _, IntoElement, ObjectFit,
    ParentElement as _, Pixels, RenderOnce, SharedString, Size, StatefulInteractiveElement as _,
    Styled as _, StyledImage as _, Window, div, img, px,
};
use gpui_component::ActiveTheme as _;

use super::ChatView;
use crate::open_dialogs::open_dialog;
use crate::portrait::thumbnail;
use crate::theme::type_scale::{SECONDARY_SIZE, SUPPORTING_LINE_HEIGHT};

/// Names the picture the viewer shows.
pub const PORTRAIT_VIEWER_SELECTOR: &str = "portrait-viewer";
/// Names the text that says why the viewer's picture cannot be shown.
pub const PORTRAIT_VIEWER_FAILURE_SELECTOR: &str = "portrait-viewer-failure";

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

/// A picture shown whole. Decoded at full size it takes megabytes that gpui would keep until the
/// app quits, so the last viewer of it to go, exit transition included, drops them.
struct WholePicture(Arc<Image>);

impl WholePicture {
    fn new(picture: Arc<Image>, cx: &mut Context<Self>) -> Self {
        picture.claim_asset(cx);
        cx.on_release(|whole, cx| whole.0.clone().release_asset(cx))
            .detach();
        Self(picture)
    }
}

/// Why a picture that gpui failed to decode cannot be shown, logged once per picture. gpui drops
/// the reason, so this decodes the picture again in the background to learn it. `None` if that
/// succeeds.
enum DecodeFailure {}

impl Asset for DecodeFailure {
    type Source = Arc<Image>;
    type Output = Option<SharedString>;

    fn load(
        picture: Self::Source,
        cx: &mut App,
    ) -> impl Future<Output = Self::Output> + Send + 'static {
        let renderer = cx.svg_renderer();
        async move {
            let error = picture.to_image_data(renderer).err()?;
            let reason = format!("{error:#}");
            tracing::warn!(error = %reason, "chat_view.portrait_unreadable");
            Some(reason.into())
        }
    }
}

/// Stands in for a picture that gpui failed to decode, and says why once that is known.
#[derive(IntoElement)]
struct UnreadablePicture(Arc<Image>);

impl RenderOnce for UnreadablePicture {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let reason = window.use_asset::<DecodeFailure>(&self.0, cx).flatten();
        div()
            .size_full()
            .overflow_hidden()
            .children(reason.map(|reason| {
                let failure =
                    SharedString::from(format!("The picture could not be read: {reason}"));
                div()
                    .id(PORTRAIT_VIEWER_FAILURE_SELECTOR)
                    .debug_selector(|| PORTRAIT_VIEWER_FAILURE_SELECTOR.to_owned())
                    .role(gpui::Role::Alert)
                    .aria_label(failure.clone())
                    .text_size(SECONDARY_SIZE)
                    .line_height(SUPPORTING_LINE_HEIGHT)
                    .text_color(cx.theme().danger)
                    .child(failure)
            }))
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
        let (width, height) = match picture_dimensions(picture.bytes()) {
            Ok(dimensions) => dimensions,
            Err(error) => {
                tracing::warn!(
                    error = %error_chain(&error),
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
                width: width as f32,
                height: height as f32,
            },
            bound,
        );
        let name = SharedString::from(header.name);
        let radius = cx.theme().radius;
        window.focus(&return_focus, cx);
        let whole = cx.new(|cx| WholePicture::new(picture, cx));
        open_dialog(window, cx, move |dialog, _, cx| {
            let picture = whole.read(cx).0.clone();
            let unreadable = picture.clone();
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
                            img(move |window: &mut Window, cx: &mut App| {
                                // The portrait's thumbnail stands in until the whole picture is
                                // decoded, and its failure once that has failed.
                                picture
                                    .clone()
                                    .use_render_image(window, cx)
                                    .map(Ok)
                                    .or_else(|| thumbnail(&picture, window, cx))
                            })
                            .size_full()
                            .rounded(radius)
                            .object_fit(ObjectFit::Contain)
                            .with_fallback(move || {
                                UnreadablePicture(unreadable.clone()).into_any_element()
                            }),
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
