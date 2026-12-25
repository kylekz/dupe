//! The filters, and the groups under them as black strips of frames.

use std::{rc::Rc, time::Duration};

use dupe_core::{
    FileId, GroupId, MatchLevel, MediaKind, ScanReport, SkipReason, rules::DecidedBy,
    trash::Trouble,
};
use nsh_core::{
    EllipsizeMode,
    element::desktop::{MenuItem, popup_menu_at},
    prelude::*,
    time::Instant,
};

use super::{
    super::{
        NO_FFMPEG, match_kind,
        scanning::{LeftOut, left_out_dialog, left_out_line},
    },
    folders::folder_label,
    rules::rule_name,
    sheet::{FRAME_GAP, Piece, Row, STRIP_GAP, STRIP_PADDING, Sheet},
};
use crate::{
    format,
    store::{Fate, Filter, GroupState, Page, Store, filter_counts},
    ui::*,
};

/// The side of the previews in the frames, in pixels.
const PREVIEW: u32 = 400;
/// The page's edges beside the strips.
const LEFT: f32 = 24.0;
const RIGHT: f32 = 20.0;

/// What the strips share.
#[derive(Clone, Copy)]
struct Shared {
    store: Store,
    sheet: Memo<Sheet>,
    /// When the plan last changed: a ring that comes with it draws itself,
    /// one that scrolls into view is there already.
    planned: Memo<Instant>,
    /// Groups picked under "Needs your pick". They stay on screen until
    /// another filter is chosen: if a strip left as it was pressed, the
    /// second press of a double click would land on the next group.
    picked: Signal<Vec<GroupId>>,
}

impl Shared {
    fn pick(self, group: GroupId, files: Vec<FileId>) {
        if self.store.filter_untracked() == Filter::NeedsPick {
            self.picked.update(|picked| {
                if !picked.contains(&group) {
                    picked.push(group);
                }
            });
        }
        self.store.pick(group, files);
    }
}

/// The filters and the strips, in a page less `panel` wide than the window.
pub fn strips(store: Store, panel: Memo<f32>) -> impl IntoElement {
    let shared = Shared {
        store,
        sheet: computed(move || {
            Sheet::new(
                (window().width.0 - panel.get() - LEFT - RIGHT).max(0.0),
                font_scale(),
            )
        }),
        planned: computed(move || {
            store.plan(|_| ());
            Instant::now()
        }),
        picked: signal(Vec::new()),
    };
    let shown = computed(move || {
        let filter = store.filter();
        let mut groups = store.groups(filter);
        if filter == Filter::NeedsPick {
            shared.picked.with(|picked| groups.extend(picked));
            groups.sort_unstable();
            groups.dedup();
        }
        Rc::new(groups)
    });
    let rows = computed(move || {
        let sheet = shared.sheet.get();
        let files = |r: &ScanReport| {
            let files = |id: &GroupId| r.groups.get(*id).map(|g| (*id, g.files.len()));
            shown.with(|shown| sheet.rows(shown.iter().filter_map(files)))
        };
        Rc::new(store.report(files).unwrap_or_default())
    });
    let sheets = element_ref();
    let skipped = signal(None::<LeftOut>);
    // Another scan's groups start at the top.
    effect(move || {
        store.report(|_| ());
        sheets.scroll_to_offset(px(0.0), false);
    });
    let choose = move |filter: Filter| {
        batch(|| {
            shared.picked.set(Vec::new());
            store.set_filter(filter);
        });
        sheets.scroll_to_offset(px(0.0), false);
    };
    // In a low window or with large text the filters scroll with the strips,
    // or little would be left to see them in.
    let low = computed(|| window().height.0 < 700.0 * font_scale());
    let empty = move || rows.with(|r| r.is_empty());
    view()
        .flex_1()
        .min_h(px(0.0))
        .child(when(
            move || !low.get() || empty(),
            move || filters(store, choose),
        ))
        .child(
            when(empty, move || nothing_here(store, choose)).otherwise(move || {
                list(
                    move || rows.with(|r| r.len()),
                    move |at| {
                        let row = computed(move || rows.with(|r| r.get(at.index()).cloned()));
                        row_of_strips(shared, row)
                    },
                )
                .key_at(move |i| rows.with(|r| r.get(i).map(|row| (row[0].group, row[0].from))))
                .estimated_item_size(move || {
                    px(shared.sheet.get().frame.1 + 60.0 + 58.0 * font_scale())
                })
                // The outline of a group that needs a pick reaches 5 past its strip.
                .content_padding_top(px(6.0))
                .content_padding_bottom(px(8.0))
                .header(
                    view()
                        .child(when(low, move || filters(store, choose)))
                        .child(notes(store, skipped)),
                )
                .flex_1()
                .element_ref(&sheets)
            }),
        )
        .child(left_out_dialog(store, skipped))
}

/// "All 8", "Needs your pick 1" and so on.
fn filters(store: Store, choose: impl Fn(Filter) + Copy + 'static) -> impl IntoElement {
    let counts = filter_counts(store);
    let count = move |filter| counts.with(|c| c.get(&filter).copied().unwrap_or(0));
    let one = move |filter: Filter| {
        segment()
            .label(filter.label())
            .count(move || Some(count(filter) as u32))
            .selected(move || store.filter() == filter)
            .on_select(move || choose(filter))
    };
    segments("Show")
        .flex_none()
        .pt(px(14.0))
        .px(px(LEFT))
        .pb(px(10.0))
        .children(Filter::ALL.map(one))
        .children(Filter::SOMETIMES.map(|filter| {
            when(
                move || count(filter) > 0 || store.filter() == filter,
                move || one(filter),
            )
        }))
}

/// The filter lets nothing through.
fn nothing_here(store: Store, choose: impl Fn(Filter) + Copy + 'static) -> impl IntoElement {
    let words = computed(move || match store.filter() {
        Filter::All => ("No duplicates found", ""),
        Filter::NeedsPick => (
            "Nothing needs your pick",
            "The rules or you have decided every group.",
        ),
        Filter::Identical => (
            "No identical files",
            "The copies found differ in size, format or quality.",
        ),
        Filter::Resaved => (
            "Nothing resized or re-saved",
            "The copies found are all identical files.",
        ),
        Filter::Videos => ("No videos", "Every group found is of pictures."),
        Filter::Similar => ("No similar shots", "Every group found is of copies."),
        Filter::NotMoved => ("Everything moved", "No file was left behind."),
    });
    view()
        .flex_1()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .p(px(24.0))
        .child(
            text(move || words.get().0)
                .type_heading()
                .role(AccessibilityRole::Header)
                .text_center(),
        )
        .child(
            text(move || or_blank(words.get().1.into()))
                .text_color(muted)
                .text_center(),
        )
        .child(
            button()
                .label("Show all groups")
                .mt(px(10.0))
                .on_press(move || choose(Filter::All)),
        )
}

/// What the scan left out, above the strips.
fn notes(store: Store, skipped: Signal<Option<LeftOut>>) -> impl IntoElement {
    let line = computed(move || {
        let line = store.report(|r| {
            let cloud = r
                .skipped
                .iter()
                .filter(|s| s.reason == SkipReason::CloudOnly);
            let line = match r.skipped.len() {
                0 => String::new(),
                all => left_out_line(all, cloud.count()) + ".",
            };
            match (r.videos_need_ffmpeg, line.is_empty()) {
                (false, _) => line,
                (true, true) => NO_FFMPEG.to_owned(),
                (true, false) => format!("{line} {NO_FFMPEG}"),
            }
        });
        line.unwrap_or_default()
    });
    let any = move || store.report(|r| !r.skipped.is_empty()).unwrap_or(false);
    when(
        move || line.with(|l| !l.is_empty()),
        move || {
            view()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap_x(px(10.0))
                .gap_y(px(4.0))
                .pl(px(LEFT))
                .pr(px(RIGHT))
                .pb(px(STRIP_GAP))
                .child(
                    text(move || or_blank(line.get().into()))
                        .type_small()
                        .text_color(muted)
                        .flex_shrink(1.0),
                )
                .child(when(any, move || {
                    button()
                        .label("Show")
                        .accessibility_label("Show the skipped files")
                        .size(ButtonSize::XSmall)
                        .on_press(move || {
                            let files =
                                untracked(|| store.report(|r| LeftOut::of(&r.root, &r.skipped)));
                            skipped.set(files);
                        })
                }))
        },
    )
}

/// A row of the list: strips side by side, as tall as the tallest.
fn row_of_strips(shared: Shared, row: Memo<Option<Row>>) -> impl IntoElement {
    let pieces = move || row.with(|r| r.as_ref().map_or(0, |r| r.len()));
    let ends = move || row.with(|r| r.as_ref().is_none_or(|r| r.iter().all(|p| p.last)));
    view()
        .flex_row()
        .gap(px(STRIP_GAP))
        .pl(px(LEFT))
        .pr(px(RIGHT))
        .pb(move || px(if ends() { STRIP_GAP } else { 0.0 }))
        // By place in the row: a row given other groups keeps its frames.
        .child(each(
            move || (0..pieces()).collect::<Vec<_>>(),
            |at| *at,
            move |at, _| {
                let at = at.get_untracked();
                let piece =
                    computed(move || row.with(|r| r.as_ref().and_then(|r| r.get(at).copied())));
                strip(shared, piece)
            },
        ))
}

/// A group on its strip, or one line of its frames when it has too many.
fn strip(shared: Shared, piece: Memo<Option<Piece>>) -> impl IntoElement {
    let store = shared.store;
    let group = computed(move || piece.get().map(|p| p.group));
    let state = computed(move || group.get().and_then(|g| store.group(g)));
    // Until there is a plan, nothing is known to tie.
    let planned = computed(move || {
        group
            .get()
            .is_some_and(|g| store.plan(|p| p.plan.outcomes.len() > g))
    });
    let open = computed(move || {
        planned.get() && state.with(|s| s.as_ref().is_some_and(|s| s.by.is_none()))
    });
    let first = computed(move || piece.get().is_none_or(|p| p.first));
    let last = computed(move || piece.get().is_none_or(|p| p.last));
    let frames = move || piece.get().map_or(0, |p| p.frames);
    let title = computed(move || title(store, group.get()?));
    let head = computed(move || {
        let state = state.get()?;
        Some(headline(store, group.get()?, &state, planned.get()))
    });
    view()
        .relative()
        .w(move || {
            px(shared
                .sheet
                .get()
                .width(piece.get().map_or(1, |p| p.columns)))
        })
        .flex_none()
        .px(px(STRIP_PADDING))
        .bg(strip_color)
        .text_color(on_strip)
        .style_with(move |s| {
            let s = if first.get() {
                s.pt(px(8.0)).rounded_t(radius_strip)
            } else {
                s.pt(px(0.0)).rounded_t(px(0.0))
            };
            if last.get() {
                s.pb(px(14.0)).rounded_b(radius_strip)
            } else {
                s.pb(px(FRAME_GAP)).rounded_b(px(0.0))
            }
        })
        .child(when(first, move || {
            strip_header(shared, group, state, head)
        }))
        .child(
            frame_group(move || {
                let head = head.get().unwrap_or_default();
                let title = title.get().unwrap_or_default();
                format!("{title}. {} {}", head.0, head.1)
            })
            .gap(px(FRAME_GAP))
            .child(each(
                move || (0..frames()).collect::<Vec<_>>(),
                |at| *at,
                move |at, _| {
                    let at = at.get_untracked();
                    let file = computed(move || {
                        let from = piece.get()?.from;
                        state.with(|s| s.as_ref()?.files.get(from + at).cloned())
                    });
                    frame(shared, group, state, file)
                },
            )),
        )
        .child(when(open, move || {
            view()
                .absolute()
                .left(px(-5.0))
                .right(px(-5.0))
                .pointer_events(PointerEvents::None)
                .border_color(ink)
                .border_l(px(2.0))
                .border_r(px(2.0))
                .style_with(move |s| {
                    let s = if first.get() {
                        s.top(px(-5.0)).border_t(px(2.0)).rounded_t(px(10.0))
                    } else {
                        s.top(px(0.0)).border_t(px(0.0)).rounded_t(px(0.0))
                    };
                    if last.get() {
                        s.bottom(px(-5.0)).border_b(px(2.0)).rounded_b(px(10.0))
                    } else {
                        s.bottom(px(0.0)).border_b(px(0.0)).rounded_b(px(0.0))
                    }
                })
        }))
}

/// The strip's color, by a name that does not hide [`strip()`].
fn strip_color() -> AdaptiveColor {
    crate::ui::strip()
}

/// The group's name: its first file's.
fn title(store: Store, group: GroupId) -> Option<String> {
    let first = store.report(|r| r.groups.get(group)?.files.first().copied())??;
    store.file(first, |f| f.name())
}

/// What decided a group, and what kind of match it is.
fn headline(store: Store, group: GroupId, state: &GroupState, planned: bool) -> (String, String) {
    let about = store.report(|r| {
        let group = r.groups.get(group)?;
        Some((group.level, r.files.get(*group.files.first()?)?.kind()))
    });
    let (level, kind) = about
        .flatten()
        .unwrap_or((MatchLevel::Resaved, MediaKind::Photo));
    let what = match_kind(level, kind, state.files.len());
    match state.by {
        Some(DecidedBy::You) => ("Your pick.".into(), what),
        Some(DecidedBy::Rule(rule)) => (format!("{}.", rule_name(rule)), what),
        None if !planned => (String::new(), what),
        None => {
            let why = if level == MatchLevel::Similar {
                "Rules skip similar shots".into()
            } else if store.setting(|s| s.rules.order.is_empty()) {
                "No rule is in use".into()
            } else {
                "Every rule ties".into()
            };
            ("Pick one to keep.".into(), why)
        }
    }
}

fn strip_header(
    shared: Shared,
    group: Memo<Option<GroupId>>,
    state: Memo<Option<GroupState>>,
    head: Memo<Option<(String, String)>>,
) -> impl IntoElement {
    let store = shared.store;
    let picked = move || {
        state.with(|s| {
            s.as_ref()
                .is_some_and(|s| s.by == Some(DecidedBy::You) && !s.settled)
        }) && store.moving().is_none()
    };
    let similar = move || {
        let level = |g: GroupId| store.report(|r| r.groups.get(g).map(|g| g.level)).flatten();
        group.get().and_then(level) == Some(MatchLevel::Similar)
    };
    let part = move |which: fn(&(String, String)) -> &String| {
        head.with(|h| h.as_ref().map(|h| which(h).clone()).unwrap_or_default())
    };
    let name = move || {
        let name = group.get().and_then(|g| title(store, g));
        name.unwrap_or_default()
    };
    // Back from the comparison the keyboard goes on where it was, or at the
    // group that was compared last.
    let compare = element_ref();
    let compared = stored(None::<GroupId>);
    effect(move || match store.page() {
        Page::Compare(group) => {
            compared.replace(Some(group));
        }
        page => {
            let last = compared.replace(None);
            if page == Page::Review && last.is_some() && last == group.get_untracked() {
                compare.focus();
            }
        }
    });
    view()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .min_h(px(28.0))
        .mb(px(8.0))
        .type_small()
        .child(
            text(move || {
                let reason = part(|h| &h.0);
                if reason.is_empty() {
                    reason
                } else {
                    reason + " "
                }
            })
            .semibold()
            .flex_1()
            .min_w(px(0.0))
            .child(
                text(move || or_blank(part(|h| &h.1).into()))
                    .font_weight(FontWeight::NORMAL)
                    .text_color(strip_muted),
            ),
        )
        .child(
            view()
                .flex_row()
                .flex_none()
                .gap(px(4.0))
                .child(when(picked, move || {
                    button()
                        .label(move || if similar() { "Undo pick" } else { "Use rules" })
                        .accessibility_label(move || {
                            Some(if similar() {
                                format!("Undo your pick for {}", name()).into()
                            } else {
                                format!("Use the rules for {}", name()).into()
                            })
                        })
                        .variant(ButtonVariant::StripGhost)
                        .on_press(move || {
                            if let Some(group) = group.get_untracked() {
                                store.unpick(group);
                            }
                        })
                }))
                .child(
                    button()
                        .label("Compare")
                        .accessibility_label(move || {
                            Some(format!("Compare the copies of {}", name()).into())
                        })
                        .variant(ButtonVariant::Strip)
                        .element_ref(&compare)
                        .on_press(move || {
                            if let Some(group) = group.get_untracked() {
                                store.go(Page::Compare(group));
                            }
                        }),
                ),
        )
}

/// One copy: its picture, what happens to it, and what it is.
fn frame(
    shared: Shared,
    group: Memo<Option<GroupId>>,
    state: Memo<Option<GroupState>>,
    file: Memo<Option<(FileId, Fate)>>,
) -> impl IntoElement {
    let store = shared.store;
    let id = computed(move || file.with(|f| f.as_ref().map(|f| f.0)));
    let kept = computed(move || file.with(|f| matches!(f, Some((_, Fate::Keep { .. })))));
    let to_trash = computed(move || file.with(|f| matches!(f, Some((_, Fate::Trash)))));
    let gone = computed(move || file.with(|f| matches!(f, Some((_, Fate::Gone)))));
    let settled = computed(move || state.with(|s| s.as_ref().is_some_and(|s| s.settled)));
    let becomes = computed(move || {
        file.with(|f| match f {
            Some((_, Fate::Keep { rename })) => rename.clone(),
            _ => None,
        })
    });
    // Why the last move left it, or its old name, as it was.
    let trouble = computed(move || {
        let why = store.stayed(id.get()?)?;
        if to_trash.get() {
            let again = match why {
                Trouble::Changed => " Scan again to include it.",
                _ => "",
            };
            Some(format!("Not moved. {why}{again}"))
        } else if kept.get() {
            Some(format!("Kept its old name. {why}"))
        } else {
            None
        }
    });
    let stuck = computed(move || to_trash.get() && trouble.with(Option::is_some));
    let name = computed(move || {
        let path = id.get().and_then(|f| store.path_of(f));
        path.as_deref().map(format::name).unwrap_or_default()
    });
    let about = computed(move || {
        let about = id.get().and_then(|f| {
            store.file(f, |f| {
                let size = format::bytes(f.size);
                let spec = match (f.info.width, f.info.height) {
                    (Some(w), Some(h)) => format!("{}, {size}", format::dimensions(w, h)),
                    _ => size,
                };
                About {
                    spec,
                    folder: folder_label(store, f.folder()),
                    length: f.info.duration_ms.map(format::duration),
                    video: f.kind() == MediaKind::Video,
                    format: f.format.label(),
                }
            })
        });
        about.unwrap_or_default()
    });
    let label = move || {
        let (name, about) = (name.get(), about.get());
        let mut label = match (kept.get(), gone.get()) {
            (true, _) => format!("Keeping {name}"),
            (_, true) => name,
            _ => format!("Keep {name}"),
        };
        if !about.folder.is_empty() {
            label += &format!(" from {}", about.folder);
        }
        if gone.get() {
            label += ", in the trash folder";
        }
        label += &format!(", {}", about.spec);
        if let Some(length) = about.length {
            label += &format!(", {length} long");
        }
        if let Some(new) = becomes.get() {
            label += &format!(". Becomes {new}");
        }
        if let Some(trouble) = trouble.get() {
            label += &format!(". {trouble}");
        }
        Some(label.into())
    };
    let preview = move || {
        id.get()
            .map(|f| store.preview(f, PREVIEW))
            .unwrap_or_default()
    };
    let corner = |badge: View| badge.absolute().left(px(7.0)).bottom(px(8.0));
    let picture = view()
        .relative()
        .w_full()
        .h(move || px(shared.sheet.get().frame.1))
        .child(
            when(gone, || {
                view()
                    .size_full()
                    .items_center()
                    .justify_center()
                    .border_1()
                    .border_dashed()
                    .border_color(strip_line)
                    .rounded(radius_picture)
                    .child(text("In trash folder").type_small().text_color(strip_muted))
            })
            .otherwise(move || {
                thumb()
                    .src(move || preview().src())
                    .failed(move || preview().failed())
                    .fallback(move || Some(SharedString::from(about.with(|a| a.format))))
                    .video(move || about.with(|a| a.video))
                    .dimmed(to_trash)
                    .size_full()
            }),
        )
        .child(when(kept, move || {
            let still = shared.planned.get_untracked().elapsed() > Duration::from_millis(400);
            keep_ring().still(still)
        }))
        .child(when(
            move || !gone.get() && about.with(|a| a.length.is_some()),
            move || {
                badge(BadgeKind::Time, move || {
                    about.with(|a| a.length.clone().unwrap_or_default())
                })
                .absolute()
                .right(px(6.0))
                .top(px(6.0))
            },
        ))
        .child(when(kept, move || corner(badge(BadgeKind::Keep, "Keep"))))
        .child(when(to_trash, move || {
            corner(badge(BadgeKind::Trash, move || {
                if stuck.get() { "Not moved" } else { "Trash" }
            }))
        }));
    frame_toggle()
        .pressed(kept)
        .disabled(settled)
        .accessibility_label(label)
        .w(move || px(shared.sheet.get().frame.0))
        .flex_none()
        .gap(px(9.0))
        .on_change(move |_: &bool| {
            if let (Some(group), Some(file)) = (group.get_untracked(), id.get_untracked()) {
                shared.pick(group, vec![file]);
            }
        })
        .on_context_menu(move |e: &ContextMenuEvent| {
            if let (Some(group), Some(file), Some(state)) = (
                group.get_untracked(),
                id.get_untracked(),
                state.get_untracked(),
            ) {
                drop(popup_menu_at(
                    frame_menu(shared, group, file, &state),
                    e.page_position,
                ));
            }
        })
        .child(picture)
        .child(
            view()
                .gap(px(1.0))
                .type_caption()
                .text_color(strip_muted)
                .child(
                    text(move || or_blank(name.get().into()))
                        .text_size(px(13.0))
                        .semibold()
                        .text_color(on_strip)
                        .number_of_lines(3)
                        .text_overflow(EllipsizeMode::Middle),
                )
                .child(when(
                    move || becomes.with(Option::is_some),
                    move || {
                        text(move || format!("Becomes {}", becomes.get().unwrap_or_default()))
                            .text_color(keep)
                    },
                ))
                .child(text(move || {
                    or_blank(about.with(|a| a.spec.clone()).into())
                }))
                .child(
                    text(move || or_blank(about.with(|a| a.folder.clone()).into()))
                        .number_of_lines(3)
                        .text_overflow(EllipsizeMode::Middle),
                )
                .child(when(
                    move || trouble.with(Option::is_some),
                    move || {
                        view()
                            .flex_row()
                            .gap(px(5.0))
                            .mt(px(3.0))
                            .text_color(strip_danger)
                            .child(icon(IconName::Warning, 14.0))
                            .child(
                                text(move || or_blank(trouble.get().unwrap_or_default().into()))
                                    .medium()
                                    .flex_1()
                                    .min_w(px(0.0)),
                            )
                    },
                )),
        )
}

/// The menu of a frame: also the way to keep more than one, as of similar shots.
fn frame_menu(shared: Shared, group: GroupId, file: FileId, state: &GroupState) -> Vec<MenuItem> {
    let store = shared.store;
    let kept: Vec<FileId> = state
        .files
        .iter()
        .filter(|(_, fate)| matches!(fate, Fate::Keep { .. }))
        .map(|(file, _)| *file)
        .collect();
    let pick = move |label: &str, files: Vec<FileId>| {
        MenuItem::new(label).on_select(move || shared.pick(group, files.clone()))
    };
    let mut items = vec![pick("Keep only this copy", vec![file])];
    if kept.contains(&file) {
        if kept.len() > 1 {
            let others = kept.into_iter().filter(|f| *f != file).collect();
            items.push(pick("Don’t keep this copy", others));
        }
    } else if !kept.is_empty() {
        let all = kept.into_iter().chain([file]).collect();
        items.push(pick("Keep this copy too", all));
    }
    items.push(MenuItem::separator());
    items.push(MenuItem::new("Compare copies").on_select(move || store.go(Page::Compare(group))));
    items.push(MenuItem::new(format::SHOW).on_select(move || {
        if let Some(path) = untracked(|| store.path_of(file)) {
            store.reveal(path);
        }
    }));
    items
}

/// What a frame says of its file.
#[derive(Debug, Clone, Default, PartialEq)]
struct About {
    spec: String,
    folder: String,
    length: Option<String>,
    video: bool,
    format: &'static str,
}
