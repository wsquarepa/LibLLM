//! The editor that opens in place inside the Library, and every way of leaving it. A draft that
//! changed is only left through the unsaved-changes guard.

use std::rc::Rc;

use adamantine_core::preset::{Diagnostic, Severity};
use adamantine_core::text::{error_chain, folded_name};
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, EntityId, EventEmitter, FocusHandle,
    FontWeight, Role, SharedString, Subscription, Window, div, prelude::*,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Escape;
use gpui_component::{ActiveTheme as _, IconName, Sizable as _, h_flex, v_flex};
use uuid::Uuid;

use super::character_editor::CharacterEditor;
use super::context_editor::ContextEditor;
use super::global_preset_list::{GlobalDraft, GlobalPresetChange, LibraryPreset};
use super::instruct_editor::InstructEditor;
use super::macro_editor::MacroEditor;
use super::persona_editor::PersonaEditor;
use super::reasoning_editor::ReasoningEditor;
use super::regex_editor::{RegexDraft, RegexEditor};
use super::sampling_editor::{PresetDraft, SamplingEditor};
use super::system_prompt_editor::{SystemPromptEditor, SystemPromptEditorStart, SystemPromptSaved};
use super::theme_editor::ThemeEditor;
use super::turn_prompt_preview::{Pace, PreviewWanted, TurnPromptPreviewPane};
use super::world_book_editor::WorldBookEditor;
use super::{
    CharacterRequest, Kind, Library, LibraryEvent, MacroRequest, PersonaRequest, PresetRequest,
    RegexRequest, SaveDraft, SystemPromptRequest, ThemeDraftRequest, WorldBookRequest,
};
use crate::app_view::{Quit, feedback};
use crate::confirm::{self, UnsavedChoice};
use crate::keyboard::{LIBRARY_EDITOR_CONTEXT, LIBRARY_FORM_CONTEXT};
use crate::settings_modal::Section;

pub const EDITOR_BACK_SELECTOR: &str = "library-editor-back";
pub const BREADCRUMB_SELECTOR: &str = "library-breadcrumb";

/// Opens an editor with `open`, which fills it from the rows, once they show every change asked
/// for before: a draft of a row that a change under way replaces would put the old one back.
pub(super) fn open_once_stored(
    cx: &mut Context<Library>,
    open: impl Fn(&mut Library, &mut Window, &mut Context<Library>) + 'static,
) {
    cx.emit(LibraryEvent::OnceStored(Rc::new(open)));
}

/// Names the open editor that asked for a save, so that the answer reaches it and no editor opened
/// since.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct EditorId {
    form: EntityId,
    kind: Kind,
}

impl EditorId {
    /// The title of the toast about a draft that was not stored once its editor is gone.
    fn save_failed(self) -> &'static str {
        match self.kind {
            Kind::Character => "Could not save the character",
            Kind::Persona => "Could not save the persona",
            Kind::WorldBook => "Could not save the World book",
            Kind::SamplingPreset
            | Kind::InstructPreset
            | Kind::ContextPreset
            | Kind::ReasoningPreset => "Could not save the preset",
            Kind::SystemPrompt => "Could not save the system prompt",
            Kind::RegexRule => "Could not save the rule",
            Kind::Macro => "Could not save the macro",
            Kind::Theme => "Could not save the theme",
        }
    }
}

/// Where the user is going when they leave an editor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Leave {
    ToList,
    CloseLibrary,
    CloseWindow,
    /// Settings, which replaces every other dialog.
    OpenSettings(Section),
    /// The Import view, for files dropped on the Library or a finished commit's result.
    Import,
}

/// Where the user reached an editor or the Import view from, which decides where finishing it
/// leads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Arrival {
    /// From the Library's list, which finishing returns to.
    List,
    /// From outside the Library, which finishing closes.
    Outside,
    /// From this section of Settings, which finishing opens again.
    Settings(Section),
}

impl Arrival {
    /// Where Save, Cancel and Escape lead; Back always leads to the list.
    pub(super) fn finished(self) -> Leave {
        match self {
            Self::List => Leave::ToList,
            Self::Outside => Leave::CloseLibrary,
            Self::Settings(section) => Leave::OpenSettings(section),
        }
    }
}

/// What an editor asked for from outside the Library starts on.
pub(crate) enum EditorStart {
    Stored(Uuid),
    /// A draft that only a save stores.
    Unsaved(PresetDraft),
}

/// Why an editor asked for from outside the Library did not open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EditorRefused {
    /// The Library holds an editor, an import or a delete that the request must not replace.
    Busy,
    /// The object the request names is no longer stored.
    NotStored,
}

/// What an editor's form asks of the Library.
pub(super) enum EditorEvent {
    Save,
    Cancel,
    /// Show this theme object on the window while the theme editor is open.
    Preview(serde_json::Map<String, serde_json::Value>),
    /// Discard the theme draft and open the editor again on its file as the folder now holds it.
    Reload,
    /// Ask the user for a picture for the character or persona draft.
    ChoosePicture,
    /// Render the editor's turn prompt preview.
    TurnPrompt(PreviewWanted),
}

/// The names headless tests find an editor's Cancel and Save by.
#[derive(Clone, Copy)]
pub(super) struct FooterSelectors {
    pub(super) cancel: &'static str,
    pub(super) save: &'static str,
}

/// Why the last save was refused, as an alert named `selector` above the editor's footer.
pub(super) fn editor_error(
    selector: &'static str,
    error: Option<SharedString>,
    cx: &App,
) -> Option<impl IntoElement + use<>> {
    let danger = cx.theme().danger;
    error.map(|error| {
        div()
            .id(selector)
            .debug_selector(move || selector.to_owned())
            .role(Role::Alert)
            .text_sm()
            .text_color(danger)
            .child(error)
    })
}

/// Names the diagnostic at `position` in the open editor's list so headless tests can find it.
pub fn editor_diagnostic_selector(position: usize) -> String {
    format!("library-editor-diagnostic-{position}")
}

/// How assistive technology announces a diagnostic line: an error that blocks Save as an alert,
/// like the form's own error line, and a warning as a status.
fn diagnostic_role(severity: Severity) -> Role {
    match severity {
        Severity::Error => Role::Alert,
        Severity::Warning => Role::Status,
    }
}

/// What is wrong with an editor's draft, one line each under the form: an error says the draft
/// cannot be saved, a warning that it can. `None` when nothing is wrong.
pub(super) fn editor_diagnostics(
    diagnostics: &[Diagnostic],
    cx: &App,
) -> Option<impl IntoElement + use<>> {
    if diagnostics.is_empty() {
        return None;
    }
    let theme = cx.theme();
    let lines = diagnostics
        .iter()
        .enumerate()
        .map(|(position, diagnostic)| {
            let (label, colour) = match diagnostic.severity {
                Severity::Error => ("Error", theme.danger),
                Severity::Warning => ("Warning", theme.warning),
            };
            let selector = editor_diagnostic_selector(position);
            h_flex()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector)
                .role(diagnostic_role(diagnostic.severity))
                .gap_2()
                .text_sm()
                .text_color(colour)
                .child(div().font_weight(FontWeight::SEMIBOLD).child(label))
                .child(diagnostic.message.clone())
        });
    Some(v_flex().gap_1().children(lines))
}

/// An editor's footer: `leading`, when the form has a control of its own there, then Cancel and
/// Save at the end, each asking the Library through [`EditorEvent`].
pub(super) fn editor_footer<T: EventEmitter<EditorEvent>>(
    selectors: FooterSelectors,
    leading: Option<AnyElement>,
    cx: &Context<T>,
) -> impl IntoElement + use<T> {
    let wrapped = |selector: &'static str| div().debug_selector(move || selector.to_owned());
    h_flex()
        .gap_2()
        .justify_end()
        .children(leading.map(|leading| div().mr_auto().child(leading)))
        .child(
            wrapped(selectors.cancel).child(
                Button::new(selectors.cancel)
                    .label("Cancel")
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(EditorEvent::Cancel))),
            ),
        )
        .child(
            wrapped(selectors.save).child(
                Button::new(selectors.save)
                    .primary()
                    .label("Save")
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(EditorEvent::Save))),
            ),
        )
}

/// The form of the editor that is open: the one of the kind the Library shows.
pub(crate) enum EditorForm {
    Character(Entity<CharacterEditor>),
    Persona(Entity<PersonaEditor>),
    Sampling(Entity<SamplingEditor>),
    Instruct(Entity<InstructEditor>),
    Context(Entity<ContextEditor>),
    Reasoning(Entity<ReasoningEditor>),
    SystemPrompt(Entity<SystemPromptEditor>),
    Regex(Entity<RegexEditor>),
    Macro(Entity<MacroEditor>),
    WorldBook(Entity<WorldBookEditor>),
    Theme(Entity<ThemeEditor>),
}

impl EditorForm {
    fn kind(&self) -> Kind {
        match self {
            Self::Character(_) => Kind::Character,
            Self::Persona(_) => Kind::Persona,
            Self::Sampling(_) => Kind::SamplingPreset,
            Self::Instruct(_) => Kind::InstructPreset,
            Self::Context(_) => Kind::ContextPreset,
            Self::Reasoning(_) => Kind::ReasoningPreset,
            Self::SystemPrompt(_) => Kind::SystemPrompt,
            Self::Regex(_) => Kind::RegexRule,
            Self::Macro(_) => Kind::Macro,
            Self::WorldBook(_) => Kind::WorldBook,
            Self::Theme(_) => Kind::Theme,
        }
    }

    fn entity_id(&self) -> EntityId {
        match self {
            Self::Character(form) => form.entity_id(),
            Self::Persona(form) => form.entity_id(),
            Self::Sampling(form) => form.entity_id(),
            Self::Instruct(form) => form.entity_id(),
            Self::Context(form) => form.entity_id(),
            Self::Reasoning(form) => form.entity_id(),
            Self::SystemPrompt(form) => form.entity_id(),
            Self::Regex(form) => form.entity_id(),
            Self::Macro(form) => form.entity_id(),
            Self::WorldBook(form) => form.entity_id(),
            Self::Theme(form) => form.entity_id(),
        }
    }

    /// The name the draft started with, or that it is a new one.
    fn title(&self, cx: &App) -> String {
        match self {
            Self::Character(form) => form.read(cx).title().to_owned(),
            Self::Persona(form) => form.read(cx).title().to_owned(),
            Self::Sampling(form) => form.read(cx).title().to_owned(),
            Self::Instruct(form) => form.read(cx).form().title().to_owned(),
            Self::Context(form) => form.read(cx).form().title().to_owned(),
            Self::Reasoning(form) => form.read(cx).form().title().to_owned(),
            Self::SystemPrompt(form) => form.read(cx).title().to_owned(),
            Self::Regex(form) => form.read(cx).title().to_owned(),
            Self::Macro(form) => form.read(cx).title().to_owned(),
            Self::WorldBook(form) => form.read(cx).title().to_owned(),
            Self::Theme(form) => form.read(cx).title().to_owned(),
        }
    }

    fn is_dirty(&self, cx: &App) -> bool {
        match self {
            Self::Character(form) => form.read(cx).is_dirty(cx),
            Self::Persona(form) => form.read(cx).is_dirty(cx),
            Self::Sampling(form) => form.read(cx).is_dirty(cx),
            Self::Instruct(form) => form.read(cx).is_dirty(cx),
            Self::Context(form) => form.read(cx).is_dirty(cx),
            Self::Reasoning(form) => form.read(cx).is_dirty(cx),
            Self::SystemPrompt(form) => form.read(cx).is_dirty(cx),
            Self::Regex(form) => form.read(cx).is_dirty(cx),
            Self::Macro(form) => form.read(cx).is_dirty(cx),
            Self::WorldBook(form) => form.read(cx).is_dirty(cx),
            Self::Theme(form) => form.read(cx).is_dirty(cx),
        }
    }

    /// What takes the focus as the form opens.
    fn initial_focus(&self, cx: &App) -> FocusHandle {
        match self {
            Self::Character(form) => form.read(cx).name_focus(cx),
            Self::Persona(form) => form.read(cx).name_focus(cx),
            Self::Sampling(form) => form.read(cx).name_focus(cx),
            Self::Instruct(form) => form.read(cx).form().name_focus(cx),
            Self::Context(form) => form.read(cx).form().name_focus(cx),
            Self::Reasoning(form) => form.read(cx).form().name_focus(cx),
            Self::SystemPrompt(form) => form.read(cx).initial_focus(cx),
            Self::Regex(form) => form.read(cx).name_focus(cx),
            Self::Macro(form) => form.read(cx).initial_focus(cx),
            Self::WorldBook(form) => form.read(cx).name_focus(cx),
            Self::Theme(form) => form.read(cx).name_focus(cx),
        }
    }

    /// Says inside the form why the draft was not stored.
    pub(super) fn fail(&self, message: String, cx: &mut App) {
        match self {
            Self::Character(form) => form.update(cx, |form, cx| form.fail(message, cx)),
            Self::Persona(form) => form.update(cx, |form, cx| form.fail(message, cx)),
            Self::Sampling(form) => form.update(cx, |form, cx| form.fail(message, cx)),
            Self::Instruct(form) => form.update(cx, |form, cx| form.form_mut().fail(message, cx)),
            Self::Context(form) => form.update(cx, |form, cx| form.form_mut().fail(message, cx)),
            Self::Reasoning(form) => form.update(cx, |form, cx| form.form_mut().fail(message, cx)),
            Self::SystemPrompt(form) => form.update(cx, |form, cx| form.fail(message, cx)),
            Self::Regex(form) => form.update(cx, |form, cx| form.fail(message, cx)),
            Self::Macro(form) => form.update(cx, |form, cx| form.fail(message, false, cx)),
            Self::WorldBook(form) => form.update(cx, |form, cx| form.fail(message, cx)),
            Self::Theme(form) => form.update(cx, |form, cx| form.fail(message, cx)),
        }
    }

    /// The turn prompt preview of an instruct, context or reasoning preset's editor.
    fn turn_prompt_preview(&self, cx: &App) -> Option<Entity<TurnPromptPreviewPane>> {
        match self {
            Self::Instruct(form) => Some(form.read(cx).form().preview().clone()),
            Self::Context(form) => Some(form.read(cx).form().preview().clone()),
            Self::Reasoning(form) => Some(form.read(cx).form().preview().clone()),
            Self::Character(_)
            | Self::Persona(_)
            | Self::Sampling(_)
            | Self::SystemPrompt(_)
            | Self::Regex(_)
            | Self::Macro(_)
            | Self::WorldBook(_)
            | Self::Theme(_) => None,
        }
    }

    fn element(&self) -> AnyElement {
        match self {
            Self::Character(form) => form.clone().into_any_element(),
            Self::Persona(form) => form.clone().into_any_element(),
            Self::Sampling(form) => form.clone().into_any_element(),
            Self::Instruct(form) => form.clone().into_any_element(),
            Self::Context(form) => form.clone().into_any_element(),
            Self::Reasoning(form) => form.clone().into_any_element(),
            Self::SystemPrompt(form) => form.clone().into_any_element(),
            Self::Regex(form) => form.clone().into_any_element(),
            Self::Macro(form) => form.clone().into_any_element(),
            Self::WorldBook(form) => form.clone().into_any_element(),
            Self::Theme(form) => form.clone().into_any_element(),
        }
    }
}

/// What an open editor waits for.
enum Progress {
    /// Nothing: the user works on the draft.
    Editing,
    /// The unsaved-changes guard, which asks what to do with the changed draft.
    Asking,
    /// The answer to a save, until which the form takes no input and the editor stays open.
    Saving {
        /// Where to go once the draft is stored.
        then: Leave,
        /// The last way out asked for meanwhile, taken in place of `then` when the save succeeds
        /// and through the unsaved-changes guard when it fails.
        leaving: Option<Leave>,
        _keys_kept_out: Subscription,
    },
}

pub(super) struct OpenEditor {
    form: EditorForm,
    on_prompt_saved: Option<SystemPromptSaved>,
    arrival: Arrival,
    progress: Progress,
    _subscription: Subscription,
}

impl OpenEditor {
    fn id(&self) -> EditorId {
        EditorId {
            form: self.form.entity_id(),
            kind: self.form.kind(),
        }
    }

    pub(super) fn saving(&self) -> bool {
        matches!(self.progress, Progress::Saving { .. })
    }

    /// Where Save, Cancel and Escape lead.
    fn finished(&self) -> Leave {
        self.arrival.finished()
    }
}

/// Keeps every key out of the form of the open editor until the subscription ends, but those that
/// leave it: Escape, and Quit where a key asks for it. The focus and the caret stay where they are.
fn keep_keys_out_of_form(cx: &mut App) -> Subscription {
    cx.intercept_keystrokes(|event, _, cx| {
        let in_form = event
            .context_stack
            .iter()
            .any(|context| context.contains(LIBRARY_FORM_CONTEXT));
        let leaves = || {
            cx.all_bindings_for_input(std::slice::from_ref(&event.keystroke))
                .iter()
                .any(|key| key.action().partial_eq(&Escape) || key.action().partial_eq(&Quit))
        };
        if in_form && !leaves() {
            cx.stop_propagation();
        }
    })
}

impl Library {
    /// The sampling preset editor, while it is open.
    pub fn sampling_editor(&self) -> Option<&Entity<SamplingEditor>> {
        match &self.editor.as_ref()?.form {
            EditorForm::Sampling(form) => Some(form),
            _ => None,
        }
    }

    /// The character editor, while it is open.
    pub fn character_editor(&self) -> Option<&Entity<CharacterEditor>> {
        match &self.editor.as_ref()?.form {
            EditorForm::Character(form) => Some(form),
            _ => None,
        }
    }

    /// The persona editor, while it is open.
    pub fn persona_editor(&self) -> Option<&Entity<PersonaEditor>> {
        match &self.editor.as_ref()?.form {
            EditorForm::Persona(form) => Some(form),
            _ => None,
        }
    }

    /// The instruct preset editor, while it is open.
    pub fn instruct_editor(&self) -> Option<&Entity<InstructEditor>> {
        match &self.editor.as_ref()?.form {
            EditorForm::Instruct(form) => Some(form),
            _ => None,
        }
    }

    /// The context preset editor, while it is open.
    pub fn context_editor(&self) -> Option<&Entity<ContextEditor>> {
        match &self.editor.as_ref()?.form {
            EditorForm::Context(form) => Some(form),
            _ => None,
        }
    }

    /// The reasoning preset editor, while it is open.
    pub fn reasoning_editor(&self) -> Option<&Entity<ReasoningEditor>> {
        match &self.editor.as_ref()?.form {
            EditorForm::Reasoning(form) => Some(form),
            _ => None,
        }
    }

    /// The regex rule editor, while it is open.
    pub fn regex_editor(&self) -> Option<&Entity<RegexEditor>> {
        match &self.editor.as_ref()?.form {
            EditorForm::Regex(form) => Some(form),
            _ => None,
        }
    }

    /// The World book editor, while it is open.
    pub fn world_book_editor(&self) -> Option<&Entity<WorldBookEditor>> {
        match &self.editor.as_ref()?.form {
            EditorForm::WorldBook(form) => Some(form),
            _ => None,
        }
    }

    /// The theme editor, while it is open.
    pub fn theme_editor(&self) -> Option<&Entity<ThemeEditor>> {
        match &self.editor.as_ref()?.form {
            EditorForm::Theme(form) => Some(form),
            _ => None,
        }
    }

    /// The exact expansion shown by the open Macro editor when its template is valid.
    #[doc(hidden)]
    pub fn macro_preview(&self, cx: &App) -> Option<String> {
        let EditorForm::Macro(form) = &self.editor.as_ref()?.form else {
            return None;
        };
        form.read(cx).preview(cx)
    }

    /// The open editor's place in the Library, as its breadcrumb reads.
    pub fn breadcrumb(&self, cx: &App) -> Option<String> {
        let editor = self.editor.as_ref()?;
        Some(format!(
            "Library / {} / {}",
            editor.form.kind().label(),
            editor.form.title(cx)
        ))
    }

    /// Runs `open`, which a row asked for with [`LibraryEvent::OnceStored`]. An editor or import
    /// opened meanwhile stays as it is.
    pub(crate) fn open_stored(
        &mut self,
        open: &dyn Fn(&mut Self, &mut Window, &mut Context<Self>),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.holds_editor_or_import() {
            open(self, window, cx);
        }
    }

    pub(super) fn new_preset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_preset_draft(PresetDraft::default(), Arrival::List, window, cx);
    }

    pub(super) fn edit_preset(&mut self, id: Uuid, _: &mut Window, cx: &mut Context<Self>) {
        open_once_stored(cx, move |library, window, cx| {
            if let Some(preset) = library.presets.rows.get(id).cloned() {
                library.open_preset_draft(preset.into(), Arrival::List, window, cx);
            }
        });
    }

    pub(super) fn new_global_preset<T: LibraryPreset>(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let draft = GlobalDraft {
            id: None,
            preset: T::default(),
        };
        self.open_global_draft(draft, Arrival::List, window, cx);
    }

    pub(super) fn edit_global_preset<T: LibraryPreset>(
        &mut self,
        id: Uuid,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        open_once_stored(cx, move |library, window, cx| {
            if let Some(entry) = T::shelf(library).rows.get(id).filter(|entry| !entry.locked) {
                let draft = GlobalDraft {
                    id: Some(id),
                    preset: entry.preset.clone(),
                };
                library.open_global_draft(draft, Arrival::List, window, cx);
            }
        });
    }

    /// Shows the presets of kind `T` and opens the editor on the stored preset `id`, for a user
    /// who asked for it from outside the Library, where finishing it leads back through
    /// `arrival`. An editor or import the Library already holds stays as it is, and a preset that
    /// is not stored or is locked leaves the list showing.
    pub(crate) fn edit_global_from_outside<T: LibraryPreset>(
        &mut self,
        id: Uuid,
        arrival: Arrival,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), EditorRefused> {
        if self.holds_editor_or_import() {
            return Err(EditorRefused::Busy);
        }
        self.switch_kind(T::LIBRARY_KIND, window, cx);
        let entry = T::shelf(self)
            .rows
            .get(id)
            .filter(|entry| !entry.locked)
            .ok_or(EditorRefused::NotStored)?;
        let draft = GlobalDraft {
            id: Some(id),
            preset: entry.preset.clone(),
        };
        self.select_global_preset::<T>(id, cx);
        self.open_global_draft(draft, arrival, window, cx);
        Ok(())
    }

    fn open_global_draft<T: LibraryPreset>(
        &mut self,
        draft: GlobalDraft<T>,
        arrival: Arrival,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.holds_editor_or_import() {
            return;
        }
        T::shelf_mut(self).settle(cx);
        let (form, subscription) = T::form(self, draft, window, cx);
        let preview = form.turn_prompt_preview(cx);
        self.open_editor(form, arrival, None, subscription, window, cx);
        if let Some(preview) = preview {
            preview.update(cx, |preview, cx| preview.request(Pace::Now, cx));
        }
    }

    pub(super) fn new_regex_rule(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_regex_draft(RegexDraft::default(), window, cx);
    }

    pub(super) fn edit_regex_rule(&mut self, id: Uuid, _: &mut Window, cx: &mut Context<Self>) {
        open_once_stored(cx, move |library, window, cx| {
            if let Some(stored) = library.regex.stored(id) {
                library.open_regex_draft(stored.into(), window, cx);
            }
        });
    }

    /// Shows the Sampling presets and opens an editor on `start`, for a user who asked for it
    /// from outside the Library. A preset that is not stored leaves the list showing, and an
    /// editor or import the Library already holds stays as it is.
    pub(crate) fn edit_preset_from_outside(
        &mut self,
        start: EditorStart,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.holds_editor_or_import() {
            return;
        }
        self.switch_kind(Kind::SamplingPreset, window, cx);
        let draft = match start {
            EditorStart::Stored(id) => {
                let Some(preset) = self.presets.rows.get(id).cloned() else {
                    return;
                };
                self.select_preset(id, cx);
                preset.into()
            }
            EditorStart::Unsaved(draft) => draft,
        };
        self.open_preset_draft(draft, Arrival::Outside, window, cx);
    }

    fn open_preset_draft(
        &mut self,
        draft: PresetDraft,
        arrival: Arrival,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.holds_editor_or_import() {
            return;
        }
        self.presets.settle(cx);
        let form = cx.new(|cx| SamplingEditor::new(draft, window, cx));
        let subscription = self.subscribe_to_form(&form, window, cx);
        self.open_editor(
            EditorForm::Sampling(form),
            arrival,
            None,
            subscription,
            window,
            cx,
        );
    }

    fn open_regex_draft(&mut self, draft: RegexDraft, window: &mut Window, cx: &mut Context<Self>) {
        if self.holds_editor_or_import() {
            return;
        }
        self.regex.settle(cx);
        let form = cx.new(|cx| RegexEditor::new(draft, window, cx));
        let subscription = self.subscribe_to_form(&form, window, cx);
        self.open_editor(
            EditorForm::Regex(form),
            Arrival::List,
            None,
            subscription,
            window,
            cx,
        );
    }

    pub(crate) fn edit_system_prompt_from_outside(
        &mut self,
        start: SystemPromptEditorStart,
        on_saved: SystemPromptSaved,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), EditorRefused> {
        if self.holds_editor_or_import() {
            return Err(EditorRefused::Busy);
        }
        self.switch_kind(Kind::SystemPrompt, window, cx);
        self.open_system_prompt_draft(start, Arrival::Outside, Some(on_saved), window, cx)
    }

    pub(super) fn open_system_prompt_draft(
        &mut self,
        start: SystemPromptEditorStart,
        arrival: Arrival,
        on_prompt_saved: Option<SystemPromptSaved>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), EditorRefused> {
        if self.holds_editor_or_import() || self.system_prompts.deleting {
            return Err(EditorRefused::Busy);
        }
        let draft = self
            .system_prompts
            .editor_draft(start)
            .ok_or(EditorRefused::NotStored)?;
        self.system_prompts.rows.close_menu(cx);
        let form = cx.new(|cx| SystemPromptEditor::new(draft, window, cx));
        let subscription = self.subscribe_to_form(&form, window, cx);
        self.open_editor(
            EditorForm::SystemPrompt(form),
            arrival,
            on_prompt_saved,
            subscription,
            window,
            cx,
        );
        Ok(())
    }

    /// Carries out what a form asks for, as Save or Cancel.
    pub(super) fn subscribe_to_form<T: EventEmitter<EditorEvent>>(
        &mut self,
        form: &Entity<T>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Subscription {
        cx.subscribe_in(
            form,
            window,
            |library, form, event: &EditorEvent, window, cx| {
                let Some(finished) = library.editor.as_ref().map(OpenEditor::finished) else {
                    return;
                };
                match event {
                    EditorEvent::Save => library.save_draft(finished, window, cx),
                    EditorEvent::Cancel => library.request_leave(finished, window, cx),
                    EditorEvent::Preview(theme) => cx.emit(LibraryEvent::ThemeDraft(
                        ThemeDraftRequest::Preview(theme.clone()),
                    )),
                    EditorEvent::Reload => library.reload_theme_draft(window, cx),
                    EditorEvent::ChoosePicture => {
                        cx.emit(LibraryEvent::ChooseDraftPicture(form.entity_id()));
                    }
                    EditorEvent::TurnPrompt(wanted) => {
                        cx.emit(LibraryEvent::TurnPromptPreview(wanted.clone()));
                    }
                }
            },
        )
    }

    pub(super) fn open_editor(
        &mut self,
        form: EditorForm,
        arrival: Arrival,
        on_prompt_saved: Option<SystemPromptSaved>,
        subscription: Subscription,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&form.initial_focus(cx), cx);
        self.editor = Some(OpenEditor {
            form,
            on_prompt_saved,
            arrival,
            progress: Progress::Editing,
            _subscription: subscription,
        });
        cx.notify();
    }

    /// Whether an editor or the Import view is open, which a request from outside the Library to
    /// show another list or editor must not replace.
    pub(crate) fn holds_editor_or_import(&self) -> bool {
        self.editor.is_some() || self.import.is_some()
    }

    /// Whether leaving the open editor now would lose its draft, or the answer to its save.
    pub(crate) fn has_unsaved_draft(&self, cx: &App) -> bool {
        self.editor
            .as_ref()
            .is_some_and(|editor| editor.saving() || editor.form.is_dirty(cx))
    }

    /// Answers the dialog's own dismissal: whether the Library may close now. With an editor
    /// open it may not, and Escape leaves the editor instead.
    pub(crate) fn dismissed(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let collapsed = match self.editor.as_ref().map(|editor| &editor.form) {
            Some(EditorForm::WorldBook(form)) => {
                form.update(cx, |form, cx| form.collapse(window, cx))
            }
            Some(EditorForm::Character(form)) => {
                form.update(cx, |form, cx| form.collapse(window, cx))
            }
            Some(EditorForm::Persona(form)) => {
                form.update(cx, |form, cx| form.collapse(window, cx))
            }
            Some(EditorForm::Macro(form)) => form.update(cx, |form, cx| form.collapse(window, cx)),
            Some(
                EditorForm::Sampling(_)
                | EditorForm::Instruct(_)
                | EditorForm::Context(_)
                | EditorForm::Reasoning(_)
                | EditorForm::SystemPrompt(_)
                | EditorForm::Regex(_)
                | EditorForm::Theme(_),
            )
            | None => false,
        };
        if collapsed {
            return false;
        }
        match self.editor.as_ref().map(OpenEditor::finished) {
            Some(finished) => {
                self.request_leave(finished, window, cx);
                false
            }
            None => self.dismiss_import(window, cx),
        }
    }

    /// Leaves the editor for `leave`, asking first if the draft changed. While a save runs, it
    /// is left once that ends.
    pub(crate) fn request_leave(
        &mut self,
        leave: Leave,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(editor) = self.editor.as_mut() else {
            return;
        };
        match &mut editor.progress {
            Progress::Editing => {}
            Progress::Asking => return,
            Progress::Saving { leaving, .. } => {
                *leaving = Some(leave);
                return;
            }
        }
        if !editor.form.is_dirty(cx) {
            self.leave(leave, window, cx);
            return;
        }
        let name = editor.form.title(cx);
        let library = cx.weak_entity();
        editor.progress = Progress::Asking;
        confirm::unsaved_changes(&name, window, cx, move |choice, window, cx| {
            library
                .update(cx, |library, cx| {
                    library.answered(choice, leave, window, cx)
                })
                .ok();
        });
    }

    fn answered(
        &mut self,
        choice: UnsavedChoice,
        leave: Leave,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(editor) = self.editor.as_mut() {
            editor.progress = Progress::Editing;
        }
        match choice {
            UnsavedChoice::Save => self.save_draft(leave, window, cx),
            UnsavedChoice::Discard => self.leave(leave, window, cx),
            UnsavedChoice::Cancel => self.forget_held_import(),
        }
    }

    /// Asks for the draft to be stored, and goes to `then` once it is. A draft that cannot be
    /// saved stays open and says why, and the import it held back is dropped, as Cancel drops
    /// it.
    fn save_draft(&mut self, then: Leave, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.as_mut() else {
            return;
        };
        if !matches!(editor.progress, Progress::Editing) {
            return;
        }
        let id = editor.id();
        let request = match &editor.form {
            EditorForm::Character(form) => form
                .read(cx)
                .draft(cx)
                .map(|draft| LibraryEvent::Character(CharacterRequest::Save(id, Box::new(draft))))
                .map_err(|error| error.to_string()),
            EditorForm::Persona(form) => Ok(LibraryEvent::Persona(PersonaRequest::Save(
                id,
                Box::new(form.read(cx).draft(cx)),
            ))),
            EditorForm::Sampling(form) => form
                .read(cx)
                .draft(cx)
                .map(|draft| LibraryEvent::SamplingPreset(PresetRequest::Save(id, draft)))
                .map_err(|error| error_chain(&error)),
            EditorForm::Instruct(form) => Ok(LibraryEvent::InstructPreset(
                GlobalPresetChange::Save(id, form.read(cx).draft(cx)),
            )),
            EditorForm::Context(form) => Ok(LibraryEvent::ContextPreset(GlobalPresetChange::Save(
                id,
                form.read(cx).draft(cx),
            ))),
            EditorForm::Reasoning(form) => Ok(LibraryEvent::ReasoningPreset(
                GlobalPresetChange::Save(id, form.read(cx).draft(cx)),
            )),
            EditorForm::SystemPrompt(form) => {
                let draft = form.read(cx).draft(cx);
                Ok(LibraryEvent::SystemPrompt(SystemPromptRequest::Save {
                    editor: id,
                    id: draft.id,
                    name: draft.name,
                    content: draft.content,
                }))
            }
            EditorForm::Macro(form) => {
                let Some(draft) = form.update(cx, |form, cx| form.prepare_save(cx)) else {
                    self.forget_held_import();
                    return;
                };
                Ok(LibraryEvent::Macro(MacroRequest::Save(id, draft)))
            }
            EditorForm::Regex(form) => form
                .read(cx)
                .draft(cx)
                .map(|draft| LibraryEvent::RegexRule(RegexRequest::Save(id, draft)))
                .map_err(|error| error.to_string()),
            EditorForm::WorldBook(form) => form
                .update(cx, |form, cx| form.draft(window, cx))
                .map(|draft| LibraryEvent::WorldBook(WorldBookRequest::Save(id, draft)))
                .map_err(|error| error_chain(&error)),
            EditorForm::Theme(form) => form.update(cx, |form, cx| {
                form.draft(cx)
                    .map(|draft| LibraryEvent::ThemeDraft(ThemeDraftRequest::Save(id, draft)))
            }),
        };
        match request {
            Ok(request) => {
                // A row of the form's lists may be in the middle of a drag, which would move it.
                cx.stop_active_drag(window);
                editor.progress = Progress::Saving {
                    then,
                    leaving: None,
                    _keys_kept_out: keep_keys_out_of_form(cx),
                };
                cx.emit(request);
            }
            Err(message) => {
                editor.form.fail(message, cx);
                self.forget_held_import();
            }
        }
    }

    pub(crate) fn system_prompt_saved(
        &mut self,
        editor: EditorId,
        id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let callback = self
            .asked_from(editor)
            .and_then(|editor| editor.on_prompt_saved.take());
        let Some(then) = self.finish_save(editor) else {
            return;
        };
        self.select_system_prompt(id, cx);
        self.leave(then, window, cx);
        if let Some(callback) = callback {
            window.defer(cx, move |window, cx| callback(id, window, cx));
        }
    }

    /// Records that the draft of `editor` was stored under `id`, and leaves for where the save was
    /// headed. An editor opened since stays as it is.
    pub(crate) fn preset_saved(
        &mut self,
        editor: EditorId,
        id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(then) = self.finish_save(editor) else {
            return;
        };
        self.select_preset(id, cx);
        self.leave(then, window, cx);
    }

    /// Records that the draft of kind `T` was stored under `id`, and leaves for where the save
    /// was headed.
    pub(crate) fn global_preset_saved<T: LibraryPreset>(
        &mut self,
        editor: EditorId,
        id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(then) = self.finish_save(editor) else {
            return;
        };
        self.select_global_preset::<T>(id, cx);
        self.leave(then, window, cx);
    }

    /// Records that the draft was stored as rule `id`, and leaves for where the save was headed.
    pub(crate) fn regex_rule_saved(
        &mut self,
        editor: EditorId,
        id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(then) = self.finish_save(editor) else {
            return;
        };
        self.select_regex_rule(id, window, cx);
        self.leave(then, window, cx);
    }

    pub(crate) fn macro_saved(
        &mut self,
        editor: EditorId,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(then) = self.finish_save(editor) else {
            return;
        };
        self.select_macro(folded_name(name), cx);
        self.leave(then, window, cx);
    }

    pub(crate) fn macro_save_refused(
        &mut self,
        editor: EditorId,
        message: String,
        at_name: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.refuse_save(
            editor,
            message,
            |form, message, _, cx| {
                if let EditorForm::Macro(form) = form {
                    form.update(cx, |form, cx| form.fail(message, at_name, cx));
                }
            },
            window,
            cx,
        );
    }

    /// Drops the open editor and its draft without leaving it, for a form opened again in its
    /// place, and returns where the editor was reached from.
    pub(super) fn drop_editor_to_reopen(&mut self) -> Option<Arrival> {
        self.editor.take().map(|editor| editor.arrival)
    }

    /// The editor `editor` names, while it is open.
    fn asked_from(&mut self, editor: EditorId) -> Option<&mut OpenEditor> {
        self.editor.as_mut().filter(|open| open.id() == editor)
    }

    /// Whether `editor` is still open.
    pub(crate) fn holds_editor(&self, editor: EditorId) -> bool {
        self.editor.as_ref().is_some_and(|open| open.id() == editor)
    }

    /// Ends the save that `editor` asked for, and returns where to go now that it succeeded: the
    /// way out asked for while it ran, else where the save was headed. `None` once that editor is
    /// gone.
    pub(super) fn finish_save(&mut self, editor: EditorId) -> Option<Leave> {
        let (then, leaving) = self.end_save(editor)?;
        Some(leaving.unwrap_or(then))
    }

    /// Gives `editor`'s form back to the user as its save ends. Returns where the save was headed
    /// and the way out asked for while it ran, or `None` once that editor is gone.
    fn end_save(&mut self, editor: EditorId) -> Option<(Leave, Option<Leave>)> {
        let open = self.asked_from(editor)?;
        match std::mem::replace(&mut open.progress, Progress::Editing) {
            Progress::Saving { then, leaving, .. } => Some((then, leaving)),
            Progress::Editing | Progress::Asking => None,
        }
    }

    /// Says inside `editor` why its draft was not stored, and keeps it open, or says so in a toast
    /// once it is gone.
    pub(crate) fn draft_save_failed(
        &mut self,
        editor: EditorId,
        message: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.refuse_save(
            editor,
            message,
            |form, message, _, cx| form.fail(message, cx),
            window,
            cx,
        );
    }

    /// Keeps `editor` open, lets `show` say there that its save was refused for `reason`, and
    /// drops the import the save held back. A way out asked for while the save ran is asked for
    /// again. Once that editor is gone, a toast says why instead.
    pub(super) fn refuse_save(
        &mut self,
        editor: EditorId,
        reason: String,
        show: impl FnOnce(&EditorForm, String, &mut Window, &mut Context<Self>),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((_, leaving)) = self.end_save(editor) else {
            feedback::failure(editor.save_failed(), reason, window, cx);
            return;
        };
        self.show_editor_its_file(cx);
        if let Some(open) = &self.editor {
            show(&open.form, reason, window, cx);
        }
        if leaving != Some(Leave::Import) {
            self.forget_held_import();
        }
        if let Some(leave) = leaving {
            self.request_leave(leave, window, cx);
        }
    }

    /// Lets go of the open editor and of the row being renamed as the Library closes, so that an
    /// answer still to come is said in a toast and not where nobody sees it.
    pub(crate) fn put_away(&mut self, cx: &mut Context<Self>) {
        self.editor = None;
        self.settle_lists(cx);
    }

    /// Drops the editor and its draft. Leaving the theme editor ends its preview.
    pub(super) fn leave(&mut self, leave: Leave, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .editor
            .take()
            .is_some_and(|editor| matches!(editor.form, EditorForm::Theme(_)))
        {
            cx.emit(LibraryEvent::ThemeDraft(ThemeDraftRequest::EndPreview));
        }
        match leave {
            Leave::ToList => {
                self.detail_view = false;
                window.focus(self.items_focus(), cx);
            }
            Leave::CloseLibrary => cx.emit(LibraryEvent::Close),
            Leave::CloseWindow => {
                window.focus(self.items_focus(), cx);
                cx.emit(LibraryEvent::CloseWindow);
            }
            Leave::OpenSettings(section) => {
                window.focus(self.items_focus(), cx);
                cx.emit(LibraryEvent::OpenSettings(section));
            }
            Leave::Import => self.import_held(window, cx),
        }
        cx.notify();
    }

    /// The editor with its header, which takes the whole of the modal.
    pub(super) fn editor_view(
        &self,
        editor: &OpenEditor,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let breadcrumb: SharedString = self.breadcrumb(cx).unwrap_or_default().into();
        let header = h_flex()
            .gap_2()
            .child(
                div()
                    .debug_selector(|| EDITOR_BACK_SELECTOR.to_owned())
                    .child(
                        Button::new(EDITOR_BACK_SELECTOR)
                            .small()
                            .ghost()
                            .icon(IconName::ArrowLeft)
                            .label("Back")
                            .on_click(cx.listener(|library, _, window, cx| {
                                library.request_leave(Leave::ToList, window, cx);
                            })),
                    ),
            )
            .child(
                div()
                    .id("library-breadcrumb")
                    .debug_selector(|| BREADCRUMB_SELECTOR.to_owned())
                    .role(Role::Label)
                    .aria_label(breadcrumb.clone())
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(breadcrumb),
            )
            .child(self.close_button(cx.theme().foreground, cx));
        gpui_component::v_flex()
            .key_context(LIBRARY_EDITOR_CONTEXT)
            .on_action(cx.listener(|library, _: &SaveDraft, window, cx| {
                if let Some(finished) = library.editor.as_ref().map(OpenEditor::finished) {
                    library.save_draft(finished, window, cx);
                }
            }))
            .size_full()
            .gap(super::GAP)
            .child(header)
            .child(
                div()
                    .key_context(LIBRARY_FORM_CONTEXT)
                    .flex_1()
                    .min_h_0()
                    .capture_any_mouse_down(cx.listener(|library, _, _, cx| {
                        if library.editor.as_ref().is_some_and(OpenEditor::saving) {
                            cx.stop_propagation();
                        }
                    }))
                    .child(editor.form.element()),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_error_that_blocks_save_is_an_alert_and_a_warning_a_status() {
        assert_eq!(diagnostic_role(Severity::Error), Role::Alert);
        assert_eq!(diagnostic_role(Severity::Warning), Role::Status);
    }
}
