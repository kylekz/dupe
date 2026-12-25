use dupe_core::trash::{EntryState, TrashPlace};
use nsh_core::prelude::*;

use super::back_button;
use crate::{
    format,
    store::{Page, place_label, store},
    ui::*,
};

/// What was moved, and the way back.
#[component]
pub fn Trash() -> impl IntoElement {
    let store = store();
    let left = computed(move || {
        let batches = store.batches();
        let in_trash = || {
            let entries = batches.iter().flat_map(|b| &b.entries);
            entries.filter(|e| e.state == EntryState::InTrash)
        };
        (in_trash().count(), in_trash().map(|e| e.size).sum::<u64>())
    });
    let idle = move || left.get().0 > 0 && store.restoring().is_none();
    // Where the newest clean-up went, or the next one would.
    let place = move || match store.batches().first() {
        Some(batch) => place_label(&batch.root, &batch.place),
        None => store.trash_label(),
    };
    let folder = move || {
        let batches = store.batches();
        let batch = batches.first()?;
        Some(match &batch.place {
            TrashPlace::InScanned { name } => batch.root.join(name),
            TrashPlace::NextToFile { .. } => batch.entries.first()?.trashed.parent()?.to_owned(),
            TrashPlace::Folder { path } => path.clone(),
        })
    };
    page(
        header_bar()
            .child(back_button(store, move || match store.back_page() {
                Page::Review => "All groups",
                Page::Scanning => "Scan",
                _ => "New scan",
            }))
            .child(title("Trash folder").flex_none())
            .child(text(place).flex_1().truncate().text_color(muted))
            .child(
                button()
                    .label(if cfg!(windows) {
                        "Show in File Explorer"
                    } else if cfg!(target_os = "macos") {
                        "Show in Finder"
                    } else {
                        "Show in file manager"
                    })
                    .disabled(move || store.batches().is_empty())
                    .on_press(move || {
                        if let Some(folder) = untracked(folder) {
                            store.reveal(folder);
                        }
                    }),
            ),
        view().flex_1(),
        Some(
            footer_bar()
                .child(footer_total(
                    move || format::bytes(left.get().1),
                    text(move || match store.restoring() {
                        Some(work) => format!(
                            "{} of {} done",
                            format::count(work.done),
                            format::plural(work.total, "file")
                        ),
                        None => {
                            format!(
                                "{} in the trash folder",
                                format::plural(left.get().0, "file")
                            )
                        }
                    })
                    .semibold(),
                    move || match left.get().0 {
                        0 => "Files you move show up here.",
                        _ => "These still take up space until you empty the folder.",
                    },
                ))
                .child(
                    button()
                        .label("Empty into system trash…")
                        .size(ButtonSize::Large)
                        .disabled(move || !idle())
                        .on_press(move || store.empty_trash()),
                )
                .child(
                    button()
                        .label(move || match left.get().0 {
                            0 => "Restore all".to_owned(),
                            n => format!("Restore all {}", format::count(n)),
                        })
                        .variant(ButtonVariant::Primary)
                        .size(ButtonSize::Large)
                        .disabled(move || !idle())
                        .on_press(move || store.restore_all()),
                )
                .into_element(),
        ),
    )
}
