use nsh_core::prelude::*;

use crate::{format, store::store, ui::*};

/// A running scan.
#[component]
pub fn Scanning() -> impl IntoElement {
    let store = store();
    let found = move || store.snapshot(|s| s.groups.len());
    page(
        header_bar().child(wordmark()).child(
            text(move || store.folder_label())
                .semibold()
                .flex_shrink(1.0)
                .truncate(),
        ),
        view().flex_1(),
        Some(
            footer_bar()
                .child(
                    text("The groups open for review when the scan finishes.")
                        .text_color(muted)
                        .mr(px(8.0)),
                )
                .child(
                    button()
                        .label("Stop scan")
                        .size(ButtonSize::Large)
                        .on_press(move || store.stop_scan()),
                )
                .child(
                    // The engine hands over its groups when the scan ends, and
                    // the store opens the review then: until that changes this
                    // button says what is coming.
                    button()
                        .label(move || match found() {
                            0 => "Review".to_owned(),
                            n => format!("Review {}", format::plural(n, "group")),
                        })
                        .variant(ButtonVariant::Primary)
                        .size(ButtonSize::Large)
                        .disabled(true),
                )
                .gap_x(px(12.0))
                .justify_end()
                .into_element(),
        ),
    )
}
