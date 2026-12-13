//! What the character and persona editors share: the picture of a draft, and the identity header
//! with the portrait, Change picture… and the Name field.

use std::sync::Arc;

use adamantine_app::characters::{RoleDraft, RoleId};
use gpui::{Context, Div, Image, Pixels, SharedString, div, prelude::*, px};
use gpui_component::{ActiveTheme as _, Disableable as _, h_flex, v_flex};
use gpui_kit_assets::IconName;

use super::detail::marked;
use super::editor::DraftHead;
use crate::dialog_controls::labelled_button;
use crate::feedback_line::{Tone, feedback_line};
use crate::portrait::{MonogramText, rounded_portrait, shown_picture};

const PICTURE_WIDTH: Pixels = px(80.);

/// What a save of a character or persona stores: its content, and a picture chosen in the editor as
/// PNG bytes, which replaces the stored one. Without one the stored picture stays. `id` is the
/// stored one to overwrite, or `None` to store a new one.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RoleSave<Id: RoleId> {
    pub(crate) id: Option<Id>,
    pub(crate) document: Id::Document,
    pub(crate) picture_png: Option<Vec<u8>>,
}

/// What the character and persona editors open on: the content, and the picture shown for it. `id`
/// is the stored one the editor edits, or `None` for a new one that only a save stores, with its
/// `picture`.
pub(crate) struct RoleStart<Id: RoleId> {
    pub(super) id: Option<Id>,
    pub(super) document: Id::Document,
    pub(super) picture: Option<StartingPicture>,
}

impl<Id: RoleId> RoleStart<Id> {
    pub(super) fn blank(document: Id::Document) -> Self {
        Self {
            id: None,
            document,
            picture: None,
        }
    }

    /// The stored `id`, which reads as `draft`.
    pub(crate) fn stored(id: Id, draft: RoleDraft<Id::Document>) -> Self {
        Self {
            id: Some(id),
            document: draft.document,
            picture: draft
                .picture_png
                .map(|png| StartingPicture::Stored(shown_picture(png))),
        }
    }

    /// An unsaved copy, which `draft` holds.
    pub(crate) fn copy(draft: RoleDraft<Id::Document>) -> Self {
        Self {
            id: None,
            document: draft.document,
            picture: draft
                .picture_png
                .map(|png| StartingPicture::Unstored(shown_picture(png))),
        }
    }
}

/// The picture a draft opens with.
pub(super) enum StartingPicture {
    /// The stored character's or persona's own, which a save keeps without storing it again.
    Stored(Arc<Image>),
    /// A copy's, which nothing stores until the copy is saved.
    Unstored(Arc<Image>),
}

impl StartingPicture {
    fn image(&self) -> &Arc<Image> {
        match self {
            Self::Stored(image) | Self::Unstored(image) => image,
        }
    }
}

/// The picture of a draft: the one it started with or was last stored with, the one chosen in the
/// editor, which a save stores, and what the choosing is doing.
pub(super) struct DraftPicture {
    starting: Option<StartingPicture>,
    chosen: Option<Arc<Image>>,
    /// Whether a picture is being chosen, which the file dialog and its conversion take.
    choosing: bool,
    error: Option<SharedString>,
}

impl DraftPicture {
    pub(super) fn new(starting: Option<StartingPicture>) -> Self {
        Self {
            starting,
            chosen: None,
            choosing: false,
            error: None,
        }
    }

    /// The picture the draft shows: the one chosen in the editor, else the one it started with.
    pub(super) fn shown(&self) -> Option<&Arc<Image>> {
        self.chosen
            .as_ref()
            .or(self.starting.as_ref().map(StartingPicture::image))
    }

    /// Why the last picture chosen in the editor could not be used.
    pub(super) fn error(&self) -> Option<&SharedString> {
        self.error.as_ref()
    }

    /// Whether the user chose a picture, or is choosing one, which only a save stores.
    pub(super) fn is_changed(&self) -> bool {
        self.choosing || self.chosen.is_some()
    }

    /// Takes `png`, which a save stored, for the stored picture. `None` left that as it was.
    pub(super) fn continue_on(&mut self, png: Option<Vec<u8>>) {
        let Some(png) = png else {
            return;
        };
        self.chosen.take_if(|chosen| chosen.bytes == png);
        self.starting = Some(StartingPicture::Stored(shown_picture(png)));
    }

    /// Notes that the file dialog is about to open.
    pub(super) fn start_choosing(&mut self) {
        self.choosing = true;
        self.error = None;
    }

    /// Takes the picture chosen for the draft: `Ok(None)` when the user chose no file, or why
    /// the file could not be used.
    pub(super) fn chosen(&mut self, chosen: Result<Option<Vec<u8>>, String>) {
        self.choosing = false;
        match chosen {
            Ok(Some(png)) => self.chosen = Some(shown_picture(png)),
            Ok(None) => {}
            Err(message) => self.error = Some(message.into()),
        }
    }

    /// The PNG a save stores: the one chosen in the editor, else an unstored one the draft
    /// started with. `None` keeps the stored picture.
    pub(super) fn png_to_store(&self) -> Option<Vec<u8>> {
        let unstored = match &self.starting {
            Some(StartingPicture::Unstored(image)) => Some(image),
            Some(StartingPicture::Stored(_)) | None => None,
        };
        self.chosen
            .as_ref()
            .or(unstored)
            .map(|picture| picture.bytes.clone())
    }
}

/// The names headless tests find the identity header's parts by.
#[derive(Clone, Copy)]
pub(super) struct IdentitySelectors {
    pub(super) picture: &'static str,
    pub(super) picture_error: &'static str,
}

/// The draft's portrait, with Change picture… under it, beside the Name field of `head` and, under
/// that field, why a picture was refused. `monogram_name` is what the portrait shows without a
/// picture, and `choose` runs when Change picture… is pressed.
pub(super) fn identity_header<T: 'static>(
    monogram_name: &str,
    head: &DraftHead,
    picture: &DraftPicture,
    selectors: IdentitySelectors,
    choose: impl Fn(&mut T, &mut Context<T>) + 'static,
    cx: &Context<T>,
) -> Div {
    let portrait = rounded_portrait(
        monogram_name,
        picture.shown().cloned(),
        PICTURE_WIDTH,
        cx.theme().radius,
        MonogramText::scaled(PICTURE_WIDTH),
    );
    let change_picture = marked(
        selectors.picture,
        labelled_button(
            selectors.picture,
            Some(IconName::Image),
            "Change picture\u{2026}",
            None,
        )
        .disabled(picture.choosing)
        .on_click(cx.listener(move |editor, _, _, cx| choose(editor, cx))),
    );
    let name = head
        .name_field(div().text_sm(), cx)
        .flex_1()
        .min_w_0()
        .children(picture.error().map(|error| {
            feedback_line(
                selectors.picture_error,
                "Change picture",
                error.clone(),
                Tone::Failed,
                cx,
            )
        }));
    v_flex().gap_3().child(
        h_flex()
            .gap_4()
            .items_start()
            .child(
                v_flex()
                    .gap_2()
                    .items_start()
                    .child(portrait)
                    .child(change_picture),
            )
            .child(name),
    )
}
