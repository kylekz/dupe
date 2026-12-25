//! Things to press that hold more than a label: a row of a list, a picture.

use nsh_base as base;
use nsh_core::{geometry::Axis, prelude::*};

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
