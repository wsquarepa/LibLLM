//! The Cut, Copy, Paste and Select All menu of a text field in a dialog.
//!
//! Stopgap: where the OS has no menu to lend, as on Linux, gpui-component 1.1 draws the menu of a
//! text field from the root of the window, at a priority beneath every dialog. The menu then takes
//! the focus unseen. [`FieldMenu`] takes such a menu over and draws it above the dialogs. Once the
//! toolkit draws its fallback menu (`native_menu/fallback.rs`) above them itself, this file goes.
//!
//! Its limit: the hex field of the theme editor is in a popover, which the toolkit draws one round
//! of deferred layers deeper than the menu. The menu is painted over it, but where the two overlap
//! the popover gets some of the clicks.

use gpui::{
    AppContext as _, Context, DismissEvent, Entity, Focusable as _, IntoElement, Pixels, Point,
    Render, Subscription, Window,
};
use gpui_component::menu::PopupMenu;

use crate::open_dialogs::lies_outside_open_dialogs;
use crate::row_menu::RowMenu;

/// Shows the menus it takes over. The root view of a window renders it once, outside what
/// [`lies_beneath_dialogs`](crate::open_dialogs::lies_beneath_dialogs), whose focus a dialog takes
/// back.
pub(crate) struct FieldMenu {
    shown: Entity<RowMenu>,
    /// The last menu that opened with the focus, until a frame has drawn it, and where the pointer
    /// was.
    opened: Option<(Entity<PopupMenu>, Point<Pixels>)>,
    _menus: Subscription,
}

impl FieldMenu {
    pub(crate) fn new(window: &Window, cx: &mut Context<Self>) -> Self {
        let own_window = window.window_handle().window_id();
        let this = cx.weak_entity();
        let menus = cx.observe_new(move |menu: &mut PopupMenu, window, cx| {
            let Some(window) = window else { return };
            if window.window_handle().window_id() == own_window
                && menu.focus_handle(cx).is_focused(window)
            {
                let opened = (cx.entity(), window.mouse_position());
                this.update(cx, |this, cx| {
                    this.opened = Some(opened);
                    cx.notify();
                })
                .ok();
            }
        });
        Self {
            shown: cx.new(|_| RowMenu::above_dialogs()),
            opened: None,
            _menus: menus,
        }
    }

    /// Takes `menu` over if the frame just drawn has it in no dialog while one is open.
    fn take_over(
        &mut self,
        menu: Entity<PopupMenu>,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let focus = menu.focus_handle(cx);
        if !focus.is_focused(window) || !lies_outside_open_dialogs(&focus, window, cx) {
            return;
        }
        // The toolkit lets go of a menu that says it is dismissed. Nothing else hears it yet.
        menu.update(cx, |_, cx| cx.emit(DismissEvent));
        self.shown
            .update(cx, |shown, cx| shown.show(position, menu, None, window, cx));
    }
}

impl Render for FieldMenu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some((menu, position)) = self.opened.take() {
            cx.defer_in(window, move |this, window, cx| {
                this.take_over(menu, position, window, cx);
            });
        }
        self.shown.clone()
    }
}
