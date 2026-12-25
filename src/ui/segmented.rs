use nsh_base as base;
use nsh_core::{geometry::Axis, prelude::*};

use super::tokens::*;

/// The props of [`Segment`].
#[derive(Debug, Clone, PartialEq, Props)]
pub struct SegmentProps {
    pub label: Prop<SharedString>,
    /// A quieter number after the label.
    pub count: Prop<Option<u32>>,
    #[prop(default)]
    pub selected: Prop<bool>,
    #[prop(default)]
    pub disabled: Prop<bool>,
}

/// The events of [`Segment`].
#[derive(Debug, Clone, PartialEq, Event)]
pub enum SegmentEvent {
    /// The user chose it.
    Select,
}

/// One choice of a [`segments`] row.
#[component]
pub fn Segment(props: SegmentProps, cx: Scope<SegmentEvent>) -> impl IntoElement {
    let selected = props.selected;
    base::toggle()
        .pressed(selected)
        .disabled(props.disabled)
        .on_change(move |_: &bool| {
            if !selected.get_untracked() {
                cx.emit(SegmentEvent::Select);
            }
        })
        .flex_row()
        .flex_none()
        .items_center()
        .justify_center()
        .gap(px(4.0))
        .min_h(px(32.0))
        .px(px(12.0))
        .rounded(radius_control)
        .type_body()
        .medium()
        .whitespace_nowrap()
        .text_color(move || if selected.get() { inverse() } else { ink() })
        .bg(move || {
            if selected.get() {
                primary()
            } else {
                AdaptiveColor::TRANSPARENT
            }
        })
        .hover(move |s| {
            s.bg(move || {
                if selected.get() {
                    primary_hover()
                } else {
                    wash()
                }
            })
        })
        .active(move |s| {
            pressed(s).bg(move || {
                if selected.get() {
                    primary_press()
                } else {
                    wash_press()
                }
            })
        })
        .transition()
        .duration(INSTANT)
        .ease_out()
        .focus_visible(focus_ring)
        .disabled_style(|s| s.opacity(0.45))
        .child(text(props.label))
        .child(when(
            move || props.count.get().is_some(),
            move || {
                text(move || crate::format::count(props.count.get().unwrap_or(0) as usize))
                    .font_weight(FontWeight::NORMAL)
                    .tabular_nums()
            },
        ))
}

/// The row of [`Segment`]s of which one is on (a filter, a zoom), named
/// `label` for screen readers: one Tab stop, the arrow keys move in it.
pub fn segments(label: impl Into<SharedString>) -> base::ToggleGroupElement {
    base::toggle_group()
        .axis(Axis::Horizontal)
        .accessibility_label(label.into())
        .flex_row()
        .flex_wrap()
        .gap(px(6.0))
}
