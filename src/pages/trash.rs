//! What was moved, and the way back.

mod rows;

use std::rc::Rc;

use dupe_core::trash::{Away, EntryState};
use nsh_core::{LiveRegion, platform::HourCycle, prelude::*};

use self::rows::{Corners, File, Listing, Row, trash_folder};
use super::{back_button, back_keys};
use crate::{
    format,
    store::{Page, Store, place_label, store},
    ui::*,
};

/// The most the table gets, in a wide window.
const TABLE_WIDTH: f32 = 1160.0;
/// The shares of the table's columns: file, came from, kept instead, size, put back.
const COLUMNS: [f32; 5] = [0.34, 0.17, 0.25, 0.11, 0.13];
/// The same with large text, where names can be cut and a size cannot.
const LARGE_COLUMNS: [f32; 5] = [0.3, 0.16, 0.22, 0.14, 0.18];

const EMPTY: &str = if cfg!(windows) {
    "Empty into Recycle Bin…"
} else if cfg!(target_os = "macos") {
    "Empty into the Trash…"
} else {
    "Empty into system trash…"
};

/// Emptying only moves the files on: the space is free when that is emptied too.
const STILL_TAKES: &str = if cfg!(windows) {
    "It still takes up space until you empty this folder and the Recycle Bin."
} else {
    "It still takes up space until you empty this folder and the system’s trash."
};
const STILL_TAKE: &str = if cfg!(windows) {
    "These still take up space until you empty this folder and the Recycle Bin."
} else {
    "These still take up space until you empty this folder and the system’s trash."
};

/// What was moved, clean-up by clean-up.
#[component]
pub fn Trash() -> impl IntoElement {
    let store = store();
    store.keep_looking();
    back_keys(store, move || !store.is_asking());
    let left = computed(move || {
        let batches = store.batches();
        let entries = batches.iter().flat_map(|b| &b.entries);
        let sizes = entries
            .filter(|e| e.state == EntryState::InTrash)
            .map(|e| e.size);
        sizes.fold((0, 0), |(files, bytes), size| (files + 1, bytes + size))
    });
    let idle = move || left.get().0 > 0 && store.restoring().is_none() && store.moving().is_none();
    page(
        header(store),
        files(store),
        Some(
            footer_bar()
                .child(footer_total(
                    move || format::bytes(left.get().1),
                    text(move || match store.restoring() {
                        Some(work) if work.done == 0 => {
                            format!("Working on {}", format::plural(work.total, "file"))
                        }
                        Some(work) => format!(
                            "{} of {} done",
                            format::count(work.done),
                            format::plural(work.total, "file")
                        ),
                        None => format!(
                            "{} in the trash folder",
                            format::plural(left.get().0, "file")
                        ),
                    })
                    .semibold(),
                    move || match left.get().0 {
                        0 => "Files you move show up here.",
                        1 => STILL_TAKES,
                        _ => STILL_TAKE,
                    },
                ))
                .child(
                    button()
                        .label(EMPTY)
                        .size(ButtonSize::Large)
                        .disabled(move || !idle())
                        .on_press(move || store.empty_trash()),
                )
                .child(
                    button()
                        .label(move || match left.get().0 {
                            0 => "Restore all".to_owned(),
                            1 => "Restore 1 file".to_owned(),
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

fn header(store: Store) -> impl IntoElement {
    // Where every clean-up here went, or the next one would.
    let place = move || {
        let batches = store.batches();
        let mut places: Vec<SharedString> = Vec::new();
        for batch in batches.iter() {
            let place = place_label(&batch.root, &batch.place);
            if !places.contains(&place) {
                places.push(place);
            }
        }
        match &places[..] {
            [] => store.trash_label(),
            [one] => one.clone(),
            many => format!("in {}", format::plural(many.len(), "place")).into(),
        }
    };
    let folder = move || store.batches().first().and_then(trash_folder);
    header_bar()
        .child(back_button(store, move || match store.back_page() {
            Page::Review => "All groups",
            Page::Scanning => "Scan",
            _ => "New scan",
        }))
        .child(title("Trash folder").flex_none())
        .child(text(place).flex_1().truncate().text_color(muted))
        .child(when(
            move || store.batches().len() < 2,
            move || {
                button()
                    .label(format::SHOW)
                    .disabled(move || store.batches().is_empty())
                    .on_press(move || {
                        if let Some(folder) = untracked(folder) {
                            store.open(folder);
                        }
                    })
            },
        ))
}

/// Every clean-up in one list.
fn files(store: Store) -> impl IntoElement {
    let listing = computed(move || {
        let (batches, returned) = (store.batches(), store.returned());
        Rc::new(Listing::new(batches, &returned, &store.unlisted()))
    });
    let count = computed(move || listing.with(|l| l.rows.len()));
    let focus = RowFocus::new();
    when(
        move || count.get() > 0,
        move || {
            list(count, move |at| row(store, listing, focus, at))
                .key_at(move |at| listing.with(|l| hash(&l.key(at))))
                .estimated_item_size(px(59.0))
                .content_padding_top(px(26.0))
                .content_padding_bottom(px(32.0))
                .label("Files in the trash folder")
                .flex_1()
        },
    )
    .otherwise(|| {
        view()
            .flex_1()
            .items_center()
            .justify_center()
            .gap(px(10.0))
            .p(px(24.0))
            .child(
                view()
                    .text_color(muted)
                    .mb(px(6.0))
                    .child(icon(IconName::Trash, 34.0)),
            )
            .child(text("The trash folder is empty").type_heading())
            .child(
                text("Copies you move land here, and you can put every one of them back.")
                    .text_color(muted)
                    .text_center(),
            )
    })
}

fn hash(value: &impl std::hash::Hash) -> u64 {
    use std::hash::{DefaultHasher, Hasher};
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

/// A row of any kind. Rows are used again for others as the list scrolls, so
/// each reads what it shows by its place.
fn row(
    store: Store,
    listing: Memo<Rc<Listing>>,
    focus: RowFocus,
    at: Position,
) -> impl IntoElement {
    let row = computed(move || listing.with(|l| l.row(at.index()).cloned()));
    let kind = computed(move || row.with(|row| row.as_ref().map(std::mem::discriminant)));
    let corners = computed(move || listing.with(|l| l.corners(at.index())));
    view()
        .items_center()
        .px(px(24.0))
        .child(
            view()
                .w_full()
                .max_w(px(TABLE_WIDTH))
                .child(dynamic(move || {
                    // Another file is the same row with other words in it.
                    kind.get();
                    Some(match untracked(|| row.get())? {
                        Row::Heading { .. } => heading(store, listing, row).into_element(),
                        Row::Note { .. } | Row::Unlisted { .. } => {
                            note(store, listing, row, corners).into_element()
                        }
                        Row::Columns { .. } => columns().into_element(),
                        Row::File { .. } => {
                            file(store, listing, row, corners, focus, at).into_element()
                        }
                        Row::AllBack { .. } => text("Everything is back where it came from.")
                            .type_subheading()
                            .font_weight(FontWeight::NORMAL)
                            .my(px(40.0))
                            .into_element(),
                    })
                })),
        )
}

fn section_of(row: Memo<Option<Row>>) -> impl Fn() -> Option<usize> + Copy + 'static {
    move || {
        Some(match row.get()? {
            Row::Unlisted { .. } => return None,
            Row::Heading { section }
            | Row::Note { section, .. }
            | Row::Columns { section }
            | Row::File { section, .. }
            | Row::AllBack { section } => section,
        })
    }
}

/// `Moved today at 14:20`, what came back, and with several clean-ups the
/// buttons for this one.
fn heading(store: Store, listing: Memo<Rc<Listing>>, row: Memo<Option<Row>>) -> impl IntoElement {
    let section = section_of(row);
    let when_moved = move || {
        let when_ms = section().map_or(0, |s| listing.with(|l| l.when_ms(s)));
        let twelve = matches!(
            locale_settings().hour_cycle,
            HourCycle::H11 | HourCycle::H12
        );
        let now = format::local(nsh_core::time::unix_ms() as i64);
        let moment = format::moment(format::local(when_ms), now, twelve);
        format!("Moved {moment}")
    };
    let of = move |read: fn(&Listing, usize) -> String| {
        move || {
            SharedString::from(section().map_or(String::new(), |s| listing.with(|l| read(l, s))))
        }
    };
    let count = computed(move || {
        listing.with(|l| {
            let entries = section().and_then(|s| Some(&l.batch(s)?.entries));
            let left = entries.into_iter().flatten();
            left.filter(|e| e.state == EntryState::InTrash).count()
        })
    });
    let batch =
        move || untracked(section).and_then(|s| listing.with_untracked(|l| l.batch(s).cloned()));
    view()
        .flex_row()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_x(px(20.0))
        .gap_y(px(6.0))
        .pb(px(14.0))
        // The first one has the page's own room above it.
        .style_with(move |s| {
            let first = section() == Some(0);
            let alone = listing.with(|l| l.unlisted.is_empty());
            s.pt(px(match (first, alone) {
                (true, true) => 0.0,
                (true, false) => 20.0,
                _ => 34.0,
            }))
        })
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .items_baseline()
                .gap_x(px(10.0))
                .flex_shrink(1.0)
                .min_w(px(0.0))
                .child(
                    text(when_moved)
                        .type_heading()
                        .role(AccessibilityRole::Header)
                        .accessibility_level(2),
                )
                .child(text_if_any(of(Listing::from), |from| {
                    from.text_color(muted)
                })),
        )
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(12.0))
                .child(
                    view()
                        .accessibility_live_region(|| LiveRegion::Polite)
                        .child(text_if_any(of(Listing::message), |t| t.text_color(muted))),
                )
                .child(when(
                    move || count.get() > 0 && listing.with(|l| l.has_many()),
                    move || {
                        [
                            button()
                                .label(format::SHOW)
                                .size(ButtonSize::Small)
                                .on_press(move || {
                                    if let Some(folder) = batch().as_ref().and_then(trash_folder) {
                                        store.open(folder);
                                    }
                                }),
                            button()
                                .label(move || {
                                    format!("Restore {}", format::plural(count.get(), "file"))
                                })
                                .size(ButtonSize::Small)
                                .disabled(busy(store))
                                .on_press(move || {
                                    if let Some(batch) = batch() {
                                        store.restore_batch(&batch);
                                    }
                                }),
                        ]
                    },
                )),
        )
}

/// Files are on their way. One file is there before a button could gray out.
fn busy(store: Store) -> impl Fn() -> bool + Copy + 'static {
    move || store.moving().is_some() || store.restoring().is_some_and(|work| work.total > 1)
}

/// The rounded corners of a card made of rows.
fn card(corners: Memo<Corners>) -> View {
    view().bg(panel).style_with(move |s| {
        let Corners { top, bottom } = corners.get();
        let s = if top { s.rounded_t(radius_card) } else { s };
        if bottom { s.rounded_b(radius_card) } else { s }
    })
}

/// Something that did not go as the user would expect.
fn note(
    store: Store,
    listing: Memo<Rc<Listing>>,
    row: Memo<Option<Row>>,
    corners: Memo<Corners>,
) -> impl IntoElement {
    let note = computed(move || match row.get()? {
        Row::Note { section, note } => listing.with(|l| l.note(section, note).cloned()),
        Row::Unlisted { note } => listing.with(|l| l.unlisted.get(note).cloned()),
        _ => None,
    });
    let show = computed(move || note.with(|note| note.as_ref()?.show.clone()));
    let forget = computed(move || note.with(|note| note.as_ref()?.forget.clone()));
    view()
        // A gap between the notes and the table.
        .style_with(move |s| s.pb(px(if corners.get().bottom { 14.0 } else { 0.0 })))
        .child(
            card(corners)
                .flex_row()
                .items_center()
                .gap(px(12.0))
                .min_h(px(50.0))
                .px(px(16.0))
                .py(px(9.0))
                .style_with(move |s| {
                    if corners.get().top {
                        s
                    } else {
                        s.border_t_1().border_color(line)
                    }
                })
                .child(icon(IconName::Warning, 18.0))
                .child(
                    text(move || {
                        let said = note.with(|n| n.as_ref().map(|n| n.text.clone()));
                        or_blank(said.unwrap_or_default().into())
                    })
                    .flex_1(),
                )
                .child(when(
                    move || show.with(Option::is_some),
                    move || {
                        button()
                            .label(format::SHOW)
                            .size(ButtonSize::Small)
                            .on_press(move || {
                                if let Some(path) = show.get_untracked() {
                                    store.reveal(path);
                                }
                            })
                    },
                ))
                .child(when(
                    move || forget.with(Option::is_some),
                    move || {
                        button()
                            .label("Forget…")
                            .size(ButtonSize::Small)
                            .accessibility_label(move || {
                                let Away { folder, files } = forget.get()?;
                                let files = format::plural(files, "moved file");
                                Some(format!("Forget {files} of {}", format::path(&folder)).into())
                            })
                            .disabled(busy(store))
                            .on_press(move || {
                                if let Some(away) = forget.get_untracked() {
                                    store.forget_away(away);
                                }
                            })
                    },
                )),
        )
}

/// A cell of column `at`.
fn cell(at: usize) -> View {
    let large = || font_scale() > 1.25;
    view()
        .flex_grow(move || if large() { LARGE_COLUMNS } else { COLUMNS }[at])
        .flex_shrink(1.0)
        .basis(px(0.0))
        .min_w(px(0.0))
        .px(move || px(if large() { 10.0 } else { 16.0 }))
        .when(at >= 3, |cell| cell.items_end())
}

fn columns() -> impl IntoElement {
    let names = ["File", "Came from", "Kept instead", "Size", "Put back"];
    view()
        .flex_row()
        .items_center()
        .py(px(12.0))
        .bg(panel)
        .rounded_t(radius_card)
        .type_small()
        .medium()
        .text_color(muted)
        .role(AccessibilityRole::Row)
        .children(names.into_iter().enumerate().map(|(at, name)| {
            cell(at)
                .role(AccessibilityRole::ColumnHeader)
                .child(text(name).number_of_lines(1u32))
        }))
}

/// The folder a file was in. Where its path is too long, what is before the
/// folder's own name gives way: the folders of a backup all begin alike.
fn came_from(file: Memo<Option<File>>) -> View {
    let part = move |part: fn(&(String, String)) -> &String| {
        computed(move || {
            let file = file.get()?;
            Some(SharedString::from(part(&file.from_parts).clone()))
        })
    };
    let (outer, own) = (part(|p| &p.0), part(|p| &p.1));
    let whole = move || {
        let folder = file.with(|f| Some(format::path(f.as_ref()?.entry.original.parent()?)));
        or_blank(folder.unwrap_or_default().into())
    };
    cell(1).child(
        view()
            .flex_row()
            .tooltip(hint(whole))
            .child(when(
                move || outer.with(|o| o.as_ref().is_some_and(|o| !o.is_empty())),
                move || {
                    text(move || or_blank(outer.get().unwrap_or_default()))
                        .flex_shrink(1000.0)
                        .min_w(px(0.0))
                        .truncate()
                },
            ))
            .child(
                text(move || or_blank(own.get().unwrap_or_default()))
                    .flex_shrink(1.0)
                    .min_w(px(0.0))
                    .number_of_lines(1u32)
                    .text_overflow(nsh_core::EllipsizeMode::Middle),
            ),
    )
}

fn file(
    store: Store,
    listing: Memo<Rc<Listing>>,
    row: Memo<Option<Row>>,
    corners: Memo<Corners>,
    focus: RowFocus,
    at: Position,
) -> impl IntoElement {
    let restore = element_ref();
    let heir = move |gone| listing.with(|l| l.file_near(gone));
    let leave = focus.row(restore, move || at.index(), heir);
    let file = computed(move || match row.get()? {
        Row::File { section, entry, .. } => listing.with(|l| l.file(section, entry)),
        _ => None,
    });
    let read = move |read: fn(&File) -> String| {
        move || {
            or_blank(
                file.with(|f| f.as_ref().map(read).unwrap_or_default())
                    .into(),
            )
        }
    };
    let trashed = computed(move || file.with(|f| f.as_ref().map(|f| f.entry.trashed.clone())));
    let preview = move || match trashed.get() {
        Some(path) => store.preview_of(&path, 400),
        None => Default::default(),
    };
    let why = computed(move || file.with(|file| file.as_ref()?.why.clone()));
    card(corners)
        .flex_row()
        .items_center()
        .min_h(px(59.0))
        .py(px(9.0))
        .border_t_1()
        .border_color(line)
        .tabular_nums()
        .role(AccessibilityRole::Row)
        .child(
            cell(0)
                .flex_row()
                .items_center()
                .gap(px(14.0))
                .child(
                    thumb()
                        .src(move || preview().src())
                        .failed(move || preview().failed())
                        .w(px(60.0))
                        .h(px(40.0))
                        .flex_none(),
                )
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .child(
                            text(read(|f| f.name.clone()))
                                .semibold()
                                .number_of_lines(1u32)
                                .text_overflow(nsh_core::EllipsizeMode::Middle)
                                .tooltip(hint(read(|f| format::path(&f.entry.original)))),
                        )
                        .child(when(
                            move || why.with(Option::is_some),
                            move || {
                                view()
                                    .flex_row()
                                    .items_start()
                                    .gap(px(6.0))
                                    .child(icon(IconName::Warning, 14.0))
                                    .child(
                                        text(move || or_blank(why.get().unwrap_or_default()))
                                            .type_small()
                                            .flex_1(),
                                    )
                            },
                        )),
                ),
        )
        .child(came_from(file))
        .child(
            cell(2).child(
                text(read(|f| f.kept.clone()))
                    .number_of_lines(1u32)
                    .text_overflow(nsh_core::EllipsizeMode::Middle),
            ),
        )
        .child(cell(3).child(text(read(|f| format::bytes(f.entry.size))).whitespace_nowrap()))
        .child(
            cell(4).child(
                button()
                    .label("Restore")
                    .size(ButtonSize::Small)
                    .accessibility_label(move || {
                        file.with(|file| {
                            let file = file.as_ref()?;
                            Some(format!("Restore {} to {}", file.name, file.from).into())
                        })
                    })
                    .disabled(busy(store))
                    .element_ref(&restore)
                    .on_press(move || {
                        if let Some(file) = file.get_untracked() {
                            leave();
                            store.restore_file(&file.batch, &file.entry);
                        }
                    }),
            ),
        )
}
