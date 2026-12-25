//! The bars at a page's top and bottom, and the page between them.

use nsh_base as base;
use nsh_core::{LiveRegion, prelude::*};

use super::tokens::*;

/// How tall a page's header is: also the height of the window's title bar,
/// so the system's window buttons sit centered in it.
pub const HEADER_HEIGHT: f32 = 55.0;

/// A page: its header, its content filling the rest, its footer.
pub fn page(
    header: impl IntoElement,
    content: impl IntoElement,
    footer: Option<AnyElement>,
) -> View {
    view()
        .flex_1()
        .child(header)
        .child(view().flex_1().min_h(px(0.0)).child(content))
        .child(footer)
}

/// The props of [`HeaderBar`].
#[derive(Debug, Clone, PartialEq, Props)]
pub struct HeaderBarProps {
    pub children: Prop<Children>,
}

/// A page's header, which is the window's title bar: dragging it moves the
/// window, and it keeps clear of the system's window buttons. Its children
/// are in a row.
#[component]
pub fn HeaderBar(props: HeaderBarProps) -> impl IntoElement {
    base::title_bar()
        .min_h(px(HEADER_HEIGHT))
        .bg(panel)
        .border_b_1()
        .border_color(line)
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .flex_row()
                .items_center()
                .gap(px(20.0))
                .px(px(20.0))
                .type_body()
                .text_color(ink)
                .child(props.children),
        )
}

/// The app's name, at the left of a header.
pub fn wordmark() -> impl IntoElement {
    text("Dupe").type_title().flex_none()
}

/// A header's title.
pub fn title(content: impl IntoReactive<SharedString>) -> Text {
    text(content)
        .type_title()
        .role(AccessibilityRole::Header)
        .accessibility_level(1)
        .flex_shrink(1.0)
        .truncate()
}

/// A page's footer: a row that wraps when it must.
pub fn footer_bar() -> View {
    view()
        .flex_row()
        .flex_wrap()
        .flex_none()
        .items_center()
        // Buttons on a line of their own stay at the right.
        .justify_end()
        .gap_x(px(20.0))
        .gap_y(px(10.0))
        .px(px(24.0))
        .py(px(14.0))
        .bg(panel)
        .border_t_1()
        .border_color(line)
        .type_body()
        .text_color(ink)
}

/// The large figure of a footer with its two lines.
pub fn footer_total(
    figure: impl IntoReactive<SharedString>,
    line: impl IntoElement,
    note: impl IntoReactive<SharedString>,
) -> View {
    view()
        .flex_row()
        .items_center()
        .gap(px(20.0))
        .flex_grow(1.0)
        .flex_shrink(1.0)
        .basis(move || px(280.0 * font_scale().max(1.0)))
        .min_w(px(0.0))
        .child(text(figure).type_total().flex_none())
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .accessibility_live_region(|| LiveRegion::Polite)
                .child(line)
                .child(text(note).type_small().text_color(muted)),
        )
}
