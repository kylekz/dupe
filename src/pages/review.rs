mod folders;
mod rules;
mod sheet;
mod strips;

use dupe_core::MatchLevel;
use nsh_core::prelude::*;

use self::{rules::rules_panel, strips::strips};
use super::{place::place_popover, spacer, trash_button};
use crate::{
    format,
    store::{Filter, Page, Store, place_label, store},
    ui::*,
};

/// The width of the rules' panel at the usual text size.
const RULES_WIDTH: f32 = 328.0;

/// The groups found, the keep rules, and the move.
#[component]
pub fn Review() -> impl IntoElement {
    let store = store();
    // Wider for larger text, while the strips keep most of the window.
    let panel_width = computed(|| {
        (RULES_WIDTH * font_scale())
            .min(window().width.0 * 0.36)
            .clamp(RULES_WIDTH, 460.0)
    });
    page(
        header_bar()
            .child(wordmark())
            .child(
                view()
                    .flex_row()
                    .items_baseline()
                    .flex_shrink(1.0)
                    .min_w(px(0.0))
                    .gap(px(10.0))
                    .child(
                        text(move || store.folder_label())
                            .semibold()
                            .flex_shrink(1.0)
                            .truncate(),
                    )
                    // Gives way before the folder does.
                    .child(
                        text(move || {
                            let found = store.report(|r| (r.groups.len(), r.scanned));
                            let (groups, files) = found.unwrap_or_default();
                            format!(
                                "{} found in {}",
                                format::plural(groups, "group"),
                                format::plural(files, "file")
                            )
                        })
                        .flex_shrink(1000.0)
                        .min_w(px(0.0))
                        .truncate()
                        .text_color(muted),
                    ),
            )
            .child(spacer())
            .child(
                view()
                    .flex_row()
                    .flex_none()
                    .gap(px(8.0))
                    .child(
                        button()
                            .label("New scan")
                            .shortcut("mod+n")
                            .on_press(move || store.new_scan()),
                    )
                    .child(trash_button(store)),
            ),
        when(
            move || store.report(|r| r.groups.is_empty()).unwrap_or(false),
            move || nothing_found(store),
        )
        .otherwise(move || {
            view()
                .flex_1()
                .flex_row()
                .child(rules_panel(store, panel_width))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .child(strips(store, panel_width))
                        .child(footer(store)),
                )
        }),
        None,
    )
}

/// The scan found no copies.
fn nothing_found(store: Store) -> impl IntoElement {
    let looked = move || {
        let files = store.report(|r| r.scanned).unwrap_or(0);
        format!(
            "Dupe looked at {} in {}.",
            format::plural(files, "file"),
            store.folder_label()
        )
    };
    let advice = move || match store.setting(|s| s.level) {
        MatchLevel::Identical => {
            "Only identical files were looked for. A new scan can also match resized and re-saved ones."
        }
        MatchLevel::Resaved => {
            "Bursts and second tries are not counted. A new scan can look for similar shots too."
        }
        MatchLevel::Similar => "Nothing in it looks like anything else.",
    };
    let notes = computed(move || store.report(|r| strips::left_out(r)).unwrap_or_default());
    view()
        .flex_1()
        .items_center()
        .justify_center()
        .gap(px(8.0))
        .p(px(24.0))
        .child(
            text("No duplicates found")
                .type_display()
                .role(AccessibilityRole::Header)
                .text_center(),
        )
        .child(text(looked).text_center())
        .child(text(advice).text_color(muted).text_center())
        .child(when(
            move || notes.with(|n| !n.is_empty()),
            move || {
                text(move || notes.get())
                    .text_color(muted)
                    .text_center()
                    .max_w(px(560.0))
            },
        ))
        .child(
            button()
                .label("New scan")
                .variant(ButtonVariant::Primary)
                .size(ButtonSize::Large)
                .mt(px(14.0))
                .on_press(move || store.new_scan()),
        )
}

/// What the move will do, or did, and its button.
fn footer(store: Store) -> impl IntoElement {
    let ready = move || store.moving().is_none() && store.plan(|p| !p.plan.moves.is_empty());
    let moves = move || store.plan(|p| p.plan.moves.len());
    // A clean-up stays on screen until there is something new to move.
    let after = move || {
        store
            .moved()
            .filter(|_| !ready() && store.moving().is_none())
    };
    let left_behind = move || {
        let moved = store.moved().filter(|_| store.moving().is_none());
        moved.map_or(0, |m| m.stayed.len())
    };
    let figure = move || {
        let size = match after() {
            Some(moved) => moved.bytes,
            None => store.plan(|p| p.plan.bytes),
        };
        format::bytes(size)
    };
    let what = move || -> SharedString {
        if let Some(work) = store.moving() {
            format!(
                "Moving {} of {}",
                format::count(work.done),
                format::plural(work.total, "file")
            )
        } else if let Some(moved) = after() {
            let place = place_label(&moved.batch.root, &moved.batch.place);
            format!("{} moved to {place}", format::plural(moved.files, "file"))
        } else {
            let copies = format::plural(moves(), "duplicate");
            format!("in {copies}, going to {}", store.trash_label())
        }
        .into()
    };
    let note = move || -> SharedString {
        let (open, moved) = (store.plan(|p| p.plan.undecided), after().is_some());
        let left = left_behind();
        if left > 0 {
            let done = store.moved().map_or(0, |m| m.files);
            let stayed = if left == 1 {
                "1 stayed where it is. Its frame says why.".to_owned()
            } else {
                format!("{left} stayed where they are. Their frames say why.")
            };
            return format!("{} moved, {stayed}", format::plural(done, "file")).into();
        }
        let unnamed = after().map_or(0, |m| m.unnamed.len());
        if unnamed > 0 {
            return format!(
                "Nothing was deleted. {} could not be renamed.",
                format::plural(unnamed, "kept file")
            )
            .into();
        }
        match open {
            0 if moved => "Nothing was deleted.".into(),
            0 => "Nothing is deleted. You can put any file back.".into(),
            1 if moved => "1 group needs your pick and stayed where it is.".into(),
            1 => "1 group needs your pick and will stay where it is.".into(),
            n => format!(
                "{} need your pick and {} where they are.",
                format::plural(n, "group"),
                if moved { "stayed" } else { "will stay" }
            )
            .into(),
        }
    };
    let undo = move || {
        button()
            .label("Undo")
            .shortcut("mod+z")
            .size(ButtonSize::Large)
            .busy(move || store.restoring().is_some())
            .on_press(move || store.undo())
    };
    footer_bar()
        .child(footer_total(
            figure,
            view()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap_x(px(10.0))
                .gap_y(px(2.0))
                .child(text(what).semibold().flex_shrink(1.0))
                .child(when(ready, place_popover)),
            note,
        ))
        .child(when(
            move || left_behind() > 0 && store.filter() != Filter::NotMoved,
            move || {
                button()
                    .label(move || format!("Show {} not moved", format::count(left_behind())))
                    .size(ButtonSize::Large)
                    .on_press(move || store.set_filter(Filter::NotMoved))
            },
        ))
        .child(when(
            move || {
                after().is_some()
                    || (left_behind() > 0 && store.moved().is_some_and(|m| m.files > 0))
            },
            undo,
        ))
        .child(when(
            move || after().is_some(),
            move || {
                button()
                    .label("Open trash folder")
                    .variant(ButtonVariant::Primary)
                    .size(ButtonSize::Large)
                    .on_press(move || store.go(Page::Trash))
            },
        ))
        .child(when(
            move || ready() || store.moving().is_some(),
            move || {
                button()
                    .label(move || format!("Move {}", format::plural(moves(), "file")))
                    .shortcut("mod+enter")
                    .variant(ButtonVariant::Primary)
                    .size(ButtonSize::Large)
                    .busy(move || store.moving().is_some())
                    .on_press(move || store.move_files())
            },
        ))
}
