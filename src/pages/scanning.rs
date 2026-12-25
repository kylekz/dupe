use std::{path::PathBuf, time::Duration};

use dupe_core::{
    Format, MatchLevel, MediaKind, ScanReport,
    session::{GroupPreview, Stage},
};
use nsh_core::{
    EllipsizeMode,
    element::{LayoutCurve, LayoutTransition},
    prelude::*,
    time::Instant,
};

use super::{
    NO_FFMPEG, back_keys,
    left_out::{LeftOut, left_out_dialog, left_out_line},
    start::drop_box,
};
use crate::{
    format,
    store::{Page, Preview, STAGES, Store, store},
    ui::*,
};

/// A running scan, and what is said when it found nothing.
#[component]
pub fn Scanning() -> impl IntoElement {
    let store = store();
    let skipped = signal(None::<LeftOut>);
    let nothing = computed(move || store.found_nothing(|_| ()).is_some());
    back_keys(store, move || {
        nothing.get() && skipped.with(Option::is_none)
    });
    page(
        header_bar().child(wordmark()).child(
            text(move || store.folder_label())
                .semibold()
                .flex_1()
                .truncate()
                .text_overflow(EllipsizeMode::Middle),
        ),
        view()
            .flex_1()
            .child(
                scroll().flex_1().child(
                    view()
                        .items_center()
                        .px(px(24.0))
                        .pt(px(52.0))
                        .pb(px(40.0))
                        .child(
                            when(nothing, move || found_nothing(store, skipped))
                                .otherwise(move || running(store, skipped)),
                        ),
                ),
            )
            .child(left_out_dialog(store, skipped)),
        Some(
            footer_bar()
                .justify_end()
                .child(
                    text(move || {
                        if nothing.get() {
                            "Nothing was moved or changed."
                        } else {
                            "The review opens by itself when the scan ends. Nothing moves until you say so."
                        }
                    })
                    .text_color(muted),
                )
                .child(
                    when(nothing, move || {
                        button()
                            .label("Change what to look for")
                            .size(ButtonSize::Large)
                            .on_press(move || store.go(Page::Start))
                    })
                    .otherwise(move || {
                        button()
                            .label("Stop scan")
                            .size(ButtonSize::Large)
                            .on_press(move || store.stop_scan())
                    }),
                )
                .into_element(),
        ),
    )
}

/// The width all of the page's parts share.
fn column() -> View {
    view().w_full().max_w(px(1080.0)).gap(px(40.0))
}

fn heading(label: impl IntoReactive<SharedString>) -> Text {
    text(label)
        .type_heading()
        .role(AccessibilityRole::Header)
        .accessibility_level(2)
        .mb(px(6.0))
}

/// Whether the two lists stand under each other: large text needs the width.
fn stacked() -> bool {
    font_scale() > 1.3
}

/// One of the page's two lists.
fn half() -> View {
    view()
        .min_w(px(0.0))
        .gap(px(6.0))
        .style_when(|| !stacked(), |s| s.flex_1())
}

/// A line of one of the page's two lists.
fn row() -> View {
    view()
        .flex_row()
        .items_center()
        .gap(px(12.0))
        .py(px(10.0))
        .border_t_1()
        .border_color(line)
}

/// How often the parts that would flicker are brought up to date: the scan
/// is looked at more often, and reads hundreds of files between two looks.
const CALM: Duration = Duration::from_millis(400);

fn running(store: Store, skipped: Signal<Option<LeftOut>>) -> impl IntoElement {
    let title = move || {
        let (stage, done, total) = store.snapshot(|s| (s.stage, s.done, s.total));
        match stage {
            Stage::Listing => match store.setting(|s| (s.photos, s.videos)) {
                (true, false) => "Looking for photos".to_owned(),
                (false, true) => "Looking for videos".to_owned(),
                _ => "Looking for photos and videos".to_owned(),
            },
            Stage::Done => "Putting the groups in order".to_owned(),
            _ => format!(
                "Reading {} of {}",
                format::count(done),
                format::plural(total, "file")
            ),
        }
    };
    let now = move || {
        let current = store.snapshot(|s| s.current.as_ref().map(|p| format::path(p)));
        (current.unwrap_or_default(), store.time_left())
    };
    let calm = signal(untracked(now));
    set_interval(CALM, move || calm.set(untracked(now)));
    column()
        .child(
            view()
                .gap(px(16.0))
                .child(
                    view()
                        .flex_row()
                        .flex_wrap()
                        .items_baseline()
                        .justify_between()
                        .gap_x(px(24.0))
                        .gap_y(px(4.0))
                        .child(
                            text(title)
                                .type_display()
                                .tabular_nums()
                                .role(AccessibilityRole::Header)
                                .accessibility_level(1),
                        )
                        .child(text_if_any(
                            move || calm.with(|c| c.1.clone()).unwrap_or_default(),
                            |left| {
                                left.type_subheading()
                                    .font_weight(FontWeight::NORMAL)
                                    .text_color(muted)
                            },
                        )),
                )
                .child(
                    progress()
                        .label("Scan")
                        .value(move || store.snapshot(|s| (s.total > 0).then_some(s.share))),
                )
                .child(strip_of_pictures())
                .child(
                    text(move || or_blank(calm.with(|c| c.0.clone()).into()))
                        .text_color(muted)
                        .min_h(px(19.0))
                        .truncate()
                        // The end of a path says the most.
                        .text_overflow(EllipsizeMode::Head),
                ),
        )
        .child(
            view()
                .flex_row()
                .gap_x(px(56.0))
                .gap_y(px(32.0))
                .style_when(stacked, |s| s.flex_col())
                .child(groups(store))
                .child(stages(store, skipped)),
        )
}

/// How many pictures the strip holds, the one being read included.
const PICTURES: usize = 4;
/// How many places it has.
const PLACES: u16 = 7;
/// How long a picture stays before the strip moves on.
const STAY: Duration = Duration::from_millis(1400);
/// The previews' size: the review's cards use the same ones.
const PREVIEW: u32 = 400;

/// The black strip of the last pictures read. A scan reads many more than it
/// shows: it moves on at its own pace, to the newest picture that has a preview.
#[component]
fn StripOfPictures() -> impl IntoElement {
    let store = store();
    let shown = signal(untracked(|| {
        store.snapshot(|s| {
            let from = s.recent.len().saturating_sub(PICTURES);
            s.recent[from..].to_vec()
        })
    }));
    let row = element_ref();
    let next = stored(None::<PathBuf>);
    let moved = stored(None::<Instant>);
    let move_on = move || {
        let newest = || {
            store.snapshot(|s| {
                let new = |p: &&PathBuf| !shown.with(|shown| shown.contains(p));
                s.recent.iter().rev().find(new).cloned()
            })
        };
        let Some(path) = next.get().or_else(newest) else {
            return;
        };
        next.replace(Some(path.clone()));
        match store.preview_of(&path, PREVIEW) {
            Preview::Pending => return,
            // Another one will do.
            Preview::Failed => {
                next.replace(None);
                return;
            }
            Preview::Ready(_) => {}
        }
        if moved.get().is_some_and(|at| at.elapsed() < STAY) {
            return;
        }
        moved.replace(Some(Instant::now()));
        next.replace(None);
        if !reduce_motion() {
            row.animate_layout(LayoutTransition::new(LayoutCurve::EaseInEaseOut, BASE));
        }
        shown.update(|shown| {
            shown.push(path);
            if shown.len() > PICTURES {
                shown.remove(0);
            }
        });
    };
    set_interval(Duration::from_millis(200), move || untracked(move_on));
    let place = || view().aspect_ratio(1.5);
    view()
        .element_ref(&row)
        .grid()
        .grid_cols(PLACES)
        .gap(px(10.0))
        .p(px(12.0))
        .rounded(radius_strip)
        .bg(strip)
        .overflow_hidden()
        .accessibility_elements_hidden(true)
        .child(each(
            shown,
            |path: &PathBuf| path.clone(),
            move |path, at| {
                // The newest is the one being read.
                let reading = move || at.get() + 1 == shown.with(Vec::len);
                place()
                    .opacity(move || if reading() { 0.45_f32 } else { 1.0 })
                    .transition()
                    .duration(move || if reduce_motion() { 0.0 } else { BASE })
                    .child(
                        thumb()
                            .src(move || path.with(|p| store.preview_of(p, PREVIEW)).src())
                            .size_full(),
                    )
            },
        ))
        .child(each(
            move || (shown.with(Vec::len)..usize::from(PLACES)).collect::<Vec<_>>(),
            |at: &usize| *at,
            move |at, _| {
                place().rounded(radius_picture).bg(move || match at.get() {
                    0..=4 => strip_slot(),
                    5 => strip_slot_2(),
                    _ => strip_slot_3(),
                })
            },
        ))
}

/// How many groups are listed. They are the first ones found, so the list
/// stays still while the number above it grows.
const LISTED: usize = 5;

fn groups(store: Store) -> impl IntoElement {
    let count = computed(move || store.snapshot(|s| s.groups.len()));
    let first = computed(move || {
        store.snapshot(|s| s.groups.iter().take(LISTED).cloned().collect::<Vec<_>>())
    });
    half()
        .child(heading(move || match count.get() {
            0 => "No groups yet".to_owned(),
            n => format!("{} so far", format::plural(n, "group")),
        }))
        .child(each(
            first,
            |group: &GroupPreview| group.path.clone(),
            move |group, _| {
                row()
                    .py(px(8.0))
                    .child(
                        thumb()
                            .src(move || group.with(|g| store.preview_of(&g.path, PREVIEW)).src())
                            .failed(move || {
                                group.with(|g| store.preview_of(&g.path, PREVIEW)).failed()
                            })
                            .video(move || group.with(is_video))
                            .w(px(60.0))
                            .h(px(40.0))
                            .flex_none(),
                    )
                    .child(
                        text(move || group.with(|g| format::name(&g.path)))
                            .semibold()
                            .flex_1()
                            .min_w(px(0.0))
                            .truncate()
                            .text_overflow(EllipsizeMode::Middle),
                    )
                    .child(
                        text(move || group.with(copies))
                            .flex_none()
                            .text_color(muted),
                    )
            },
        ))
        .child(when(
            move || count.get() != first.with(Vec::len),
            move || {
                row().child(
                    text(move || {
                        format!(
                            "and {} more",
                            format::count(count.get().saturating_sub(LISTED))
                        )
                    })
                    .text_color(muted),
                )
            },
        ))
        .child(when(
            move || count.get() == 0,
            || row().child(text("Copies show up here as they are found.").text_color(muted)),
        ))
}

fn is_video(group: &GroupPreview) -> bool {
    Format::of(&group.path).is_some_and(|f| f.kind() == MediaKind::Video)
}

/// `3 identical`, `2 re-saved`, `2 identical videos`.
fn copies(group: &GroupPreview) -> String {
    let how = match group.level {
        MatchLevel::Identical => "identical",
        MatchLevel::Resaved => "re-saved",
        MatchLevel::Similar => "similar",
    };
    let videos = if is_video(group) { " videos" } else { "" };
    format!("{} {how}{videos}", format::count(group.copies))
}

/// What the scan does, step by step, and what it left out.
fn stages(store: Store, skipped: Signal<Option<LeftOut>>) -> impl IntoElement {
    // Only the steps this scan has.
    let (photos, videos) = untracked(|| {
        store.setting(|s| {
            let looks = s.level > MatchLevel::Identical;
            (s.photos && looks, s.videos && looks)
        })
    });
    let steps = STAGES.iter().filter(move |(stage, _)| match stage {
        Stage::Photos => photos,
        Stage::Videos => videos,
        _ => true,
    });
    let now = computed(move || store.snapshot(|s| s.stage));
    let count = computed(move || store.snapshot(|s| s.skipped));
    half()
        .child(heading("Progress"))
        .children(steps.map(move |&(stage, label)| {
            let no_ffmpeg = move || stage == Stage::Videos && store.has_ffmpeg() == Some(false);
            let waits = move || now.get() < stage || no_ffmpeg();
            let runs = move || now.get() == stage && !no_ffmpeg();
            row()
                .child(
                    text(label)
                        .flex_1()
                        .min_w(px(0.0))
                        .style_when(move || !waits(), |s| s.semibold())
                        .text_color(move || if waits() { muted() } else { ink() }),
                )
                .child(
                    text(move || match now.get() {
                        _ if no_ffmpeg() => "Needs ffmpeg",
                        now if now < stage => "Waiting",
                        now if now == stage => "Running",
                        _ => "Done",
                    })
                    .flex_none()
                    .style_when(runs, |s| s.semibold())
                    .text_color(move || if runs() { ink() } else { muted() }),
                )
        }))
        .child(when(
            move || count.get() > 0,
            move || left_out_row(store, move || count.get(), skipped),
        ))
}

/// What was left out, in a line with the way to the list.
fn left_out_row(
    store: Store,
    count: impl Fn() -> usize + Copy + 'static,
    skipped: Signal<Option<LeftOut>>,
) -> View {
    let label = computed(move || {
        // The list itself is not tracked.
        count();
        SharedString::from(store.left_out(left_out_line))
    });
    row().child(text(label).flex_1().min_w(px(0.0))).child(
        button()
            .label("Show")
            .accessibility_label("Show the skipped files")
            .size(ButtonSize::Small)
            .on_press(move || {
                let root = untracked(|| store.folder());
                skipped.set(Some(store.left_out(|files| LeftOut::of(&root, files))));
            }),
    )
}

/// What to say about a scan without duplicates: a title and a few lines.
fn nothing_says(report: &ScanReport, look: Look) -> (&'static str, Vec<String>) {
    let folder = format::path(&report.root);
    let mut lines = Vec::new();
    let title = match report.scanned {
        0 => {
            let inside = if look.subfolders {
                " and the folders inside it"
            } else {
                ", but not in the folders inside it"
            };
            lines.push(format!("Dupe looked in {folder}{inside}."));
            lines.push("Hidden folders and Dupe’s own trash folders are always left out.".into());
            match (look.photos, look.videos) {
                (true, false) => "No photos found",
                (false, true) => "No videos found",
                _ => "No photos or videos found",
            }
        }
        n => {
            lines.push(match n {
                1 => format!("There is only 1 file to look at in {folder}."),
                _ => format!(
                    "Dupe compared {} in {folder}, and no two are copies of each other.",
                    format::plural(n, "file")
                ),
            });
            if !look.subfolders {
                lines.push("Folders inside it were not looked at.".into());
            }
            if look.level == MatchLevel::Identical {
                lines.push("Only identical files were looked for. A copy at another size or quality would not show up.".into());
            }
            if report.videos_need_ffmpeg {
                lines.push(NO_FFMPEG.into());
            }
            "No duplicates found"
        }
    };
    (title, lines)
}

/// What a scan looked for.
#[derive(Debug, Clone, Copy)]
struct Look {
    level: MatchLevel,
    photos: bool,
    videos: bool,
    subfolders: bool,
}

fn found_nothing(store: Store, skipped: Signal<Option<LeftOut>>) -> impl IntoElement {
    let look = untracked(|| {
        store.setting(|s| Look {
            level: s.level,
            photos: s.photos,
            videos: s.videos,
            subfolders: s.subfolders,
        })
    });
    let (says, left_out) = untracked(|| {
        store.found_nothing(|report| (nothing_says(report, look), report.skipped.len()))
    })
    .unwrap_or_default();
    let (title, lines) = says;
    announce_for_accessibility(title);
    column()
        .gap(px(30.0))
        .child(
            view()
                .gap(px(12.0))
                .child(
                    text(title)
                        .type_display()
                        .role(AccessibilityRole::Header)
                        .accessibility_level(1),
                )
                .child(
                    view().gap(px(6.0)).children(
                        lines.into_iter().map(|line| {
                            text(line).type_subheading().font_weight(FontWeight::NORMAL)
                        }),
                    ),
                ),
        )
        .when(left_out > 0, |c| {
            c.child(left_out_row(store, move || left_out, skipped).border_b_1())
        })
        .child(
            drop_box()
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .child(text("Look in another folder").type_large())
                        .child(
                            text("Choose one, or drop it anywhere in this window")
                                .text_color(muted),
                        ),
                )
                .child(
                    button()
                        .label("Choose another folder…")
                        .shortcut("mod+o")
                        .variant(ButtonVariant::Primary)
                        .size(ButtonSize::Large)
                        .on_press(move || store.browse()),
                ),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_group_says_how_its_copies_match() {
        let of = |path: &str, copies, level| {
            super::copies(&GroupPreview {
                path: path.into(),
                copies,
                level,
            })
        };
        assert_eq!(
            of("a/DSC_0192.jpg", 3, MatchLevel::Identical),
            "3 identical"
        );
        assert_eq!(of("a/dunes.png", 2, MatchLevel::Resaved), "2 re-saved");
        assert_eq!(
            of("clip.MOV", 2, MatchLevel::Identical),
            "2 identical videos"
        );
    }

    #[test]
    fn a_scan_without_duplicates_says_what_it_looked_at() {
        let look = Look {
            level: MatchLevel::Resaved,
            photos: true,
            videos: true,
            subfolders: true,
        };
        let report = |scanned| ScanReport {
            root: "/photos".into(),
            scanned,
            ..ScanReport::default()
        };
        let (title, lines) = nothing_says(&report(214), look);
        assert_eq!(title, "No duplicates found");
        assert_eq!(
            lines,
            ["Dupe compared 214 files in /photos, and no two are copies of each other."]
        );
        let identical = Look {
            level: MatchLevel::Identical,
            subfolders: false,
            ..look
        };
        assert_eq!(nothing_says(&report(214), identical).1.len(), 3);
        let photos = Look {
            videos: false,
            ..look
        };
        assert_eq!(nothing_says(&report(0), photos).0, "No photos found");
    }
}
