//! The context menu of a list row. gpui-component's `context_menu` opens only from the pointer,
//! so a row that must open its menu from the keyboard too uses this one for both.
//!
//! The owner closes the menu when the row it is for goes away.
//!
//! A row takes the keys by adding `keyboard::ROW_MENU_CONTEXT` to its key context and handling
//! [`OpenContextMenu`](crate::keyboard::OpenContextMenu).

use adamantine_app::conversation_export::ExportFormat;
use gpui::{
    Anchor, App, Bounds, Context, DismissEvent, Entity, FocusHandle, Focusable as _,
    InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Point, Render, Size,
    Styled as _, Subscription, Window, anchored, deferred, div, point, prelude::FluentBuilder as _,
    px,
};
use gpui_base::{POPUP_PRIORITY, TOP_PRIORITY, layer_priority};
use gpui_component::menu::{PopupMenu, PopupMenuItem};

pub const ROW_MENU_SELECTOR: &str = "row-menu";

const WINDOW_MARGIN: Pixels = px(8.);

const EXPORT_AS_LABEL: &str = "Export as";
const EXPORT_UP_TO_HERE_AS_LABEL: &str = "Export up to here as";

/// The "Export as" entry of a session: a submenu of one entry per format, each calling `export`
/// with its format. Without `export` there is nothing to export, and the entry is disabled and
/// has no submenu.
pub(crate) fn export_as(
    export: Option<impl Fn(ExportFormat, &mut App) + Clone + 'static>,
    window: &mut Window,
    cx: &mut App,
) -> PopupMenuItem {
    export_entry(EXPORT_AS_LABEL, export, window, cx)
}

/// The "Export up to here as" entry of a message, which works as [`export_as`] does.
pub(crate) fn export_up_to_here_as(
    export: Option<impl Fn(ExportFormat, &mut App) + Clone + 'static>,
    window: &mut Window,
    cx: &mut App,
) -> PopupMenuItem {
    export_entry(EXPORT_UP_TO_HERE_AS_LABEL, export, window, cx)
}

fn export_entry(
    label: &'static str,
    export: Option<impl Fn(ExportFormat, &mut App) + Clone + 'static>,
    window: &mut Window,
    cx: &mut App,
) -> PopupMenuItem {
    let Some(export) = export else {
        return PopupMenuItem::new(label).disabled(true);
    };
    let formats = PopupMenu::build(window, cx, move |menu, _, _| {
        ExportFormat::ALL.into_iter().fold(menu, |menu, format| {
            let export = export.clone();
            menu.item(
                PopupMenuItem::new(format.label()).on_click(move |_, _, cx| export(format, cx)),
            )
        })
    });
    PopupMenuItem::submenu(label, formats)
}

/// Holds the menu that is open, if any. The view that owns the rows renders it once.
#[derive(Default)]
pub struct RowMenu {
    open: Option<OpenMenu>,
    height: Height,
}

/// What a menu is drawn above.
#[derive(Clone, Copy, Default)]
enum Height {
    /// The dialog the menu is in, if any, as the toolkit draws its own popups.
    #[default]
    ItsLayer,
    /// Every dialog, and beneath the notifications.
    Dialogs,
}

impl Height {
    /// Asked while the menu is laid out.
    fn priority(self) -> usize {
        match self {
            Self::ItsLayer => layer_priority(POPUP_PRIORITY),
            Self::Dialogs => TOP_PRIORITY - 1,
        }
    }
}

struct OpenMenu {
    menu: Entity<PopupMenu>,
    position: Point<Pixels>,
    returns_focus_to: Option<FocusHandle>,
    _closes: [Subscription; 2],
}

impl RowMenu {
    /// A menu for the root view of a window, which no dialog covers.
    pub(crate) fn above_dialogs() -> Self {
        Self {
            open: None,
            height: Height::Dialogs,
        }
    }

    /// Opens a menu of `items` at `position`, in window coordinates, and focuses it. Dismissing
    /// it gives the focus back to what has it now, unless the chosen item moved it elsewhere.
    pub fn open(
        &mut self,
        position: Point<Pixels>,
        items: Vec<PopupMenuItem>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_with(
            position,
            move |menu, _, _| items.into_iter().fold(menu, PopupMenu::item),
            window,
            cx,
        );
    }

    /// [`Self::open`] for a menu that `build` fills, which can add submenus, which need the
    /// window and the menu to build.
    pub fn open_with(
        &mut self,
        position: Point<Pixels>,
        build: impl FnOnce(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let previous_focus = window.focused(cx);
        let returns_focus_to = previous_focus.clone();
        let menu = PopupMenu::build(window, cx, move |menu, window, cx| {
            let menu = match previous_focus {
                Some(focus) => menu.action_context(focus),
                None => menu,
            };
            build(menu, window, cx)
        });
        self.show(position, menu, returns_focus_to, window, cx);
    }

    /// Shows `menu` at `position`, in window coordinates, and focuses it. `returns_focus_to` is
    /// what the menu gives the focus back to, when the owner may have to know.
    pub(crate) fn show(
        &mut self,
        position: Point<Pixels>,
        menu: Entity<PopupMenu>,
        returns_focus_to: Option<FocusHandle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let focus = menu.focus_handle(cx);
        let dismissed = cx.subscribe(&menu, |this, _, _: &DismissEvent, cx| this.close(cx));
        // A shortcut can move the focus away without dismissing the menu, which Escape could
        // then no longer reach.
        let menu_focus = focus.clone();
        let left = cx.on_focus_out(&focus, window, move |this, _, window, cx| {
            // The window losing activation is reported here too, with the focus still on the
            // menu. Closing then would leave the focus on something no longer drawn.
            if !menu_focus.is_focused(window) {
                this.close(cx);
            }
        });
        self.open = Some(OpenMenu {
            menu,
            position,
            returns_focus_to,
            _closes: [dismissed, left],
        });
        window.focus(&focus, cx);
        cx.notify();
    }

    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    /// What dismissing the open menu would give the focus back to. An owner that is about to
    /// stop drawing it has to close the menu and place the focus itself.
    pub fn returns_focus_to(&self) -> Option<&FocusHandle> {
        self.open.as_ref()?.returns_focus_to.as_ref()
    }

    /// Closes the open menu, if any, and leaves the focus alone.
    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.open = None;
        cx.notify();
    }
}

impl Render for RowMenu {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        // `anchored` tests only against the outer edge of the window's shadow whether a menu that
        // fits on neither side of the pointer has to move, so a menu could end in the shadow. Room
        // as wide as the shadow around the menu makes that the edge of the frame.
        let shadow = window.client_inset().unwrap_or_default();
        // Out of the flow, so that it takes no room in the view that holds it.
        div()
            .absolute()
            .when_some(self.open.as_ref(), |holder, open| {
                holder.child(
                    deferred(
                        anchored()
                            .attach(
                                Bounds::new(open.position, Size::default()),
                                Anchor::BottomRight,
                            )
                            .offset(point(-shadow, -shadow))
                            .snap_to_window_with_margin(WINDOW_MARGIN - shadow)
                            .child(
                                div().p(shadow).child(
                                    div()
                                        .debug_selector(|| ROW_MENU_SELECTOR.to_owned())
                                        .child(open.menu.clone()),
                                ),
                            ),
                    )
                    .with_priority(self.height.priority()),
                )
            })
    }
}
