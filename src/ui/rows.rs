//! What rows of a list share: moving one up and down, and the keyboard's
//! place when a row goes away.

use nsh_core::prelude::*;

use super::{button::*, icon::*};

/// The buttons that move the row called `name` up and down. `step` moves it
/// by one, up for -1.
pub fn movers(
    name: &str,
    first: impl Fn() -> bool + Copy + 'static,
    last: impl Fn() -> bool + Copy + 'static,
    step: impl Fn(isize) + Copy + 'static,
) -> View {
    let (both, up, down) = (element_ref(), element_ref(), element_ref());
    // At an end of the list the button pressed goes out. Someone on the
    // keyboard is handed the other one.
    let focused = stored(false);
    both.on_focus_in(move || {
        focused.replace(true);
    });
    both.on_focus_out(move || {
        focused.replace(false);
    });
    let press = move |by: isize| {
        step(by);
        if focused.get() {
            if untracked(first) {
                down.focus();
            } else if untracked(last) {
                up.focus();
            }
        }
    };
    view()
        .flex_row()
        .element_ref(&both)
        .gap(px(2.0))
        .child(
            icon_button()
                .icon(IconName::ChevronUp)
                .label(format!("Move {name} up"))
                .quiet(true)
                .disabled(first)
                .element_ref(&up)
                .on_press(move || press(-1)),
        )
        .child(
            icon_button()
                .icon(IconName::ChevronDown)
                .label(format!("Move {name} down"))
                .quiet(true)
                .disabled(last)
                .element_ref(&down)
                .on_press(move || press(1)),
        )
}

/// Keeps the keyboard's place in a list whose rows go when a control in them
/// is pressed. Without it the focus goes with the row, and Tab begins again
/// at the top of the window.
#[derive(Clone, Copy)]
pub struct RowFocus(Stored<Option<usize>>);

impl RowFocus {
    /// One for the list, in the body of what holds it.
    pub fn new() -> Self {
        Self(stored(None))
    }

    /// In a row's body: `control` is what is pressed in the row now at `at`,
    /// and `heir` tells (tracked) which row is to have the keyboard once the
    /// one at a number has gone. Call what it returns as the control is pressed.
    pub fn row(
        self,
        control: ElementRef,
        at: impl Fn() -> usize + Copy + 'static,
        heir: impl Fn(usize) -> Option<usize> + 'static,
    ) -> impl Fn() + Copy + 'static {
        let pressed = self.0;
        let focused = stored(false);
        control.on_focus_in(move || {
            focused.replace(true);
        });
        control.on_focus_out(move || {
            focused.replace(false);
        });
        effect(move || {
            let gone = pressed.get();
            // Read each time, so that this runs when the rows change.
            let (here, heir) = (at(), heir(gone.unwrap_or(0)));
            if gone.is_some() && heir == Some(here) {
                pressed.replace(None);
                control.focus();
            }
        });
        move || {
            if focused.get() {
                pressed.replace(Some(untracked(at)));
            }
        }
    }
}

impl Default for RowFocus {
    fn default() -> Self {
        Self::new()
    }
}
