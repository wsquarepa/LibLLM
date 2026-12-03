//! The character editor's form: one scrolling page of the card's fields in four sections,
//! Identity, Definition, Greetings and Prompt, and the draft they spell. A picture chosen here is
//! part of the draft, which only a save stores. The alternate greetings are an ordered list of
//! long-text rows.

use std::sync::Arc;

use adamantine_app::session_prompt::{InvalidNoteDepth, parse_note_depth};
use adamantine_core::author_note::{AuthorNote, DEFAULT_DEPTH};
use adamantine_core::character::{CharacterCard, CharacterId};
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable as _,
    FontWeight, Image, ImageFormat, Pixels, Role, ScrollHandle, SharedString, Subscription, Window,
    div, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Escape, Input, InputEvent, InputState};
use gpui_component::switch::Switch;
use gpui_component::{ActiveTheme as _, Disableable as _, Icon, h_flex, v_flex};
use gpui_kit_assets::IconName;

use super::detail::marked;
use super::editing::{EditorEvent, FooterSelectors, FormState, editor_error, editor_footer};
use crate::dialog_controls::{icon_button, labelled_button};
use crate::long_text::{ExpandLongText, LongTextEvent, LongTextField, LongTextSelectors};
use crate::ordered_list::{Filtering, OrderedList, OrderedRow, RowMoved};
use crate::portrait::{MonogramText, rounded_portrait};

pub const CHARACTER_EDITOR_SELECTOR: &str = "character-editor";
/// The scrolling page that holds the sections.
pub const CHARACTER_EDITOR_FIELDS_SELECTOR: &str = "character-editor-fields";
pub const CHARACTER_EDITOR_NAME_SELECTOR: &str = "character-editor-name";
pub const CHARACTER_EDITOR_NAME_ERROR_SELECTOR: &str = "character-editor-name-error";
/// The editor's Change picture…, which changes the draft's picture.
pub const CHARACTER_EDITOR_PICTURE_SELECTOR: &str = "character-editor-picture";
pub const CHARACTER_EDITOR_PICTURE_ERROR_SELECTOR: &str = "character-editor-picture-error";
pub const CHARACTER_EDITOR_GREETINGS_SELECTOR: &str = "character-editor-alternate-greetings";
pub const CHARACTER_EDITOR_ADD_GREETING_SELECTOR: &str = "character-editor-add-greeting";
pub const CHARACTER_EDITOR_DEPTH_SELECTOR: &str = "character-editor-note-depth";
pub const CHARACTER_EDITOR_DEPTH_ERROR_SELECTOR: &str = "character-editor-note-depth-error";
pub const CHARACTER_EDITOR_PIN_SELECTOR: &str = "character-editor-note-pin";
pub const CHARACTER_EDITOR_ERROR_SELECTOR: &str = "character-editor-error";
pub const CHARACTER_EDITOR_CANCEL_SELECTOR: &str = "character-editor-cancel";
pub const CHARACTER_EDITOR_SAVE_SELECTOR: &str = "character-editor-save";

const FOOTER_SELECTORS: FooterSelectors = FooterSelectors {
    cancel: CHARACTER_EDITOR_CANCEL_SELECTOR,
    save: CHARACTER_EDITOR_SAVE_SELECTOR,
};
const PICTURE_WIDTH: Pixels = px(80.);
const DEPTH_FIELD_WIDTH: Pixels = px(72.);
const DEPTH_HINT: &str = "0 = top";
const NEW_CHARACTER_TITLE: &str = "New character";
const NO_ALTERNATE_GREETINGS: &str = "No alternate greetings";
const GREETING_LABEL: &str = "Alternate greeting";
const REMOVE_GREETING: &str = "Remove greeting";
/// Every greeting row's field has these names; tests find a row's field and Remove by position
/// with [`alternate_greeting_selector`] and [`remove_greeting_selector`].
const GREETING_SELECTORS: LongTextSelectors = LongTextSelectors {
    field: "character-editor-alternate-greeting-text",
    expand: "character-editor-alternate-greeting-expand",
};

/// Names the field of the alternate greeting at `position`, counting from 0, so headless tests
/// can find it.
pub fn alternate_greeting_selector(position: usize) -> String {
    format!("character-editor-alternate-greeting-{position}")
}

/// Names the Remove of the alternate greeting at `position`, counting from 0, so headless tests
/// can find it.
pub fn remove_greeting_selector(position: usize) -> String {
    format!("character-editor-remove-greeting-{position}")
}

/// What a screen reader says for the alternate greeting row at `position` of `total`.
fn greeting_label(position: usize, total: usize) -> String {
    format!("{GREETING_LABEL} {} of {total}", position + 1)
}

/// A multiline field of the card, each the shared long-text field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CharacterField {
    About,
    Description,
    Personality,
    Scenario,
    ExampleMessages,
    FirstMessage,
    SystemPrompt,
    PostHistoryInstructions,
    AuthorsNote,
}

impl CharacterField {
    const ALL: [Self; 9] = [
        Self::About,
        Self::Description,
        Self::Personality,
        Self::Scenario,
        Self::ExampleMessages,
        Self::FirstMessage,
        Self::SystemPrompt,
        Self::PostHistoryInstructions,
        Self::AuthorsNote,
    ];

    fn index(self) -> usize {
        self as usize
    }

    fn label(self) -> &'static str {
        match self {
            Self::About => "About",
            Self::Description => "Description",
            Self::Personality => "Personality",
            Self::Scenario => "Scenario",
            Self::ExampleMessages => "Example messages",
            Self::FirstMessage => "First message",
            Self::SystemPrompt => "System prompt",
            Self::PostHistoryInstructions => "Post-history instructions",
            Self::AuthorsNote => "Author's note",
        }
    }

    /// Names the field's text so headless tests can find it.
    pub fn selector(self) -> &'static str {
        self.selectors().field
    }

    fn selectors(self) -> LongTextSelectors {
        let (field, expand) = match self {
            Self::About => ("character-editor-about", "character-editor-about-expand"),
            Self::Description => (
                "character-editor-description",
                "character-editor-description-expand",
            ),
            Self::Personality => (
                "character-editor-personality",
                "character-editor-personality-expand",
            ),
            Self::Scenario => (
                "character-editor-scenario",
                "character-editor-scenario-expand",
            ),
            Self::ExampleMessages => (
                "character-editor-example-messages",
                "character-editor-example-messages-expand",
            ),
            Self::FirstMessage => (
                "character-editor-first-message",
                "character-editor-first-message-expand",
            ),
            Self::SystemPrompt => (
                "character-editor-system-prompt",
                "character-editor-system-prompt-expand",
            ),
            Self::PostHistoryInstructions => (
                "character-editor-post-history",
                "character-editor-post-history-expand",
            ),
            Self::AuthorsNote => ("character-editor-note", "character-editor-note-expand"),
        };
        LongTextSelectors { field, expand }
    }

    /// The card's text for the field.
    fn of(self, card: &CharacterCard) -> &str {
        match self {
            Self::About => card.about().unwrap_or_default(),
            Self::Description => &card.description,
            Self::Personality => &card.personality,
            Self::Scenario => &card.scenario,
            Self::ExampleMessages => &card.mes_example,
            Self::FirstMessage => &card.first_mes,
            Self::SystemPrompt => &card.system_prompt,
            Self::PostHistoryInstructions => &card.post_history_instructions,
            Self::AuthorsNote => card
                .author_note
                .as_ref()
                .map_or("", |note| note.text.as_str()),
        }
    }
}

/// What the editor opens on: a card and the picture shown for it. `id` is the stored card it
/// edits, or `None` for a new one that only a save stores, with its `picture`.
pub(crate) struct CharacterDraft {
    pub(crate) id: Option<CharacterId>,
    pub(crate) card: CharacterCard,
    pub(crate) picture: Option<Arc<Image>>,
}

/// What a save stores: the card, and a picture chosen in the editor as PNG bytes, which
/// replaces the stored one. Without one the stored picture stays. `id` is the stored card to
/// overwrite, or `None` to store a new one.
#[derive(Clone, Debug)]
pub(crate) struct CharacterSave {
    pub(crate) id: Option<CharacterId>,
    pub(crate) card: CharacterCard,
    pub(crate) picture_png: Option<Vec<u8>>,
}

/// An alternate greeting's row: the focus the ordered list moves with it, and its text.
struct GreetingRow {
    focus: FocusHandle,
    text: Entity<LongTextField>,
    _changes: Subscription,
}

impl GreetingRow {
    fn new(text: &str, window: &mut Window, cx: &mut Context<CharacterEditor>) -> Self {
        let text = cx.new(|cx| {
            LongTextField::new(text, GREETING_LABEL, GREETING_SELECTORS, None, window, cx)
        });
        Self {
            focus: cx.focus_handle(),
            _changes: cx.subscribe(&text, CharacterEditor::long_text_event),
            text,
        }
    }

    fn focus_text(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.text.read(cx).focus_handle(cx), cx);
    }
}

pub struct CharacterEditor {
    id: Option<CharacterId>,
    /// The card as it started, which the form is compared with to tell whether it changed.
    original: CharacterCard,
    stored_picture: Option<Arc<Image>>,
    /// The picture chosen in the editor, which a save stores.
    chosen_picture: Option<Arc<Image>>,
    /// Whether a picture is being chosen, which the file dialog and its conversion take.
    choosing_picture: bool,
    picture_error: Option<SharedString>,
    name: Entity<InputState>,
    fields: [Entity<LongTextField>; CharacterField::ALL.len()],
    greetings: Vec<GreetingRow>,
    greeting_order: Entity<OrderedList>,
    greeting_scroll: ScrollHandle,
    /// The focus of "+ Add greeting", which takes it when the last greeting is removed.
    add_greeting_focus: FocusHandle,
    depth: Entity<InputState>,
    pinned: bool,
    page: ScrollHandle,
    /// Why the last save was refused, shown at the foot, unless it was the name.
    error: Option<SharedString>,
    /// Why the last save refused the name, shown at the Name field.
    name_error: Option<SharedString>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<EditorEvent> for CharacterEditor {}

impl CharacterEditor {
    /// A form that starts as `draft` and is unchanged until the user changes it.
    pub(super) fn new(draft: CharacterDraft, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let CharacterDraft { id, card, picture } = draft;
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("Character name"));
        name.update(cx, |name, cx| name.set_value(card.name.clone(), window, cx));
        let fields = CharacterField::ALL.map(|field| {
            cx.new(|cx| {
                LongTextField::new(
                    field.of(&card),
                    field.label(),
                    field.selectors(),
                    None,
                    window,
                    cx,
                )
            })
        });
        let note = card.author_note.as_ref();
        let depth = cx.new(|cx| {
            let mut input = InputState::new(window, cx);
            let shown = note.map_or(DEFAULT_DEPTH, |note| note.depth);
            input.set_value(shown.to_string(), window, cx);
            input
        });
        let mut subscriptions = vec![
            cx.subscribe(&name, |editor: &mut Self, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    editor.clear_errors(cx);
                }
            }),
            cx.subscribe(&depth, |editor: &mut Self, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    editor.clear_errors(cx);
                }
            }),
        ];
        subscriptions.extend(
            fields
                .iter()
                .map(|field| cx.subscribe(field, Self::long_text_event)),
        );
        let greetings = card
            .alternate_greetings
            .iter()
            .map(|greeting| GreetingRow::new(greeting, window, cx))
            .collect();
        let greeting_order = cx.new(|_| OrderedList::default());
        subscriptions.push(cx.subscribe(&greeting_order, |editor, _, moved, cx| {
            editor.move_greeting(*moved, cx);
        }));
        Self {
            id,
            pinned: note.is_some_and(|note| note.at_top),
            original: card,
            stored_picture: picture,
            chosen_picture: None,
            choosing_picture: false,
            picture_error: None,
            name,
            fields,
            greetings,
            greeting_order,
            greeting_scroll: ScrollHandle::new(),
            add_greeting_focus: cx.focus_handle().tab_stop(true),
            depth,
            page: ScrollHandle::new(),
            error: None,
            name_error: None,
            _subscriptions: subscriptions,
        }
    }

    pub(super) fn name_focus(&self, cx: &App) -> FocusHandle {
        self.name.read(cx).focus_handle(cx)
    }

    /// The name the draft started with, or that it is a new character when it started unnamed.
    /// The breadcrumb and the unsaved-changes guard use it.
    pub(super) fn title(&self) -> &str {
        if self.original.name.is_empty() {
            NEW_CHARACTER_TITLE
        } else {
            &self.original.name
        }
    }

    /// The text the Name field holds.
    pub fn name(&self, cx: &App) -> String {
        self.name.read(cx).value().to_string()
    }

    /// The text `field` holds.
    pub fn value(&self, field: CharacterField, cx: &App) -> String {
        self.field(field).read(cx).value(cx)
    }

    /// The live token count under `field`.
    pub fn token_line(&self, field: CharacterField, cx: &App) -> String {
        self.field(field).read(cx).token_line(cx)
    }

    /// The field that fills the editor, if one does.
    pub fn expanded_field(&self, cx: &App) -> Option<CharacterField> {
        CharacterField::ALL
            .into_iter()
            .find(|field| self.field(*field).read(cx).is_expanded())
    }

    /// The texts of the alternate greeting rows in order, blank ones included.
    pub fn alternate_greetings(&self, cx: &App) -> Vec<String> {
        self.greetings
            .iter()
            .map(|row| row.text.read(cx).value(cx))
            .collect()
    }

    /// The card's field or alternate greeting that fills the editor, if one does.
    fn expanded(&self, cx: &App) -> Option<Entity<LongTextField>> {
        self.fields
            .iter()
            .chain(self.greetings.iter().map(|row| &row.text))
            .find(|field| field.read(cx).is_expanded())
            .cloned()
    }

    /// The text the author's note depth field holds.
    pub fn depth(&self, cx: &App) -> String {
        self.depth.read(cx).value().to_string()
    }

    /// Why the depth field holds no depth a note can be inserted at. A pinned note has no depth,
    /// so it has no error either.
    pub fn depth_error(&self, cx: &App) -> Option<String> {
        self.typed_depth(cx).err().map(|error| error.to_string())
    }

    /// The picture the draft shows: the one chosen in the editor, else the stored one.
    pub fn picture(&self) -> Option<&Arc<Image>> {
        self.chosen_picture
            .as_ref()
            .or(self.stored_picture.as_ref())
    }

    /// Why the last picture chosen in the editor could not be used.
    pub fn picture_error(&self) -> Option<&str> {
        self.picture_error.as_deref()
    }

    /// Why the last save refused the name.
    pub fn name_error(&self) -> Option<&str> {
        self.name_error.as_deref()
    }

    /// Why the last save was refused, unless it was the name.
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    fn field(&self, field: CharacterField) -> &Entity<LongTextField> {
        &self.fields[field.index()]
    }

    /// The depth the field holds, or, for a pinned note, the depth the note keeps for when it is
    /// unpinned: the one typed when it is one, else the one it started with.
    fn typed_depth(&self, cx: &App) -> Result<u32, InvalidNoteDepth> {
        let typed = parse_note_depth(self.depth.read(cx).value().as_str());
        if self.pinned {
            Ok(typed.unwrap_or_else(|_| self.original_depth()))
        } else {
            typed
        }
    }

    fn original_depth(&self) -> u32 {
        self.original
            .author_note
            .as_ref()
            .map_or(DEFAULT_DEPTH, |note| note.depth)
    }

    pub(super) fn is_dirty(&self, cx: &App) -> bool {
        self.name(cx) != self.original.name
            || CharacterField::ALL
                .into_iter()
                .any(|field| self.value(field, cx) != field.of(&self.original))
            || self.depth(cx) != self.original_depth().to_string()
            || self.pinned
                != self
                    .original
                    .author_note
                    .as_ref()
                    .is_some_and(|note| note.at_top)
            || self.alternate_greetings(cx) != self.original.alternate_greetings
            || self.chosen_picture.is_some()
    }

    /// What the form spells, or why its depth cannot be saved. An author's note with blank text
    /// is no note, and a blank alternate greeting is left out.
    pub(super) fn draft(&self, cx: &App) -> Result<CharacterSave, InvalidNoteDepth> {
        let depth = self.typed_depth(cx)?;
        let about = self.value(CharacterField::About, cx);
        let card = CharacterCard {
            name: self.name(cx),
            description: self.value(CharacterField::Description, cx),
            creator_notes: (!about.trim().is_empty()).then_some(about),
            personality: self.value(CharacterField::Personality, cx),
            scenario: self.value(CharacterField::Scenario, cx),
            first_mes: self.value(CharacterField::FirstMessage, cx),
            mes_example: self.value(CharacterField::ExampleMessages, cx),
            system_prompt: self.value(CharacterField::SystemPrompt, cx),
            post_history_instructions: self.value(CharacterField::PostHistoryInstructions, cx),
            alternate_greetings: self
                .alternate_greetings(cx)
                .into_iter()
                .filter(|greeting| !greeting.trim().is_empty())
                .collect(),
            author_note: AuthorNote::from_row_parts(
                Some(self.value(CharacterField::AuthorsNote, cx)),
                depth,
                self.pinned,
            ),
        };
        // A new card has no stored picture to keep, so the one it started with is stored.
        let started_with = self
            .id
            .is_none()
            .then_some(self.stored_picture.as_ref())
            .flatten();
        Ok(CharacterSave {
            id: self.id.clone(),
            card,
            picture_png: self
                .chosen_picture
                .as_ref()
                .or(started_with)
                .map(|picture| picture.bytes.clone()),
        })
    }

    pub(super) fn fail(&mut self, message: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.error = Some(message.into());
        cx.notify();
    }

    /// Shows at the Name field why the name was refused, with the focus there to change it and
    /// the page back at its top, where the field is.
    pub(super) fn fail_name(
        &mut self,
        message: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.collapse(window, cx);
        self.name_error = Some(message.into());
        self.page.set_offset(gpui::Point::default());
        self.name.update(cx, |name, cx| name.focus(window, cx));
        cx.notify();
    }

    /// Shows the picture chosen for the draft: `Ok(None)` when the user chose no file, or why
    /// the file could not be used.
    pub(super) fn picture_chosen(
        &mut self,
        chosen: Result<Option<Vec<u8>>, String>,
        cx: &mut Context<Self>,
    ) {
        self.choosing_picture = false;
        match chosen {
            Ok(Some(png)) => {
                self.chosen_picture = Some(Arc::new(Image::from_bytes(ImageFormat::Png, png)));
            }
            Ok(None) => {}
            Err(message) => self.picture_error = Some(message.into()),
        }
        cx.notify();
    }

    fn choose_picture(&mut self, cx: &mut Context<Self>) {
        self.choosing_picture = true;
        self.picture_error = None;
        cx.emit(EditorEvent::ChoosePicture);
        cx.notify();
    }

    fn long_text_event(
        &mut self,
        _: Entity<LongTextField>,
        event: &LongTextEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            LongTextEvent::Changed => self.clear_errors(cx),
            LongTextEvent::Resized => cx.notify(),
            LongTextEvent::Blurred => {}
        }
    }

    /// Adds a blank alternate greeting at the end, with the focus in it.
    fn add_greeting(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let row = GreetingRow::new("", window, cx);
        row.focus_text(window, cx);
        self.greetings.push(row);
        self.clear_errors(cx);
        cx.notify();
    }

    /// Removes the alternate greeting at `index`. The focus moves to the greeting that takes its
    /// place, else the one before it, else "+ Add greeting".
    fn remove_greeting(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if index >= self.greetings.len() {
            return;
        }
        self.greetings.remove(index);
        match self.greetings.get(index).or(self.greetings.last()) {
            Some(row) => row.focus_text(window, cx),
            None => window.focus(&self.add_greeting_focus, cx),
        }
        self.clear_errors(cx);
        cx.notify();
    }

    fn move_greeting(&mut self, RowMoved(from, to): RowMoved, cx: &mut Context<Self>) {
        if from >= self.greetings.len() || to >= self.greetings.len() {
            return;
        }
        let row = self.greetings.remove(from);
        self.greetings.insert(to, row);
        self.clear_errors(cx);
        cx.notify();
    }

    fn clear_errors(&mut self, cx: &mut Context<Self>) {
        let cleared = self.error.take().is_some() | self.name_error.take().is_some();
        if cleared {
            cx.notify();
        }
    }

    /// Leaves the expanded field for the form. Returns whether one was expanded.
    pub(super) fn collapse(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(field) = self.expanded(cx) else {
            return false;
        };
        field.update(cx, |field, cx| field.collapse(window, cx))
    }

    fn toggle_pin(&mut self, cx: &mut Context<Self>) {
        self.pinned = !self.pinned;
        self.clear_errors(cx);
        cx.notify();
    }

    fn section(title: &'static str, cx: &App) -> impl IntoElement {
        div()
            .pt_2()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(cx.theme().muted_foreground)
            .child(title)
    }

    fn identity(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let picture = rounded_portrait(
            &self.original.name,
            self.picture().cloned(),
            PICTURE_WIDTH,
            cx.theme().radius,
            MonogramText::scaled(PICTURE_WIDTH),
        );
        let change_picture = marked(
            CHARACTER_EDITOR_PICTURE_SELECTOR,
            labelled_button(
                CHARACTER_EDITOR_PICTURE_SELECTOR,
                Some(IconName::Image),
                "Change picture\u{2026}",
                None,
            )
            .disabled(self.choosing_picture)
            .on_click(cx.listener(|editor, _, _, cx| editor.choose_picture(cx))),
        );
        let name = v_flex()
            .flex_1()
            .min_w_0()
            .gap_1()
            .child(div().text_sm().child("Name"))
            .child(marked(
                CHARACTER_EDITOR_NAME_SELECTOR,
                Input::new(&self.name).aria_label("Name"),
            ))
            .children(self.name_error.clone().map(|error| {
                alert(CHARACTER_EDITOR_NAME_ERROR_SELECTOR, error, cx).into_any_element()
            }));
        v_flex()
            .gap_3()
            .child(
                h_flex()
                    .gap_4()
                    .items_start()
                    .child(
                        v_flex()
                            .gap_2()
                            .items_start()
                            .child(picture)
                            .child(change_picture),
                    )
                    .child(name),
            )
            .children(self.picture_error.clone().map(|error| {
                alert(CHARACTER_EDITOR_PICTURE_ERROR_SELECTOR, error, cx).into_any_element()
            }))
            .child(self.field(CharacterField::About).clone())
    }

    /// A greeting row's content: its field and its Remove.
    fn greeting_row(&self, index: usize, cx: &Context<Self>) -> impl IntoElement + use<> {
        let remove = icon_button(
            "remove-greeting",
            Icon::new(IconName::Trash).text_color(cx.theme().danger),
            REMOVE_GREETING,
        )
        .ghost()
        .tooltip(REMOVE_GREETING)
        .on_click(cx.listener(move |editor, _, window, cx| {
            editor.remove_greeting(index, window, cx);
        }));
        h_flex()
            .flex_1()
            .min_w_0()
            .gap_2()
            .items_start()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .debug_selector(move || alternate_greeting_selector(index))
                    .child(self.greetings[index].text.clone()),
            )
            .child(
                div()
                    .debug_selector(move || remove_greeting_selector(index))
                    .child(remove),
            )
    }

    fn alternate_greetings_list(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let total = self.greetings.len();
        let rows: Vec<_> = self
            .greetings
            .iter()
            .enumerate()
            .map(|(index, row)| OrderedRow {
                focus: row.focus.clone(),
                label: greeting_label(index, total).into(),
                selected: false,
                content: self.greeting_row(index, cx),
            })
            .collect();
        let add = Button::new(CHARACTER_EDITOR_ADD_GREETING_SELECTOR)
            .label("+ Add greeting")
            .track_focus(&self.add_greeting_focus)
            .on_click(cx.listener(|editor, _, window, cx| editor.add_greeting(window, cx)));
        v_flex()
            .id(CHARACTER_EDITOR_GREETINGS_SELECTOR)
            .debug_selector(|| CHARACTER_EDITOR_GREETINGS_SELECTOR.to_owned())
            .role(Role::Group)
            .aria_label("Alternate greetings")
            .gap_1()
            .child(div().child("Alternate greetings"))
            .when(self.greetings.is_empty(), |list| {
                list.child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(NO_ALTERNATE_GREETINGS),
                )
            })
            // A block, not a flex column, so the list is as tall as its rows on the scrolling page
            // rather than shrinking to fit it.
            .child(div().child(OrderedList::render(
                &self.greeting_order,
                rows,
                Filtering::ShowsAll,
                &self.greeting_scroll,
                cx,
            )))
            .child(marked(CHARACTER_EDITOR_ADD_GREETING_SELECTOR, add))
    }

    fn note_placement(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let depth_error = self.depth_error(cx);
        let depth = h_flex()
            .gap_2()
            .items_center()
            .child(div().text_sm().child("Insert at depth"))
            .child(
                marked(
                    CHARACTER_EDITOR_DEPTH_SELECTOR,
                    Input::new(&self.depth)
                        .aria_label("Insert at depth")
                        .disabled(self.pinned),
                )
                .w(DEPTH_FIELD_WIDTH),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(DEPTH_HINT),
            );
        let pin = marked(
            CHARACTER_EDITOR_PIN_SELECTOR,
            Switch::new(CHARACTER_EDITOR_PIN_SELECTOR)
                .checked(self.pinned)
                .label("Pin above history")
                .on_click(cx.listener(|editor, _: &bool, _, cx| editor.toggle_pin(cx))),
        );
        v_flex()
            .gap_2()
            .child(h_flex().gap_4().flex_wrap().child(depth).child(pin))
            .children(depth_error.map(|error| {
                alert(CHARACTER_EDITOR_DEPTH_ERROR_SELECTOR, error.into(), cx).into_any_element()
            }))
    }

    /// The four sections on one scrolling page.
    fn page(&self, cx: &Context<Self>) -> AnyElement {
        let field = |field: CharacterField| self.field(field).clone();
        v_flex()
            .id(CHARACTER_EDITOR_FIELDS_SELECTOR)
            .debug_selector(|| CHARACTER_EDITOR_FIELDS_SELECTOR.to_owned())
            .track_scroll(&self.page)
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .gap_3()
            .child(Self::section("Identity", cx))
            .child(self.identity(cx))
            .child(Self::section("Definition", cx))
            .child(field(CharacterField::Description))
            .child(field(CharacterField::Personality))
            .child(field(CharacterField::Scenario))
            .child(field(CharacterField::ExampleMessages))
            .child(Self::section("Greetings", cx))
            .child(field(CharacterField::FirstMessage))
            .child(self.alternate_greetings_list(cx))
            .child(Self::section("Prompt", cx))
            .child(field(CharacterField::SystemPrompt))
            .child(field(CharacterField::PostHistoryInstructions))
            .child(field(CharacterField::AuthorsNote))
            .child(self.note_placement(cx))
            .into_any_element()
    }
}

/// Why something was refused, named by `selector`, under what it refused.
pub(super) fn alert(selector: &'static str, message: SharedString, cx: &App) -> impl IntoElement {
    div()
        .id(selector)
        .debug_selector(move || selector.to_owned())
        .role(Role::Alert)
        .text_sm()
        .text_color(cx.theme().danger)
        .child(message)
}

impl Render for CharacterEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let expanded = self.expanded(cx);
        let is_expanded = expanded.is_some();
        let body = match expanded {
            Some(field) => v_flex().flex_1().min_h_0().child(field).into_any_element(),
            None => self.page(cx),
        };
        v_flex()
            .debug_selector(|| CHARACTER_EDITOR_SELECTOR.to_owned())
            .size_full()
            .gap_3()
            .when(is_expanded, |editor| {
                editor.capture_action(cx.listener(|editor, _: &Escape, window, cx| {
                    editor.collapse(window, cx);
                    cx.stop_propagation();
                }))
            })
            // The field toggles itself while it has the focus; anywhere else in the editor the
            // shortcut only collapses it.
            .on_action(cx.listener(|editor, _: &ExpandLongText, window, cx| {
                if !editor.collapse(window, cx) {
                    cx.propagate();
                }
            }))
            .child(body)
            .children(editor_error(
                CHARACTER_EDITOR_ERROR_SELECTOR,
                self.error.clone(),
                cx,
            ))
            .child(editor_footer(
                FOOTER_SELECTORS,
                None,
                FormState::Editing,
                cx,
            ))
    }
}
