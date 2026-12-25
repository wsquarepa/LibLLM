//! Shared portraits for characters and personas.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Weak};

use adamantine_app::message_header::PortraitOf;
use adamantine_core::character::CharacterId;
use adamantine_core::persona::PersonaId;
use adamantine_core::text::error_chain;
use adamantine_storage::DbError;
use gpui::{
    App, Div, FontWeight, Image, ImageFormat, InteractiveElement as _, IntoElement as _, ObjectFit,
    ParentElement, Pixels, Rgba, SharedString, Styled, StyledImage, div, img, rgb,
};
use gpui_component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit_assets::IconName;
use uuid::Uuid;

/// A portrait's height over its width: every portrait is 2:3.
pub(crate) const PORTRAIT_ASPECT: f32 = 1.5;
/// The initials' size over the portrait's width, for portraits drawn larger than the type scale.
const MONOGRAM_SCALE: f32 = 0.45;
/// The no-user icon's size over its tile's width.
const NOBODY_ICON_SCALE: f32 = 0.5;
/// How strong the neutral fill of the no-user tile is, which shows on a card and on a panel.
const NOBODY_FILL_OPACITY: f32 = 0.2;

const MONOGRAM_COLORS: [u32; 8] = [
    0x5a345e, 0x214d4a, 0x794228, 0x32466d, 0x67354c, 0x4d5130, 0x4d3f70, 0x2d4b65,
];

/// A stored character or persona: the object a portrait, a portrait card or a chip's choice
/// shows.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum PortraitId {
    Character(CharacterId),
    Persona(PersonaId),
}

impl PortraitId {
    /// The UUID the object is stored under, which names its elements for headless tests.
    pub fn uuid(&self) -> Uuid {
        match self {
            Self::Character(id) => id.uuid(),
            Self::Persona(id) => id.uuid(),
        }
    }
}

impl From<CharacterId> for PortraitId {
    fn from(id: CharacterId) -> Self {
        Self::Character(id)
    }
}

impl From<PersonaId> for PortraitId {
    fn from(id: PersonaId) -> Self {
        Self::Persona(id)
    }
}

impl From<PortraitOf<'_>> for PortraitId {
    fn from(portrait: PortraitOf<'_>) -> Self {
        match portrait {
            PortraitOf::Character(id) => Self::Character(id.clone()),
            PortraitOf::Persona(id) => Self::Persona(id.clone()),
        }
    }
}

/// PNG bytes as the image a portrait shows.
pub(crate) fn shown_picture(png: Vec<u8>) -> Arc<Image> {
    Arc::new(Image::from_bytes(ImageFormat::Png, png))
}

/// Shares live portrait images across views by the stored picture's content key.
#[derive(Default)]
pub(crate) struct PortraitCache {
    images: HashMap<String, Weak<Image>>,
}

impl PortraitCache {
    /// Resolves a content key, invoking the PNG loader only when there is no live image for it.
    /// Read failures are logged and return `None` so the caller can show a monogram.
    pub(crate) fn get_or_load(
        &mut self,
        key: &str,
        load_png: impl FnOnce() -> Result<Option<Vec<u8>>, DbError>,
    ) -> Option<Arc<Image>> {
        if let Some(image) = self.get(key) {
            return Some(image);
        }
        let png = match load_png() {
            Ok(png) => png?,
            Err(error) => {
                tracing::warn!(picture_key = key, error = %error_chain(&error), "portrait.picture_unreadable");
                return None;
            }
        };
        let image = shown_picture(png);
        self.images.insert(key.to_owned(), Arc::downgrade(&image));
        Some(image)
    }

    /// The image for a content key that some view still holds.
    pub(crate) fn get(&self, key: &str) -> Option<Arc<Image>> {
        self.images.get(key).and_then(Weak::upgrade)
    }

    /// The content keys that some view still holds an image for.
    pub(crate) fn live_keys(&self) -> HashSet<String> {
        self.images
            .iter()
            .filter(|(_, image)| image.strong_count() > 0)
            .map(|(key, _)| key.clone())
            .collect()
    }

    pub(crate) fn prune(&mut self) {
        self.images.retain(|_, image| image.strong_count() > 0);
    }
}

/// The type of the initials a pictureless portrait shows.
#[derive(Clone, Copy, Debug)]
pub(crate) struct MonogramText {
    pub(crate) size: Pixels,
    pub(crate) weight: FontWeight,
}

impl MonogramText {
    /// Initials in proportion to a portrait `width` wide.
    pub(crate) fn scaled(width: Pixels) -> Self {
        Self {
            size: width * MONOGRAM_SCALE,
            weight: FontWeight::MEDIUM,
        }
    }
}

/// Draws a 2:3 portrait at the requested width. Pictures use a centered cover crop, and missing
/// pictures use initials and a background color derived from the display name.
///
/// Construct the image once from the stored PNG bytes with [`Image::from_bytes`] and reuse its
/// shared handle across renders so GPUI can reuse the decoded asset.
pub fn portrait(name: &str, picture: Option<Arc<Image>>, width: Pixels) -> Div {
    rounded_portrait(
        name,
        picture,
        width,
        Pixels::ZERO,
        MonogramText::scaled(width),
    )
}

/// What a card or a panel stands for, which decides what its portrait shows.
pub(crate) enum Face {
    /// An object, with its picture if it has one.
    Of(Option<Arc<Image>>),
    /// The choice of nobody, such as going without a persona.
    Nobody,
}

/// Draws the 2:3 portrait and clips the picture itself to the requested corner radius. Without a
/// picture, and while one takes long to decode, it shows the name's initials in `monogram`'s
/// type.
pub(crate) fn rounded_portrait(
    name: &str,
    picture: Option<Arc<Image>>,
    width: Pixels,
    radius: Pixels,
    monogram: MonogramText,
) -> Div {
    let tile = tile(width, radius);
    let Some(picture) = picture else {
        return with_monogram(tile, name, monogram);
    };
    let name = SharedString::from(name.to_owned());
    let stand_in = move |selector: &'static str| {
        let name = name.clone();
        move || {
            with_monogram(div().size_full().rounded(radius), &name, monogram)
                .debug_selector(move || selector.to_owned())
                .into_any_element()
        }
    };
    tile.child(
        img(picture.clone())
            // An image keeps how long it has been loading only under an id.
            .id(("portrait-picture", picture.id()))
            .size_full()
            .rounded(radius)
            .object_fit(ObjectFit::Cover)
            .with_loading(stand_in("portrait-loading"))
            .with_fallback(stand_in("portrait-broken")),
    )
}

/// The portrait of `face`, `width` wide: that of `name`, or a neutral tile with a no-user icon
/// for [`Face::Nobody`].
pub(crate) fn face_tile(name: &str, face: Face, width: Pixels, radius: Pixels, cx: &App) -> Div {
    match face {
        Face::Of(picture) => {
            rounded_portrait(name, picture, width, radius, MonogramText::scaled(width))
        }
        Face::Nobody => {
            let theme = cx.theme();
            centered(tile(width, radius))
                .debug_selector(move || format!("portrait-nobody-{}", width.as_f32()))
                .bg(theme.muted_foreground.opacity(NOBODY_FILL_OPACITY))
                .child(
                    Icon::new(IconName::UserX)
                        .with_size(width * NOBODY_ICON_SCALE)
                        .text_color(theme.muted_foreground),
                )
        }
    }
}

/// The empty 2:3 tile a portrait is drawn in.
fn tile(width: Pixels, radius: Pixels) -> Div {
    div()
        .w(width)
        .h(width * PORTRAIT_ASPECT)
        .rounded(radius)
        .flex_shrink_0()
        .overflow_hidden()
}

fn centered(tile: Div) -> Div {
    tile.flex().items_center().justify_center()
}

/// `tile` showing the initials of `name` on the colour derived from it.
fn with_monogram(tile: Div, name: &str, monogram: MonogramText) -> Div {
    centered(tile)
        .bg(monogram_color(name))
        .text_color(rgb(0xffffff))
        .text_size(monogram.size)
        .font_weight(monogram.weight)
        .child(initials(name))
}

fn initials(name: &str) -> String {
    let initials: String = name
        .split_whitespace()
        .filter_map(|word| word.chars().find(|ch| ch.is_alphanumeric()))
        .take(2)
        .flat_map(char::to_uppercase)
        .collect();
    if initials.is_empty() {
        "?".to_owned()
    } else {
        initials
    }
}

fn monogram_color(name: &str) -> Rgba {
    let hash = blake3::hash(name.as_bytes());
    rgb(MONOGRAM_COLORS[usize::from(hash.as_bytes()[0]) % MONOGRAM_COLORS.len()])
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use gpui::{Context, Image, IntoElement, Render, TestAppContext, Window, px};

    use super::{PortraitCache, monogram_color, portrait, shown_picture};

    struct Tile(Option<Arc<Image>>);

    impl Render for Tile {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            portrait("Ada Lovelace", self.0.clone(), px(72.))
        }
    }

    #[gpui::test]
    fn a_picture_still_not_ready_after_a_moment_gives_way_to_the_monogram(cx: &mut TestAppContext) {
        let (tile, visual) = cx.add_window_view(|_, _| Tile(None));
        // Drawn without running the tasks that would decode it.
        visual.update(|window, cx| {
            tile.update(cx, |tile, _| tile.0 = Some(shown_picture(vec![0])));
            window.draw(cx).clear(cx);
        });
        assert_eq!(visual.debug_bounds("portrait-loading"), None);

        // GPUI times the wait with the wall clock, which the test executor does not move.
        std::thread::sleep(Duration::from_millis(250));
        visual.update(|window, cx| window.draw(cx).clear(cx));

        let loading = visual
            .debug_bounds("portrait-loading")
            .expect("the monogram stands in");
        assert_eq!(loading.size, gpui::size(px(72.), px(108.)));
    }

    #[gpui::test]
    fn a_picture_that_cannot_be_decoded_gives_way_to_the_monogram(cx: &mut TestAppContext) {
        let (tile, visual) = cx.add_window_view(|_, _| Tile(None));
        tile.update(visual, |tile, cx| {
            tile.0 = Some(shown_picture(vec![0]));
            cx.notify();
        });
        visual.run_until_parked();
        visual.update(|window, cx| window.draw(cx).clear(cx));

        let broken = visual
            .debug_bounds("portrait-broken")
            .expect("the monogram stands in");
        assert_eq!(broken.size, gpui::size(px(72.), px(108.)));
    }

    #[test]
    fn portrait_cache_fetches_bytes_only_when_the_picture_key_changes() {
        let mut cache = PortraitCache::default();
        let original = cache.get_or_load("first", || Ok(Some(vec![1]))).unwrap();
        let unchanged = cache
            .get_or_load("first", || panic!("unchanged pictures must not be fetched"))
            .unwrap();
        assert!(std::sync::Arc::ptr_eq(&original, &unchanged));

        let changed = cache.get_or_load("second", || Ok(Some(vec![2]))).unwrap();
        assert_eq!(changed.bytes, [2]);
        assert!(!std::sync::Arc::ptr_eq(&original, &changed));
    }

    #[test]
    fn portrait_monogram_color_is_determined_by_the_name() {
        let ada = String::from("Ada Lovelace");
        let ada_color = monogram_color("Ada Lovelace");
        assert_eq!(monogram_color(&ada), ada_color);
        assert!(
            [
                "Charles Babbage",
                "Emmy Noether",
                "Grace Hopper",
                "Katherine Johnson"
            ]
            .into_iter()
            .any(|name| monogram_color(name) != ada_color)
        );
        assert_eq!(monogram_color(&ada), ada_color);
    }
}
