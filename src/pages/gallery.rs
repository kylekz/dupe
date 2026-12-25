//! Every control of `ui` in every state: `DUPE_DEMO=gallery`. Tab through it
//! to see the focus rings. Look here before using a new control on a page.

use std::path::PathBuf;

use nsh_core::prelude::*;

use super::place::place_popover;
use crate::{store::store, ui::*};

#[component]
pub fn Gallery() -> impl IntoElement {
    let store = store();
    page(
        header_bar()
            .child(wordmark())
            .child(title("Every control, in every state"))
            .child(view().flex_1())
            .child(
                button()
                    .label("Dark")
                    .on_press(|| set_color_scheme(Appearance::Dark)),
            )
            .child(
                button()
                    .label("Light")
                    .on_press(|| set_color_scheme(Appearance::Light)),
            ),
        scroll().flex_1().child(
            view()
                .p(px(24.0))
                .gap(px(26.0))
                .child(buttons())
                .child(choices())
                .child(fields())
                .child(pictures())
                .child(type_sizes()),
        ),
        Some(
            footer_bar()
                .child(footer_total(
                    "157 MB",
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(10.0))
                        .child(text("in 10 duplicates, going to ~/Pictures/!trash").semibold())
                        .child(place_popover()),
                    "The footer, with a popover",
                ))
                .child(
                    button()
                        .label("Show a notice")
                        .size(ButtonSize::Large)
                        .on_press(move || store.say("This is what a notice looks like.")),
                )
                .into_element(),
        ),
    )
}

fn section(label: &'static str) -> View {
    view().gap(px(12.0)).child(text(label).type_heading())
}

fn row() -> View {
    view().flex_row().flex_wrap().items_center().gap(px(12.0))
}

fn buttons() -> impl IntoElement {
    let on_strip = |v: ButtonVariant| matches!(v, ButtonVariant::Strip | ButtonVariant::StripGhost);
    let variants = [
        ButtonVariant::Primary,
        ButtonVariant::Outline,
        ButtonVariant::Ghost,
        ButtonVariant::Strip,
        ButtonVariant::StripGhost,
    ];
    section("Buttons")
        .children(variants.map(|variant| {
            let sizes = [
                ButtonSize::Large,
                ButtonSize::Medium,
                ButtonSize::Small,
                ButtonSize::XSmall,
            ];
            let sizes = if on_strip(variant) {
                &sizes[..1]
            } else {
                &sizes[..]
            };
            row()
                .when(on_strip(variant), |r| {
                    r.p(px(12.0)).rounded(radius_strip).bg(strip).self_start()
                })
                .children(
                    sizes
                        .iter()
                        .map(|size| {
                            button()
                                .label(format!("{variant:?} {size:?}"))
                                .variant(variant)
                                .size(*size)
                        })
                        .collect::<Vec<_>>(),
                )
                .child(
                    button()
                        .label("Icon")
                        .icon(IconName::Trash)
                        .variant(variant),
                )
                .child(button().label("Disabled").variant(variant).disabled(true))
                .child(button().label("Busy").variant(variant).busy(true))
        }))
        .child(
            row()
                .child(icon_button().icon(IconName::ChevronUp).label("Move up"))
                .child(icon_button().icon(IconName::ChevronDown).label("Move down"))
                .child(
                    icon_button()
                        .icon(IconName::ChevronDown)
                        .label("Move down")
                        .disabled(true),
                )
                .children(
                    IconName::ALL
                        .iter()
                        .map(|n| icon(*n, 20.0))
                        .collect::<Vec<_>>(),
                ),
        )
}

fn choices() -> impl IntoElement {
    let on = signal(true);
    let checked = signal(true);
    let chosen = signal(0_usize);
    let filter = signal(0_usize);
    let flip = move |s: Signal<bool>| move |next: &bool| s.set(*next);
    section("Choices")
        .child(
            row()
                .child(switch().label("On").checked(on).on_change(flip(on)))
                .child(switch().label("Off").checked(false))
                .child(switch().label("On, disabled").checked(true).disabled(true))
                .child(switch().label("Off, disabled").disabled(true))
                .child(
                    checkbox()
                        .label("Checked")
                        .checked(checked)
                        .on_change(flip(checked)),
                )
                .child(checkbox().label("Not checked"))
                .child(
                    checkbox()
                        .label("Checked, disabled")
                        .checked(true)
                        .disabled(true),
                )
                .child(checkbox().label("Not checked, disabled").disabled(true)),
        )
        .child(
            radio_group("Radios").flex_row().gap(px(24.0)).children(
                (0..3)
                    .map(|at| {
                        radio()
                            .label(["In the scanned folder", "Next to each file", "Disabled"][at])
                            .note(
                                ["~/Pictures/!trash", "~/Pictures/Downloads/!trash", "A note"][at],
                            )
                            .disabled(at == 2)
                            .checked(move || chosen.get() == at)
                            .on_select(move || chosen.set(at))
                    })
                    .collect::<Vec<_>>(),
            ),
        )
        .child(
            segments("Filter").children(
                ["All", "Needs your pick", "Identical", "Videos"]
                    .into_iter()
                    .enumerate()
                    .map(|(at, label)| {
                        segment()
                            .label(label)
                            .count(8 - 2 * at as u32)
                            .disabled(at == 3)
                            .selected(move || filter.get() == at)
                            .on_select(move || filter.set(at))
                    })
                    .collect::<Vec<_>>(),
            ),
        )
        .child(
            radio_group("Cards").flex_row().gap(px(16.0)).children(
                (0..3)
                    .map(|at| {
                        option_card()
                            .label(
                                [
                                    "Identical files",
                                    "Resized or re-saved too",
                                    "Similar shots too",
                                ][at],
                            )
                            .note(
                                "What this option means, on one line or on two when it needs them.",
                            )
                            .checked(move || chosen.get() == at)
                            .on_select(move || chosen.set(at))
                            .flex_1()
                            .child(sample("Exports/dunes_final.png").w(px(138.0)).h(px(92.0)))
                            .child(sample("Exports/dunes_final.png").w(px(78.0)).h(px(52.0)))
                    })
                    .collect::<Vec<_>>(),
            ),
        )
}

fn fields() -> impl IntoElement {
    let name = signal(SharedString::from("!trash"));
    let store = store();
    let open = signal(false);
    section("Fields, progress and overlays")
        .child(
            row()
                .items_start()
                .child(
                    text_input()
                        .label("Folder name")
                        .value(name)
                        .error(move || store.name_problem(&name.get()))
                        .on_change(move |next: &String| name.set(next.clone().into()))
                        .w(px(200.0)),
                )
                .child(
                    text_input()
                        .label("Empty")
                        .placeholder("A placeholder")
                        .w(px(200.0)),
                )
                .child(
                    text_input()
                        .label("Disabled")
                        .value("Disabled")
                        .disabled(true)
                        .w(px(200.0)),
                )
                .child(
                    button()
                        .label("Open a dialog")
                        .on_press(move || open.set(true)),
                )
                .child(button().label("Ask in an alert").on_press(|| {
                    spawn(confirm(
                        "Send 10 files to the Recycle Bin?",
                        "Dupe can’t put them back after this.",
                        "Empty trash folder",
                    ));
                }))
                .child(dialog(
                    open,
                    "2 files were skipped",
                    move || open.set(false),
                    || text("Pictures that could not be opened, one on each line."),
                )),
        )
        .child(progress().label("Files read").value(Some(0.545)))
        .child(progress().label("Listing files"))
}

fn sample(path: &'static str) -> impl IntoElement + Styled {
    let store = store();
    let preview = move || store.preview_of(&PathBuf::from(path), 400);
    thumb()
        .src(move || preview().src())
        .failed(move || preview().failed())
}

fn pictures() -> impl IntoElement {
    let kept = signal(true);
    let again = signal(0_u32);
    let frame = |picture: AnyElement| view().relative().w(px(188.0)).h(px(125.0)).child(picture);
    let store = store();
    let picture = move |path: &'static str, dimmed: bool| {
        let preview = move || store.preview_of(&PathBuf::from(path), 400);
        thumb()
            .src(move || preview().src())
            .failed(move || preview().failed())
            .dimmed(dimmed)
            .size_full()
            .into_element()
    };
    let label = |b: View| b.absolute().left(px(7.0)).bottom(px(8.0));
    section("Pictures")
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .self_start()
                .gap(px(16.0))
                .p(px(18.0))
                .rounded(radius_strip)
                .bg(strip)
                .text_color(on_strip)
                .child(
                    frame(picture("Exports/dunes_final.png", false))
                        .child(when(kept, move || {
                            dynamic(move || {
                                again.get();
                                keep_ring()
                            })
                        }))
                        .child(label(badge(BadgeKind::Keep, "Keep"))),
                )
                .child(
                    frame(picture("Drone/clip_0031.mov", true))
                        .group()
                        .child(label(badge(BadgeKind::Trash, "Trash")))
                        .child(
                            badge(BadgeKind::Time, "0:18")
                                .absolute()
                                .right(px(6.0))
                                .top(px(6.0)),
                        ),
                )
                .child(frame(
                    thumb()
                        .failed(true)
                        .fallback("RAW")
                        .size_full()
                        .into_element(),
                ))
                .child(frame(
                    thumb()
                        .failed(true)
                        .video(true)
                        .fallback("MKV")
                        .size_full()
                        .into_element(),
                ))
                .child(frame(thumb().size_full().into_element())),
        )
        .child(
            view()
                .self_start()
                .p(px(18.0))
                .rounded(radius_strip)
                .bg(strip)
                .text_color(on_strip)
                .child(
                    frame_group("Frames to press")
                        .gap(px(12.0))
                        .children([true, false].map(|on| {
                            frame_toggle()
                                .pressed(move || kept.get() == on)
                                .on_change(move |_: &bool| kept.set(on))
                                .gap(px(9.0))
                                .child(
                                    frame(picture("Exports/dunes_final.png", !on))
                                        .child(when(move || kept.get() == on, keep_ring)),
                                )
                                .child(
                                    text(if on { "This one" } else { "Or this one" }).type_small(),
                                )
                        })),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(5.0))
                        .mt(px(10.0))
                        .type_caption()
                        .text_color(strip_danger)
                        .child(icon(IconName::Warning, 14.0))
                        .child(text("Not moved. Another program has it open.")),
                ),
        )
        .child(
            row_button()
                .w(px(320.0))
                .child(icon(IconName::Folder, 16.0))
                .child(text("A row to press").flex_1())
                .child(text("5 files").type_small().text_color(muted)),
        )
        .child(
            row()
                .child(
                    button()
                        .label("Draw the ring again")
                        .on_press(move || again.update(|n| *n += 1)),
                )
                .child(
                    button()
                        .label("Keep or not")
                        .on_press(move || kept.update(|k| *k = !*k)),
                ),
        )
}

fn type_sizes() -> impl IntoElement {
    section("Type")
        .child(text("Display 34").type_display())
        .child(text("Total 28").type_total())
        .child(text("Heading 19").type_heading())
        .child(text("Title 17").type_title())
        .child(text("Subheading 16").type_subheading())
        .child(text("Body 14, the quick brown fox").type_body())
        .child(text("Body 14, muted").type_body().text_color(muted))
        .child(text("Small 13").type_small())
        .child(text("Caption 12.5").type_caption())
}
