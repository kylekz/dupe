//! Controls that hold a choice: switch, checkbox, radio and option card.

use nsh_base as base;
use nsh_core::prelude::*;

use super::{icon::*, tokens::*};

/// The props of [`Switch`].
#[derive(Debug, Clone, PartialEq, Props)]
pub struct SwitchProps {
    /// On or off; the owner changes it in `on_change`.
    #[prop(default)]
    pub checked: Prop<bool>,
    /// What it turns on, for screen readers: its visible text is beside it.
    pub label: Prop<SharedString>,
    #[prop(default)]
    pub disabled: Prop<bool>,
}

/// The events of [`Switch`].
#[derive(Debug, Clone, PartialEq, Event)]
pub enum SwitchEvent {
    #[args(checked)]
    Change(bool),
}

/// An on / off switch, 36 by 22, that takes effect at once.
#[component]
pub fn Switch(props: SwitchProps, cx: Scope<SwitchEvent>) -> impl IntoElement {
    base::switch()
        .checked(props.checked)
        .disabled(props.disabled)
        .accessibility_label(move || Some(props.label.get()))
        .on_change(move |next: &bool| cx.emit(SwitchEvent::Change(*next)))
        .flex_none()
        .rounded_full()
        .hit_slop(EdgeInsets::all(px(4.0)))
        .focus_visible(focus_ring)
        .disabled_style(|s| s.opacity(0.45))
        .track_class("hover:bg-accent")
        .track_style(|s| {
            s.w(px(36.0))
                .h(px(22.0))
                .justify_center()
                .px(px(2.0))
                .rounded_full()
                .border_1()
                .border_color(muted)
                .transition_colors()
                .duration(FAST)
                .ease_out()
                .checked(|s| s.bg(primary).border_color(primary))
        })
        .thumb_style(|s| {
            s.size(px(16.0))
                .rounded_full()
                .bg(muted)
                .transition()
                .duration(move || if reduce_motion() { 0.0 } else { FAST })
                .ease_out()
                .checked(|s| s.bg(inverse).translate_x(px(14.0)))
        })
}

/// The props of [`Checkbox`].
#[derive(Debug, Clone, PartialEq, Props)]
pub struct CheckboxProps {
    #[prop(default)]
    pub checked: Prop<bool>,
    /// Shown beside the box; pressing it counts.
    pub label: Prop<SharedString>,
    /// A line under the label, which is semibold with one, as a radio's.
    pub note: Prop<Option<SharedString>>,
    #[prop(default)]
    pub disabled: Prop<bool>,
}

/// The events of [`Checkbox`].
#[derive(Debug, Clone, PartialEq, Event)]
pub enum CheckboxEvent {
    #[args(checked)]
    Change(bool),
}

/// A checkbox with its label.
#[component]
pub fn Checkbox(props: CheckboxProps, cx: Scope<CheckboxEvent>) -> impl IntoElement {
    base::checkbox()
        .checked(props.checked)
        .disabled(props.disabled)
        .on_change(move |next: &bool| cx.emit(CheckboxEvent::Change(*next)))
        .flex_row()
        .items_center()
        .self_start()
        .gap(px(10.0))
        .rounded(radius_badge)
        .type_body()
        .text_color(ink)
        .focus_visible(focus_ring)
        .disabled_style(|s| s.opacity(0.45))
        .indicator_style(|s| {
            s.size(px(18.0))
                .flex_none()
                .items_center()
                .justify_center()
                .rounded(radius_badge)
                .border(px(1.5))
                .border_color(muted)
                .bg(raise)
                .text_color(inverse)
                .transition_colors()
                .duration(INSTANT)
                .checked(|s| s.bg(primary).border_color(primary))
        })
        .indicator(
            view()
                .opacity(move || if props.checked.get() { 1.0_f32 } else { 0.0 })
                .child(icon(IconName::Check, 13.0)),
        )
        .child(if props.note.with_untracked(Option::is_some) {
            labels(props.label, props.note, false).into_element()
        } else {
            text(props.label).flex_shrink(1.0).into_element()
        })
}

/// The circle of a radio, beside a first line of text `line` tall at any text size.
fn dot(checked: Prop<bool>, line: f32) -> impl IntoElement {
    view()
        .flex_none()
        .justify_center()
        .h(move || px(line * font_scale().max(1.0)))
        .child(ring_and_dot(checked))
}

/// A ring, and a dot in it while `checked`.
fn ring_and_dot(checked: Prop<bool>) -> impl IntoElement {
    view()
        .size(px(18.0))
        .flex_none()
        .items_center()
        .justify_center()
        .rounded_full()
        .border(px(1.5))
        .border_color(move || if checked.get() { primary() } else { muted() })
        .bg(raise)
        .transition_colors()
        .duration(INSTANT)
        .child(
            view()
                .size(px(10.0))
                .rounded_full()
                .bg(primary)
                .transition()
                .duration(move || if reduce_motion() { 0.0 } else { INSTANT })
                .ease_out()
                .opacity(move || if checked.get() { 1.0_f32 } else { 0.0 })
                .scale(move || if checked.get() { 1.0_f32 } else { 0.5 }),
        )
}

/// The props of [`Radio`].
#[derive(Debug, Clone, PartialEq, Props)]
pub struct RadioProps {
    #[prop(default)]
    pub checked: Prop<bool>,
    /// The option.
    pub label: Prop<SharedString>,
    /// A line under the label.
    pub note: Prop<Option<SharedString>>,
    #[prop(default)]
    pub disabled: Prop<bool>,
}

/// The events of [`Radio`].
#[derive(Debug, Clone, PartialEq, Event)]
pub enum RadioEvent {
    /// The user chose it.
    Select,
}

/// One option of a set, with a note under it. Put the set in
/// [`radio_group`], which gives it one Tab stop and the arrow keys.
#[component]
pub fn Radio(props: RadioProps, cx: Scope<RadioEvent>) -> impl IntoElement {
    base::radio()
        .checked(props.checked)
        .disabled(props.disabled)
        .on_change(move |_: &bool| cx.emit(RadioEvent::Select))
        .flex_row()
        .items_start()
        .gap(px(10.0))
        .rounded(radius_badge)
        .type_body()
        .text_color(ink)
        .focus_visible(focus_ring)
        .disabled_style(|s| s.opacity(0.45))
        .child(dot(props.checked, 19.0))
        .child(labels(props.label, props.note, false))
}

fn labels(label: Prop<SharedString>, note: Prop<Option<SharedString>>, large: bool) -> View {
    view()
        .flex_1()
        .min_w(px(0.0))
        .gap(px(if large { 3.0 } else { 2.0 }))
        .child(if large {
            text(label).type_subheading()
        } else {
            text(label).semibold()
        })
        .child(when(
            move || note.with(Option::is_some),
            move || {
                let line = text(move || note.get().unwrap_or_default()).text_color(muted);
                if large { line } else { line.type_small() }
            },
        ))
}

/// The set around [`radio`]s and [`option_card`]s, named `label` for
/// screen readers. Lay it out like a view.
pub fn radio_group(label: impl Into<SharedString>) -> base::RadioGroupElement {
    base::radio_group().accessibility_label(label.into())
}

/// The props of [`OptionCard`].
#[derive(Debug, Clone, PartialEq, Props)]
pub struct OptionCardProps {
    #[prop(default)]
    pub checked: Prop<bool>,
    pub label: Prop<SharedString>,
    pub note: Prop<Option<SharedString>>,
    /// What the option looks like, on a black strip at the top.
    pub children: Prop<Children>,
}

/// The events of [`OptionCard`].
#[derive(Debug, Clone, PartialEq, Event)]
pub enum OptionCardEvent {
    /// The user chose it.
    Select,
}

/// A radio drawn as a card with a picture of what it means.
#[component]
pub fn OptionCard(props: OptionCardProps, cx: Scope<OptionCardEvent>) -> impl IntoElement {
    let checked = props.checked;
    base::radio()
        .checked(checked)
        .on_change(move |_: &bool| cx.emit(OptionCardEvent::Select))
        .gap(px(14.0))
        .pt(px(12.0))
        .px(px(12.0))
        .pb(px(18.0))
        .rounded(radius_card)
        .bg(panel)
        .type_body()
        .text_color(ink)
        // A ring drawn inside the card, so choosing it moves nothing.
        .inset_ring(move || px(if checked.get() { 2.0 } else { 1.0 }))
        .inset_ring_color(move || if checked.get() { ink() } else { line() })
        .transition()
        .duration(INSTANT)
        .hover(|s| s.bg(raise))
        .focus_visible(focus_ring)
        .child(
            view()
                .h(px(128.0))
                .flex_row()
                .items_center()
                .justify_center()
                .gap(px(10.0))
                .rounded(px(4.0))
                .bg(strip)
                .overflow_hidden()
                .child(props.children),
        )
        .child(
            view()
                .flex_row()
                .gap(px(10.0))
                .px(px(6.0))
                .child(dot(checked, 22.0))
                .child(labels(props.label, props.note, true)),
        )
}
