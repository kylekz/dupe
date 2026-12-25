use nsh_base as base;
use nsh_core::prelude::*;

use super::{icon::*, press::OnePress, tokens::*};

/// What a button is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, PropEnum)]
pub enum ButtonVariant {
    /// The one main action of a screen, or the way out of a popover or a dialog.
    Primary,
    /// Every other action.
    #[default]
    Outline,
    /// An action on a black strip.
    Strip,
    /// A quiet, underlined action on a black strip.
    StripGhost,
}

/// How tall a button is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, PropEnum)]
pub enum ButtonSize {
    /// 26: beside a line of text.
    XSmall,
    /// 32: in a table's row.
    Small,
    /// 34: headers and popovers.
    #[default]
    Medium,
    /// 40: footers.
    Large,
}

/// The props of [`Button`].
#[derive(Debug, Clone, PartialEq, Props)]
pub struct ButtonProps {
    /// What it says.
    pub label: Prop<SharedString>,
    /// Drawn before the label.
    pub icon: Prop<Option<IconName>>,
    /// Read once, when the button is made.
    #[prop(default)]
    pub variant: Prop<ButtonVariant>,
    /// Read once, when the button is made.
    #[prop(default)]
    pub size: Prop<ButtonSize>,
    #[prop(default)]
    pub disabled: Prop<bool>,
    /// Its action is running: it takes no presses and a screen reader says it is busy.
    #[prop(default)]
    pub busy: Prop<bool>,
    /// What a screen reader says when the label alone is not enough ("Restore a.jpg").
    pub accessibility_label: Prop<Option<SharedString>>,
    /// Keys that do the same (`"mod+n"`), shown as a hint under the pointer:
    /// the page binds them. Read once, when the button is made.
    pub shortcut: Prop<Option<SharedString>>,
}

/// The events of [`Button`].
#[derive(Debug, Clone, PartialEq, Event)]
pub enum ButtonEvent {
    Press,
}

/// A button with a label: `button().label("New scan").on_press(..)`.
#[component]
pub fn Button(props: ButtonProps, cx: Scope<ButtonEvent>) -> impl IntoElement {
    let variant = props.variant.get_untracked();
    let size = props.size.get_untracked();
    let on_strip = matches!(variant, ButtonVariant::Strip | ButtonVariant::StripGhost);
    let (height, padding) = match (on_strip, size) {
        (true, _) => (28.0, 10.0),
        (_, ButtonSize::XSmall) => (26.0, 10.0),
        (_, ButtonSize::Small) => (32.0, 12.0),
        (_, ButtonSize::Medium) => (34.0, 14.0),
        (_, ButtonSize::Large) => (40.0, 19.0),
    };
    // A header's back button sits closer to its icon's edge.
    let with_icon = props.icon.get_untracked().is_some();
    let one = OnePress::new();
    let name = move || (props.accessibility_label.get()).unwrap_or_else(|| props.label.get());
    base::button()
        .disabled(move || props.disabled.get() || props.busy.get())
        .busy(props.busy)
        .accessibility_label(props.accessibility_label)
        .on_mouse_up(move |e: &MouseEvent| one.released(e))
        .on_press(move || {
            if one.takes(untracked(name)) {
                cx.emit(ButtonEvent::Press);
            }
        })
        .flex_row()
        .flex_none()
        .items_center()
        .justify_center()
        .gap(px(8.0))
        .min_h(px(height))
        .px(px(padding))
        .when(with_icon, |b| b.pl(px(padding - 3.0)))
        .rounded(match (on_strip, size) {
            (true, _) | (_, ButtonSize::XSmall) => radius_strip,
            (_, ButtonSize::Large) => radius_large,
            _ => radius_control,
        })
        .map(|b| match size {
            _ if on_strip => b.type_small().medium(),
            ButtonSize::XSmall => b.type_small().medium(),
            ButtonSize::Large => b.type_body().text_size(px(15.0)).semibold(),
            _ => b.type_body().medium(),
        })
        .whitespace_nowrap()
        .map(|b| surface(b, variant))
        .when(variant == ButtonVariant::StripGhost, |b| {
            b.px(px(8.0)).underline().underline_offset(px(3.0))
        })
        .transition()
        .duration(INSTANT)
        .ease_out()
        .active(pressed)
        .focus_visible(focus_ring)
        .disabled_style(|s| s.opacity(0.45))
        .child(when(
            move || props.icon.get().is_some(),
            move || props.icon.get_untracked().map(|name| icon(name, 16.0)),
        ))
        .child(text(props.label))
        .when_some(props.shortcut.get_untracked(), |b, keys| {
            let keys = SharedString::from(key_label(&keys));
            b.tooltip(hint(move || keys.clone()))
        })
}

/// The colors of `variant` at rest, hovered, pressed and disabled.
fn surface(b: base::ButtonElement, variant: ButtonVariant) -> base::ButtonElement {
    let clear = || AdaptiveColor::TRANSPARENT;
    match variant {
        ButtonVariant::Primary => b
            .bg(primary)
            .text_color(inverse)
            .hover(|s| s.bg(primary_hover))
            .active(|s| s.bg(primary_press))
            .disabled_style(|s| s.bg(primary)),
        ButtonVariant::Outline => b
            .bg(raise)
            .text_color(ink)
            .border_1()
            .border_color(line)
            .hover(|s| s.bg(raise_hover))
            .active(|s| s.bg(raise_press))
            .disabled_style(|s| s.bg(raise)),
        ButtonVariant::Strip => b
            .bg(strip_raise)
            .text_color(on_strip)
            .hover(|s| s.bg(strip_raise_hover))
            .active(|s| s.bg(strip_raise_press))
            .disabled_style(|s| s.bg(strip_raise)),
        ButtonVariant::StripGhost => b
            .text_color(on_strip)
            .hover(|s| s.bg(strip_raise))
            .active(|s| s.bg(strip_raise_hover))
            .disabled_style(move |s| s.bg(clear)),
    }
}

/// The props of [`IconButton`].
#[derive(Debug, Clone, PartialEq, Props)]
pub struct IconButtonProps {
    /// What it shows.
    pub icon: Prop<IconName>,
    /// What it does, for screen readers and, unless `quiet`, as a hint
    /// under the pointer.
    pub label: Prop<SharedString>,
    /// No hint: the same small control repeats down a list.
    #[prop(default)]
    pub quiet: Prop<bool>,
    #[prop(default)]
    pub disabled: Prop<bool>,
}

/// The events of [`IconButton`].
#[derive(Debug, Clone, PartialEq, Event)]
pub enum IconButtonEvent {
    Press,
}

/// A small button that is only an icon, 26 by 28.
#[component]
pub fn IconButton(props: IconButtonProps, cx: Scope<IconButtonEvent>) -> impl IntoElement {
    let one = OnePress::new();
    let button = base::button()
        .disabled(props.disabled)
        .accessibility_label(move || Some(props.label.get()))
        .on_mouse_up(move |e: &MouseEvent| one.released(e))
        .on_press(move || {
            if one.takes(props.label.get_untracked()) {
                cx.emit(IconButtonEvent::Press);
            }
        })
        .flex_none()
        .items_center()
        .justify_center()
        .w(px(26.0))
        .h(px(28.0))
        .rounded(radius_strip)
        .text_color(ink)
        .hover(|s| s.bg(wash))
        .active(|s| pressed(s).bg(wash_press))
        .transition()
        .duration(INSTANT)
        .ease_out()
        .focus_visible(focus_ring)
        .disabled_style(|s| s.opacity(0.25).bg(|| AdaptiveColor::TRANSPARENT))
        .child(dynamic(move || icon(props.icon.get(), 14.0)));
    if props.quiet.get_untracked() {
        button
    } else {
        button.tooltip(hint(move || props.label.get()))
    }
}

/// The look of a hint under the pointer: `.tooltip(hint("Close"))`.
pub fn hint(label: impl Fn() -> SharedString + 'static) -> View {
    view()
        .px(px(8.0))
        .py(px(4.0))
        .rounded(radius_strip)
        .bg(primary)
        .text_color(inverse)
        .type_caption()
        .medium()
        .child(text(label))
}
