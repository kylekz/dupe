use dupe_core::MatchLevel;
use nsh_core::{EllipsizeMode, LiveRegion, element::os, platform::Os, prelude::*};

use super::{back_button, back_keys, place::place_picker, spacer, trash_button};
use crate::{
    app::Dragging,
    format,
    store::{FolderProblem, FolderState, Store, store},
    ui::*,
};

/// Choosing a folder and what to look for.
#[component]
pub fn Start() -> impl IntoElement {
    let store = store();
    back_keys(store, move || store.has_report());
    let Dragging(dragging) = use_context().expect("the window provides it");
    let scrolled = element_ref();
    effect(move || {
        // The folder box shows that a drop is taken, so it has to be in sight.
        if dragging.get() {
            scrolled.scroll_to(point(px(0.0), px(0.0)), !untracked(reduce_motion));
        }
    });
    let folder = move || format::short(&store.folder());
    let missing = computed(move || missing(store));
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
        scroll().element_ref(&scrolled).flex_1().child(
            view().items_center().px(px(24.0)).py(px(32.0)).child(
                view()
                    .w_full()
                    .max_w(px(1080.0))
                    .gap(px(30.0))
                    .child(
                        view()
                            .gap(px(18.0))
                            .child(
                                text("Which folder has the duplicates?")
                                    .type_display()
                                    .role(AccessibilityRole::Header)
                                    .accessibility_level(1),
                            )
                            .child(folder_box(store, dragging)),
                    )
                    .child(section("What counts as a duplicate?").child(levels(store)))
                    .child(kinds(store))
                    .child(section("Where should duplicates go?").child(place_picker().wide(true))),
            ),
        ),
        Some(
            footer_bar()
                .child(
                    text(move || {
                        missing
                            .get()
                            .unwrap_or("Scanning only reads. You choose what moves afterwards.")
                    })
                    .text_color(muted)
                    .accessibility_live_region(|| LiveRegion::Polite),
                )
                .child(
                    button()
                        .label(move || format!("Scan {}", folder()))
                        .shortcut("mod+enter")
                        .variant(ButtonVariant::Primary)
                        .size(ButtonSize::Large)
                        .disabled(move || !store.may_scan())
                        .on_press(move || store.start_scan()),
                )
                .justify_end()
                .into_element(),
        ),
    )
}

/// What a scan cannot start without, for beside its button: the explanation
/// is at the control itself, which may be scrolled away.
fn missing(store: Store) -> Option<&'static str> {
    match store.folder_state() {
        FolderState::Problem(_) => Some("First choose a folder that can be read."),
        FolderState::Asked { slow: true } => Some("Waiting for the folder."),
        _ if !store.setting(|s| s.photos || s.videos) => {
            Some("First choose photos, videos or both.")
        }
        _ if store.place_problem().is_some() => Some("First choose where duplicates can go."),
        _ => None,
    }
}

fn heading(label: &'static str) -> Text {
    text(label)
        .role(AccessibilityRole::Header)
        .accessibility_level(2)
}

fn section(label: &'static str) -> View {
    view().gap(px(14.0)).child(heading(label).type_heading())
}

/// The dashed box a folder is dropped on. What it says and its button go in it.
pub(super) fn drop_box() -> View {
    view()
        .flex_row()
        .items_center()
        .gap(px(18.0))
        .px(px(24.0))
        .py(px(22.0))
        .rounded(radius_card)
        .border_2()
        .border_dashed()
        .border_color(muted)
        .bg(panel)
        .child(icon(IconName::Folder, 34.0))
}

/// The folder, the way to another one, and what is wrong with it.
fn folder_box(store: Store, dragging: Signal<bool>) -> impl IntoElement {
    let problem = computed(move || match store.folder_state() {
        FolderState::Problem(problem) => Some(problem),
        _ => None,
    });
    let slow = move || store.folder_state() == FolderState::Asked { slow: true };
    let title = move || {
        if dragging.get() {
            "Let go to use this folder instead".into()
        } else {
            store.folder_label()
        }
    };
    let note = move || -> SharedString {
        if dragging.get() {
            return format!("The scan is set to {} now", store.folder_label()).into();
        }
        match problem.get() {
            Some(FolderProblem::Missing) => "This folder isn’t there. It may have been moved, or its drive isn’t connected.",
            Some(FolderProblem::NotAFolder) => "This is a file, not a folder. Choose the folder it is in.",
            Some(FolderProblem::Unreadable) => "Dupe can’t read this folder. Check that you may open it and that its drive is connected.",
            None if slow() => "Waiting for this folder to answer. Network and sleeping drives can take a while.",
            None => "Drop another folder anywhere in this window to use it instead",
        }
        .into()
    };
    drop_box()
        .role(AccessibilityRole::Group)
        .label("Folder to scan")
        .style_when(dragging, |s| s.border_solid())
        .border_color(move || {
            if dragging.get() {
                ink()
            } else if problem.get().is_some() {
                danger()
            } else {
                muted()
            }
        })
        .bg(move || if dragging.get() { raise() } else { panel() })
        .transition_colors()
        .duration(INSTANT)
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .child(
                    text(title)
                        .type_large()
                        .truncate()
                        .text_overflow(EllipsizeMode::Middle),
                )
                .child(
                    text(note)
                        .text_color(move || {
                            if problem.get().is_some() && !dragging.get() {
                                danger()
                            } else {
                                muted()
                            }
                        })
                        .accessibility_live_region(|| LiveRegion::Polite),
                ),
        )
        .child(
            button()
                .label("Choose folder…")
                .shortcut("mod+o")
                .size(ButtonSize::Large)
                .on_press(move || store.browse()),
        )
}

/// How alike two files must be, each with what it means in pictures.
fn levels(store: Store) -> impl IntoElement {
    let card = move |level: MatchLevel, label: &'static str, note: &'static str| {
        option_card()
            .checked(move || store.setting(|s| s.level) == level)
            .label(label)
            .note(note)
            .on_select(move || store.change(|s| s.level = level))
            .flex_1()
            .min_w(px(0.0))
    };
    let whole = |width| sample_picture(width, Framing::WHOLE);
    radio_group("What counts as a duplicate?")
        .flex_row()
        .gap(px(16.0))
        .child(
            card(
                MatchLevel::Identical,
                "Identical files",
                "Every byte matches. The fastest scan.",
            )
            .child(whole(138.0))
            .child(whole(138.0)),
        )
        .child(
            card(
                MatchLevel::Resaved,
                "Resized or re-saved too",
                "The same picture or video at another size, format or quality.",
            )
            .child(whole(156.0))
            .child(whole(78.0)),
        )
        .child(
            card(
                MatchLevel::Similar,
                "Similar shots too",
                "Bursts and second tries. Dupe never picks for you here.",
            )
            .child(sample_picture(
                138.0,
                Framing {
                    zoom: 1.2,
                    left: 0.03,
                    up: 0.09,
                },
            ))
            .child(sample_picture(
                138.0,
                Framing {
                    zoom: 1.26,
                    left: 0.22,
                    up: 0.2,
                },
            )),
        )
}

/// What to look at and what to leave alone.
fn kinds(store: Store) -> impl IntoElement {
    let column = |label: &'static str| {
        view()
            .flex_1()
            .min_w(px(0.0))
            .gap(px(10.0))
            // Else "Live Photo clips, checked" sounds like the opposite.
            .role(AccessibilityRole::Group)
            .label(label)
            .child(heading(label).type_subheading())
    };
    let needs_ffmpeg = move || {
        store.has_ffmpeg() == Some(false)
            && store.setting(|s| s.videos && s.level > MatchLevel::Identical)
    };
    view()
        .flex_row()
        .gap(px(16.0))
        .child(
            column("Look at")
                .child(
                    checkbox()
                        .label("Photos")
                        .checked(move || store.setting(|s| s.photos))
                        .on_change(move |on: &bool| store.change(|s| s.photos = *on)),
                )
                .child(
                    checkbox()
                        .label("Videos")
                        .checked(move || store.setting(|s| s.videos))
                        .on_change(move |on: &bool| store.change(|s| s.videos = *on)),
                )
                .child(
                    checkbox()
                        .label("Folders inside this one")
                        .checked(move || store.setting(|s| s.subfolders))
                        .on_change(move |on: &bool| store.change(|s| s.subfolders = *on)),
                )
                .child(when(needs_ffmpeg, || {
                    text(format!(
                        "Re-saved videos need ffmpeg to be matched. Identical ones are found without it. To get it, {}, then open Dupe again.",
                        get_ffmpeg()
                    ))
                    .type_small()
                    .text_color(muted)
                    .select_text()
                })),
        )
        .child(
            column("Leave alone")
                .child(
                    checkbox()
                        .label("Live Photo clips")
                        .checked(move || store.setting(|s| s.skip_live_clips))
                        .on_change(move |on: &bool| store.change(|s| s.skip_live_clips = *on)),
                )
                .child(
                    text("RAW files only match exact copies, so RAW and JPEG pairs stay together.")
                        .type_small()
                        .text_color(muted),
                ),
        )
}

/// How to install ffmpeg here.
fn get_ffmpeg() -> &'static str {
    match os() {
        Os::Windows => "run “winget install ffmpeg” in a terminal",
        Os::MacOs => "run “brew install ffmpeg” in a terminal",
        _ => "install the ffmpeg package",
    }
}
