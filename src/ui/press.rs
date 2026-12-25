//! Things to press that hold more than a label: a row of a list, a picture.
//! And what a double click means to all of them.

use std::{cell::RefCell, time::Duration};

use nsh_base as base;
use nsh_core::{geometry::Axis, prelude::*, time::Instant};

use super::tokens::*;

/// A row of a list that does something when pressed. Its children lie in a
/// row; name it with `.accessibility_label(..)` when their text is not enough.
pub fn row_button() -> base::ButtonElement {
    base::button()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .min_h(px(32.0))
        .px(px(8.0))
        .rounded(radius_strip)
        .text_color(ink)
        .hover(|s| s.bg(wash))
        .active(|s| s.bg(wash_press))
        .transition()
        .duration(INSTANT)
        .ease_out()
        // Inside: a list cuts what goes past its edge.
        .focus_visible(|s| focus_ring(s).outline_offset(px(-2.0)))
}

/// A picture with its lines of text that is on or off, one of a
/// [`frame_group`]. What is in it gets its color back under the pointer.
pub fn frame_toggle() -> base::ToggleElement {
    base::toggle()
        .group()
        .rounded(radius_picture)
        .transition()
        .duration(INSTANT)
        .ease_out()
        .active(|s| s.scale(move || if reduce_motion() { 1.0_f32 } else { 0.985 }))
        .focus_visible(|s| focus_ring(s).outline_offset(px(4.0)))
}

/// A line of [`frame_toggle`]s, named `label` for screen readers: one Tab
/// stop, the left and right arrow keys move in it.
pub fn frame_group(label: impl IntoReactive<SharedString>) -> base::ToggleGroupElement {
    base::toggle_group()
        .axis(Axis::Horizontal)
        .accessibility_label(label)
        .flex_row()
}

/// Keeps the second press of a double click from what came under the pointer
/// with the first. Many people double-click everything: they would start a
/// scan and stop it, or open the trash folder and restore all of it, as the
/// next page has another button at the same spot.
///
/// Give the control [`released`](Self::released) as its `on_mouse_up`, and act
/// on a press only when [`takes`](Self::takes) says so. `ui`'s buttons do.
#[derive(Clone, Copy)]
pub struct OnePress(Stored<Option<Point<Points>>>);

/// As Windows has it, unless the user changed it.
const DOUBLE_CLICK: Duration = Duration::from_millis(500);
/// How far apart, in points, the two presses of one can be.
const NEAR: f32 = 6.0;

#[derive(Debug, Clone, PartialEq)]
struct Click {
    at: Point<Points>,
    when: Instant,
    /// What was pressed, by its name.
    what: SharedString,
}

impl Click {
    /// `next` is the second press of a double click on this one, and another control.
    fn is_half_of(&self, next: &Self) -> bool {
        self.what != next.what
            && next.when.duration_since(self.when) < DOUBLE_CLICK
            && (next.at.x.0 - self.at.x.0).abs() < NEAR
            && (next.at.y.0 - self.at.y.0).abs() < NEAR
    }
}

thread_local! {
    /// The last click on any control. The interface has one thread.
    static LAST: RefCell<Option<Click>> = const { RefCell::new(None) };
}

impl OnePress {
    /// In the body of the control's component.
    pub fn new() -> Self {
        Self(stored(None))
    }

    /// The mouse went up over the control, right before its press.
    pub fn released(self, e: &MouseEvent) {
        self.0.replace(Some(e.page_position));
    }

    /// Whether a press counts on the control, whose name is `what` now. One
    /// from the keyboard or a screen reader always does.
    pub fn takes(self, what: SharedString) -> bool {
        let Some(at) = self.0.replace(None) else {
            return true;
        };
        let now = Click {
            at,
            when: Instant::now(),
            what,
        };
        LAST.with_borrow_mut(|last| match last {
            Some(first) if first.is_half_of(&now) => {
                // A third press right after it is of the same mind.
                first.when = now.when;
                false
            }
            _ => {
                *last = Some(now);
                true
            }
        })
    }
}

impl Default for OnePress {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_double_click_is_of_what_was_under_its_first_press() {
        let start = Instant::now();
        let click = |what: &'static str, ms: u64, x: f32| Click {
            at: point(px(x), px(960.0)),
            when: start + Duration::from_millis(ms),
            what: what.into(),
        };
        let first = click("Open trash folder", 0, 1350.0);
        assert!(first.is_half_of(&click("Restore all 10", 200, 1351.0)));
        // Someone who saw the new page, or meant another button.
        assert!(!first.is_half_of(&click("Restore all 10", 700, 1350.0)));
        assert!(!first.is_half_of(&click("Restore all 10", 200, 1250.0)));
        // The same button again, such as the way to the next group.
        assert!(!click("Next", 0, 5.0).is_half_of(&click("Next", 100, 5.0)));
    }
}
