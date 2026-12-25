use nsh_base as base;
use nsh_core::{LiveRegion, prelude::*};

use super::tokens::*;

/// The props of [`TextInput`].
#[derive(Debug, Clone, PartialEq, Props)]
pub struct TextInputProps {
    /// The text; the owner changes it in `on_change`.
    #[prop(default)]
    pub value: Prop<SharedString>,
    /// What it is, for screen readers.
    pub label: Prop<SharedString>,
    pub placeholder: Prop<Option<SharedString>>,
    /// What is wrong with the text, shown under it.
    pub error: Prop<Option<SharedString>>,
    /// Something is wrong with the text, which is said beside the field.
    #[prop(default)]
    pub wrong: Prop<bool>,
    #[prop(default)]
    pub disabled: Prop<bool>,
}

/// The events of [`TextInput`].
#[derive(Debug, Clone, PartialEq, Event)]
pub enum TextInputEvent {
    #[args(value)]
    Change(String),
    /// Enter.
    #[args(value)]
    Submit(String),
}

/// A one-line text field, 34 tall. Give it a width.
#[component]
pub fn TextInput(props: TextInputProps, cx: Scope<TextInputEvent>) -> impl IntoElement {
    let has_error = move || props.error.with(Option::is_some);
    let wrong = move || has_error() || props.wrong.get();
    view()
        .gap(px(4.0))
        .child(
            base::input()
                .value(move || props.value.get().to_string())
                .placeholder(move || props.placeholder.get().unwrap_or_default().to_string())
                .label(props.label)
                .readonly(props.disabled)
                .on_change(move |text: &str| cx.emit(TextInputEvent::Change(text.to_owned())))
                .on_submit(move |text: &str| cx.emit(TextInputEvent::Submit(text.to_owned())))
                .h(|| px(34.0 * font_scale().max(1.0)))
                .px(px(10.0))
                .rounded(radius_control)
                .border_1()
                .border_color(move || if wrong() { danger() } else { muted() })
                .bg(raise)
                .type_body()
                .text_color(ink)
                .opacity(move || if props.disabled.get() { 0.45_f32 } else { 1.0 })
                .focus(focus_ring),
        )
        .child(when(has_error, move || {
            text(move || props.error.get().unwrap_or_default())
                .type_caption()
                .text_color(danger)
                .accessibility_live_region(|| LiveRegion::Polite)
        }))
}
