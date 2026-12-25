use nsh_core::prelude::*;

use super::{back_button, spacer, trash_button};
use crate::{format, store::store, ui::*};

/// Choosing a folder and what to look for.
#[component]
pub fn Start() -> impl IntoElement {
    let store = store();
    let folder = move || format::short(&store.folder());
    page(
        header_bar()
            // A scan that was reviewed is still there.
            .child(when(
                move || store.has_report(),
                move || back_button(store, "All groups"),
            ))
            .child(wordmark())
            .child(spacer())
            .child(trash_button(store)),
        view().flex_1(),
        Some(
            footer_bar()
                .child(
                    text("Scanning only reads. You choose what moves afterwards.")
                        .text_color(muted),
                )
                .child(
                    button()
                        .label(move || format!("Scan {}", folder()))
                        .shortcut("mod+enter")
                        .variant(ButtonVariant::Primary)
                        .size(ButtonSize::Large)
                        .on_press(move || store.start_scan()),
                )
                .justify_end()
                .into_element(),
        ),
    )
}
