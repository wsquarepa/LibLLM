//! The character editor's form: one scrolling page of the card's fields in four sections,
//! Identity, Definition, Greetings and Prompt, and the draft they spell. A picture chosen here is
//! part of the draft, which only a save stores. The alternate greetings are an ordered list of
//! long-text rows.

use std::sync::Arc;

use adamantine_app::session_prompt::{InvalidNoteDepth, parse_note_depth};
use adamantine_core::author_note::{AuthorNote, DEFAULT_DEPTH};
use adamantine_core::character::{CharacterCard, CharacterId};
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, FontWeight,
    Image, Pixels, Role, ScrollHandle, SharedString, Subscription, Window, div, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::switch::Switch;
use gpui_component::{ActiveTheme as _, Icon, h_flex, v_flex};
use gpui_kit_assets::IconName;

use super::detail::marked;
use super::draft_identity::{
    DraftPicture, IdentitySelectors, RoleSave, StartingPicture, identity_header,
};
use super::editor::{
    DraftHead, EditorEvent, EditorId, LibraryEditor, Refusal, editor_error, editor_footer,
};
use super::{CharacterRequest, Kind, LibraryEvent};
use crate::dialog_controls::icon_button;
use crate::long_text::{LongTextEvent, LongTextField, LongTextSelectors};
use crate::ordered_list::{Filtering, OrderedList, OrderedRow, RowMoved};

pub const CHARACTER_EDITOR_SELECTOR: &str = "character-editor";
/// The scrolling page that holds the sections.
pub const CHARACTER_EDITOR_FIELDS_SELECTOR: &str = "character-editor-fields";
/// The editor's Change picture…, which changes the draft's picture.
pub const CHARACTER_EDITOR_PICTURE_SELECTOR: &str = "character-editor-picture";
pub const CHARACTER_EDITOR_PICTURE_ERROR_SELECTOR: &str = "character-editor-picture-error";
pub const CHARACTER_EDITOR_GREETINGS_SELECTOR: &str = "character-editor-alternate-greetings";
pub const CHARACTER_EDITOR_ADD_GREETING_SELECTOR: &str = "character-editor-add-greeting";
pub const CHARACTER_EDITOR_DEPTH_SELECTOR: &str = "character-editor-note-depth";
pub const CHARACTER_EDITOR_DEPTH_ERROR_SELECTOR: &str = "character-editor-note-depth-error";
pub const CHARACTER_EDITOR_PIN_SELECTOR: &str = "character-editor-note-pin";

const IDENTITY_SELECTORS: IdentitySelectors = IdentitySelectors {
    picture: CHARACTER_EDITOR_PICTURE_SELECTOR,
    picture_error: CHARACTER_EDITOR_PICTURE_ERROR_SELECTOR,
};
const DEPTH_FIELD_WIDTH: Pixels = px(72.);
const DEPTH_HINT: &str = "0 = top";
const NEW_CHARACTER_TITLE: &str = "New character";
const NO_ALTERNATE_GREETINGS: &str = "No alternate greetings";
const GREETING_LABEL: &str = "Alternate greeting";
const REMOVE_GREETING: &str = "Remove greeting";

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

/// Names the text and the Expand of the alternate greeting at `position`, counting from 0.
fn greeting_text_selectors(position: usize) -> LongTextSelectors {
    LongTextSelectors {
        field: format!("character-editor-alternate-greeting-{position}-text").into(),
        expand: format!("character-editor-alternate-greeting-{position}-expand").into(),
    }
}

/// The visible label of the alternate greeting at `position`, counting from 0.
fn greeting_field_label(position: usize) -> String {
    format!("{GREETING_LABEL} {}", position + 1)
}

/// What a screen reader says for the alternate greeting row at `position` of `total`.
fn greeting_label(position: usize, total: usize) -> String {
    format!("{GREETING_LABEL} {} of {total}", position + 1)
}

/// The name of the Remove of the alternate greeting at `position`, counting from 0.
fn remove_greeting_label(position: usize) -> String {
    format!("{REMOVE_GREETING} {}", position + 1)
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
        self.selector_names().0
    }

    fn selectors(self) -> LongTextSelectors {
        let (field, expand) = self.selector_names();
        LongTextSelectors::new(field, expand)
    }

    /// The names of the field's text and its Expand.
    fn selector_names(self) -> (&'static str, &'static str) {
        match self {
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
        }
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
    pub(crate) picture: Option<StartingPicture>,
}

pub(crate) type CharacterSave = RoleSave<CharacterId>;

/// An alternate greeting's row: the focus the ordered list moves with it, and its text.
struct GreetingRow {
    focus: FocusHandle,
    text: Entity<LongTextField>,
    _changes: Subscription,
}

impl GreetingRow {
    /// The row at `position`, counting from 0.
    fn new(
        text: &str,
        position: usize,
        window: &mut Window,
        cx: &mut Context<CharacterEditor>,
    ) -> Self {
        let text = cx.new(|cx| {
            LongTextField::new(
                text,
                greeting_field_label(position),
                greeting_text_selectors(position),
                None,
                window,
                cx,
            )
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
    picture: DraftPicture,
    head: DraftHead,
    fields: [Entity<LongTextField>; CharacterField::ALL.len()],
    greetings: Vec<GreetingRow>,
    greeting_order: Entity<OrderedList>,
    greeting_scroll: ScrollHandle,
    /// The focus of "+ Add greeting", which takes it when the last greeting is removed.
    add_greeting_focus: FocusHandle,
    depth: Entity<InputState>,
    pinned: bool,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<EditorEvent> for CharacterEditor {}

impl CharacterEditor {
    /// A form that starts as `draft` and is unchanged until the user changes it.
    pub(super) fn new(draft: CharacterDraft, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let CharacterDraft { id, card, picture } = draft;
        let head = DraftHead::new(
            &card.name,
            NEW_CHARACTER_TITLE,
            "Character name",
            window,
            cx,
        );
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
        let mut subscriptions =
            vec![
                cx.subscribe(&depth, |editor: &mut Self, _, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change) {
                        editor.changed(cx);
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
            .enumerate()
            .map(|(position, greeting)| GreetingRow::new(greeting, position, window, cx))
            .collect();
        let greeting_order = cx.new(|_| OrderedList::default());
        subscriptions.push(cx.subscribe(&greeting_order, |editor, _, moved, cx| {
            editor.move_greeting(*moved, cx);
        }));
        Self {
            id,
            pinned: note.is_some_and(|note| note.at_top),
            original: card,
            picture: DraftPicture::new(picture),
            head,
            fields,
            greetings,
            greeting_order,
            greeting_scroll: ScrollHandle::new(),
            add_greeting_focus: cx.focus_handle().tab_stop(true),
            depth,
            _subscriptions: subscriptions,
        }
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

    /// The visible labels of the alternate greeting rows in order.
    pub fn alternate_greeting_labels(&self, cx: &App) -> Vec<String> {
        self.greetings
            .iter()
            .map(|row| row.text.read(cx).label().to_string())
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
        self.picture.shown()
    }

    /// Why the last picture chosen in the editor could not be used.
    pub fn picture_error(&self) -> Option<&str> {
        self.picture.error().map(SharedString::as_ref)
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

    /// What the form spells, or why its depth cannot be saved. An author's note with blank text
    /// is no note, and a blank alternate greeting is left out.
    fn draft(&self, cx: &App) -> Result<CharacterSave, InvalidNoteDepth> {
        let depth = self.typed_depth(cx)?;
        let about = self.value(CharacterField::About, cx);
        let card = CharacterCard {
            name: self.head.name(cx),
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
        Ok(CharacterSave {
            id: self.id.clone(),
            document: card,
            picture_png: self.picture.png_to_store(),
        })
    }

    /// Shows the picture chosen for the draft: `Ok(None)` when the user chose no file, or why
    /// the file could not be used.
    pub(super) fn picture_chosen(
        &mut self,
        chosen: Result<Option<Vec<u8>>, String>,
        cx: &mut Context<Self>,
    ) {
        self.picture.chosen(chosen);
        cx.notify();
    }

    fn choose_picture(&mut self, cx: &mut Context<Self>) {
        self.picture.start_choosing();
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
            LongTextEvent::Changed => self.changed(cx),
            LongTextEvent::Resized => cx.notify(),
            LongTextEvent::Blurred => {}
        }
    }

    /// Names every greeting row's field after its position, once a row moved.
    fn renumber_greetings(&self, cx: &mut Context<Self>) {
        for (position, row) in self.greetings.iter().enumerate() {
            row.text.update(cx, |text, cx| {
                text.rename(
                    greeting_field_label(position).into(),
                    greeting_text_selectors(position),
                    cx,
                );
            });
        }
    }

    /// Adds a blank alternate greeting at the end, with the focus in it.
    fn add_greeting(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let row = GreetingRow::new("", self.greetings.len(), window, cx);
        row.focus_text(window, cx);
        self.greetings.push(row);
        self.changed(cx);
    }

    /// Removes the alternate greeting at `index`. The focus moves to the greeting that takes its
    /// place, else the one before it, else "+ Add greeting".
    fn remove_greeting(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if index >= self.greetings.len() {
            return;
        }
        self.greetings.remove(index);
        self.renumber_greetings(cx);
        match self.greetings.get(index).or(self.greetings.last()) {
            Some(row) => row.focus_text(window, cx),
            None => window.focus(&self.add_greeting_focus, cx),
        }
        self.changed(cx);
    }

    fn move_greeting(&mut self, RowMoved(from, to): RowMoved, cx: &mut Context<Self>) {
        if from >= self.greetings.len() || to >= self.greetings.len() {
            return;
        }
        let row = self.greetings.remove(from);
        self.greetings.insert(to, row);
        self.renumber_greetings(cx);
        self.changed(cx);
    }

    /// Clears the refusal of the last save, as the draft it was about changed.
    fn changed(&mut self, cx: &mut Context<Self>) {
        self.head.clear();
        cx.notify();
    }

    fn toggle_pin(&mut self, cx: &mut Context<Self>) {
        self.pinned = !self.pinned;
        self.changed(cx);
    }

    fn section(title: &'static str, cx: &App) -> impl IntoElement {
        div()
            .pt_2()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(cx.theme().muted_foreground)
            .child(title)
    }

    fn identity(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        identity_header(
            &self.original.name,
            &self.head,
            &self.picture,
            IDENTITY_SELECTORS,
            Self::choose_picture,
            cx,
        )
        .child(self.field(CharacterField::About).clone())
    }

    /// A greeting row's content: its field and its Remove.
    fn greeting_row(&self, index: usize, cx: &Context<Self>) -> impl IntoElement + use<> {
        let remove_label = remove_greeting_label(index);
        let remove = icon_button(
            ("remove-greeting", index),
            Icon::new(IconName::Trash).text_color(cx.theme().danger),
            remove_label.clone(),
        )
        .ghost()
        .tooltip(remove_label)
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
            .children(editor_error(
                CHARACTER_EDITOR_DEPTH_ERROR_SELECTOR,
                depth_error.map(SharedString::from),
                cx,
            ))
    }

    /// The four sections on one scrolling page.
    fn page(&self, cx: &Context<Self>) -> AnyElement {
        let field = |field: CharacterField| self.field(field).clone();
        v_flex()
            .id(CHARACTER_EDITOR_FIELDS_SELECTOR)
            .debug_selector(|| CHARACTER_EDITOR_FIELDS_SELECTOR.to_owned())
            .track_scroll(self.head.page())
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

impl LibraryEditor for CharacterEditor {
    const KIND: Kind = Kind::Character;

    fn head(&self) -> &DraftHead {
        &self.head
    }

    fn head_mut(&mut self) -> &mut DraftHead {
        &mut self.head
    }

    fn is_dirty(&self, cx: &App) -> bool {
        self.head.name(cx) != self.original.name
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
            || self.picture.is_changed()
    }

    fn save(
        &mut self,
        editor: EditorId,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<LibraryEvent, Refusal> {
        let save = self
            .draft(cx)
            .map_err(|error| Refusal::Form(error.to_string()))?;
        Ok(LibraryEvent::Character(CharacterRequest::Save(
            editor,
            Box::new(save),
        )))
    }

    fn collapse(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.expanded(cx)
            .is_some_and(|field| field.update(cx, |field, cx| field.collapse(window, cx)))
    }
}

impl Render for CharacterEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match self.expanded(cx) {
            Some(field) => v_flex().flex_1().min_h_0().child(field).into_any_element(),
            None => self.page(cx),
        };
        v_flex()
            .debug_selector(|| CHARACTER_EDITOR_SELECTOR.to_owned())
            .size_full()
            .gap_3()
            .child(body)
            .children(self.head.error_line(cx))
            .child(editor_footer(None, cx))
    }
}
