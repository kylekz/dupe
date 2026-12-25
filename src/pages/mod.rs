//! The screens. Each is a component that reads the store and builds from `ui`.

mod compare;
#[cfg(debug_assertions)]
mod gallery;
mod left_out;
mod place;
mod review;
mod scanning;
mod start;
mod trash;

#[cfg(debug_assertions)]
pub use gallery::*;
pub use {compare::*, review::*, scanning::*, start::*, trash::*};

use dupe_core::{MatchLevel, MediaKind};
use nsh_core::prelude::*;

use crate::{
    format,
    store::{Page, Store},
    ui::*,
};

/// The header's way to the trash folder.
fn trash_button(store: Store) -> impl IntoElement {
    button()
        .label("Trash folder")
        .icon(IconName::Trash)
        .shortcut("mod+t")
        .on_press(move || store.go(Page::Trash))
}

/// The header's way back: from the trash folder, a comparison or a new scan.
fn back_button(store: Store, label: impl IntoReactive<SharedString>) -> impl IntoElement {
    button()
        .label(Prop::from(label.into_reactive()))
        .icon(IconName::ChevronLeft)
        .on_press(move || {
            store.go_back();
        })
}

/// Escape and Alt+Left go back while `free` holds: nothing is open over the
/// page that Escape should close first. nsh's own going back (`on_back_press`)
/// only hears the keys of its main surface, and ours is a window of the app's own.
fn back_keys(store: Store, free: impl Fn() -> bool + 'static) {
    let free = computed(free);
    effect(move || {
        if free.get() {
            for keys in ["escape", "alt+left"] {
                on_key(keys, move |_| {
                    store.go_back();
                });
            }
        }
    });
}

/// What is alike in a group of `files`: `Same picture, 3 copies`.
fn match_kind(level: MatchLevel, kind: MediaKind, files: usize) -> String {
    let files = format::count(files);
    match (level, kind) {
        (MatchLevel::Identical, _) => format!("Identical, {files} copies"),
        (MatchLevel::Resaved, MediaKind::Photo) => format!("Same picture, {files} copies"),
        (MatchLevel::Resaved, MediaKind::Video) => format!("Same video, {files} copies"),
        (MatchLevel::Similar, _) => format!("Similar shots, {files} files"),
    }
}

/// Why re-saved videos are not among the groups.
const NO_FFMPEG: &str = "Re-saved videos were not compared, since that needs ffmpeg.";

/// Pushes what follows it to the end of a header.
fn spacer() -> View {
    view().flex_1()
}
