//! Shared portraits for characters and personas.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Weak};

use adamantine_app::message_header::PortraitOf;
use adamantine_app::sessions_store::SessionStoreError;
use adamantine_core::character::CharacterId;
use adamantine_core::persona::PersonaId;
use adamantine_core::text::error_chain;
use gpui::{
    Div, FontWeight, Image, ImageFormat, ObjectFit, ParentElement, Pixels, Rgba, Styled,
    StyledImage, div, img, rgb,
};
use uuid::Uuid;

/// A portrait's height over its width: every portrait is 2:3.
pub(crate) const PORTRAIT_ASPECT: f32 = 1.5;
/// The initials' size over the portrait's width, for portraits drawn larger than the type scale.
const MONOGRAM_SCALE: f32 = 0.45;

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
        load_png: impl FnOnce() -> Result<Option<Vec<u8>>, SessionStoreError>,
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

/// Draws the 2:3 portrait and clips the picture itself to the requested corner radius. Without a
/// picture it shows the name's initials in `monogram`'s type.
pub(crate) fn rounded_portrait(
    name: &str,
    picture: Option<Arc<Image>>,
    width: Pixels,
    radius: Pixels,
    monogram: MonogramText,
) -> Div {
    let tile = div()
        .w(width)
        .h(width * PORTRAIT_ASPECT)
        .rounded(radius)
        .flex_shrink_0()
        .overflow_hidden();
    match picture {
        Some(picture) => tile.child(
            img(picture)
                .size_full()
                .rounded(radius)
                .object_fit(ObjectFit::Cover),
        ),
        None => tile
            .flex()
            .items_center()
            .justify_center()
            .bg(monogram_color(name))
            .text_color(rgb(0xffffff))
            .text_size(monogram.size)
            .font_weight(monogram.weight)
            .child(initials(name)),
    }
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
    use super::{PortraitCache, monogram_color};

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
