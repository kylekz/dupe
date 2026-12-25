//! What shows over a page: popovers, dialogs and the system's alert.

use nsh_base as base;
use nsh_core::{element::StyleRefinement, prelude::*};

use super::{button::*, icon::IconName, tokens::*};

/// The surface of popovers and dialogs.
pub fn overlay_surface(s: StyleRefinement) -> StyleRefinement {
    s.rounded(radius_popover)
        .border_1()
        .border_color(line)
        .bg(panel)
        .text_color(ink)
        .type_body()
        .shadow_xl()
        .shadow_color(shadow())
}

/// `nsh_base`'s popover in the app's look, over a control that opens it: give
/// it `.trigger(..)`, and [`popover_panel`] with the same ref as its `.child(..)`.
/// Escape, a press outside and setting `open` close it.
pub fn popover(open: Signal<bool>, inside: ElementRef) -> base::PopoverElement {
    base::popover()
        .open(move || Some(open.get()))
        .on_open_change(move |e: &base::PopoverEvent| {
            if let base::PopoverEvent::OpenChange(next, _) = e {
                open.set(*next);
            }
        })
        // Else Tab would go through the whole page under it first.
        .on_open(move || inside.focus())
        .offset(px(10.0))
        .margin(px(12.0))
        .align(Align::Start)
        .popup_style(|s| {
            overlay_surface(s)
                .p(px(20.0))
                .gap(px(14.0))
                .transition()
                .duration(move || if reduce_motion() { 0.0 } else { FAST })
                .ease_out()
        })
        .popup_starting_style(|s| s.opacity(0.0).translate_y(px(4.0)))
        .popup_ending_style(|s| s.opacity(0.0).translate_y(px(4.0)))
}

/// What a [`popover`] shows, called `label` for screen readers. It takes the
/// keyboard as it opens, and Tab goes on to its first control.
pub fn popover_panel(inside: ElementRef, label: impl Into<SharedString>) -> View {
    view()
        .element_ref(&inside)
        .focusable(true)
        .role(AccessibilityRole::Group)
        .label(label.into())
}

/// A dialog over the window with a title, a close button and `content`;
/// shown while `open` holds. Escape, the close button and a press outside
/// call `on_close`.
pub fn dialog<E: IntoElements>(
    open: impl IntoReactive<bool>,
    title: impl Into<SharedString>,
    on_close: impl Fn() + Clone + 'static,
    content: impl Fn() -> E + 'static,
) -> impl IntoElement {
    let title = title.into();
    when(open, move || {
        let (escape, outside, close) = (on_close.clone(), on_close.clone(), on_close.clone());
        base::dialog().label(title.clone()).on_cancel(escape).child(
            view()
                .flex_1()
                .items_center()
                .justify_center()
                .p(px(24.0))
                .child(
                    view()
                        .absolute()
                        .inset_0()
                        .bg(scrim)
                        .focusable(false)
                        .accessibility_elements_hidden(true)
                        .on_press(outside),
                )
                .child(
                    view()
                        .style_with(overlay_surface)
                        .w_full()
                        .max_w(px(560.0))
                        .max_h_full()
                        .p(px(20.0))
                        .gap(px(14.0))
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(12.0))
                                .child(
                                    text(title.clone())
                                        .type_subheading()
                                        .flex_1()
                                        .role(AccessibilityRole::Header),
                                )
                                .child(
                                    icon_button()
                                        .icon(IconName::Close)
                                        .label("Close")
                                        .quiet(true)
                                        .on_press(close),
                                ),
                        )
                        .children(content().into_elements()),
                ),
        )
    })
}

/// Asks in the system's own alert before something the user cannot take
/// back; `true` when they chose `action`. Await it in a task (`spawn`).
pub async fn confirm(
    title: impl Into<SharedString>,
    message: impl Into<SharedString>,
    action: impl Into<SharedString>,
) -> bool {
    let answer = base::alert_dialog()
        .title(title)
        .description(message)
        .cancel("cancel", "Cancel")
        .destructive("go", action)
        .close_on_escape(true)
        .show();
    match answer.await {
        Ok(result) => result.action.as_deref() == Some("go"),
        Err(error) => {
            log::error!("the confirmation did not show: {error}");
            false
        }
    }
}
