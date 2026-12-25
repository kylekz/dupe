use nsh_base as base;
use nsh_core::prelude::*;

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
    /// Something is wrong with the text: the page says what, beside the field.
    #[prop(default)]
    pub wrong: Prop<bool>,
}

/// The events of [`TextInput`].
#[derive(Debug, Clone, PartialEq, Event)]
pub enum TextInputEvent {
    #[args(value)]
    Change(String),
}

/// A one-line text field, 34 tall. Give it a width.
#[component]
pub fn TextInput(props: TextInputProps, cx: Scope<TextInputEvent>) -> impl IntoElement {
    base::input()
        .value(move || props.value.get().to_string())
        .placeholder(move || props.placeholder.get().unwrap_or_default().to_string())
        .placeholder_color(|| if dark() { muted().dark } else { muted().light })
        .label(props.label)
        .on_change(move |text: &str| cx.emit(TextInputEvent::Change(text.to_owned())))
        .h(|| px(34.0 * font_scale().max(1.0)))
        .px(px(10.0))
        .rounded(radius_control)
        .border_1()
        .border_color(move || if props.wrong.get() { danger() } else { muted() })
        .bg(raise)
        .type_body()
        .text_color(ink)
        .focus(focus_ring)
}
