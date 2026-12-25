//! Two copies on top of each other at the same spot, with a line to drag
//! between them.
//!
//! Videos show a still from the same moment of each, and a button that opens
//! the system's player. They do not play here: Windows cannot move a file that
//! is open, and nsh's player lets go of its file in the background, some time
//! after its view is gone, without a word to the app.

use dupe_core::FileId;
use nsh_base::{self as base, SliderValue};
use nsh_core::{
    element::{ImageSrc, StyleRefinement},
    prelude::*,
};

use super::{Shown, facts::Item, wipe::Wipe};
use crate::{
    store::{Fate, Preview, Store},
    ui::*,
};

/// The sides of the previews this page asks for: the size of the review's
/// cards, which is there already, then one for the whole picture, then every
/// pixel nsh draws.
const CARD_SIDE: u32 = 400;
const FIT_SIDE: u32 = 2048;
const FULL_SIDE: u32 = 8192;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    Left,
    Right,
}

/// The two copies, the line between them and their names.
pub fn picture(shown: Shown) -> impl IntoElement {
    let wipe = shown.wipe;
    let store = shown.store;
    let side = move |side: Side| {
        computed(move || {
            let (facts, pair) = (shown.facts.get()?, shown.pair.get()?);
            let id = match side {
                Side::Left => pair.0,
                Side::Right => pair.1,
            };
            facts.item(id).cloned()
        })
    };
    let (left, right) = (side(Side::Left), side(Side::Right));
    fetch_the_next(shown);
    view()
        .relative()
        .flex_1()
        .min_h(px(220.0))
        .overflow_hidden()
        .rounded(radius_strip)
        .bg(strip)
        .on_layout(move |frame: &Bounds<Points>| wipe.room.set(frame.size))
        .on_wheel(move |e: &WheelEvent| wipe.roll(e))
        .child(half(store, wipe, right, Side::Right))
        .child(half(store, wipe, left, Side::Left))
        .child(mover(wipe))
        .child(handle(wipe, left, right))
        .child(name_tag(shown, left, Side::Left))
        .child(name_tag(shown, right, Side::Right))
}

/// One copy, cut off at the line.
fn half(store: Store, wipe: Wipe, item: Memo<Option<Item>>, side: Side) -> impl IntoElement {
    let file = computed(move || item.with(|item| item.as_ref().map(|item| item.id)));
    view()
        .absolute()
        .top_0()
        .bottom_0()
        .overflow_hidden()
        .style_with(move |s| match side {
            Side::Left => s.left_0().w(px(wipe.line())),
            Side::Right => s.left(px(wipe.line())).right_0(),
        })
        // Another file gets a picture of its own: the old one must not stay
        // under the new name while this one loads.
        .child(dynamic(move || {
            let id = file.get()?;
            let video = item.with_untracked(|item| item.as_ref().is_some_and(|i| i.video));
            Some(still(store, wipe, id, side, video))
        }))
}

fn still(store: Store, wipe: Wipe, id: FileId, side: Side, video: bool) -> impl IntoElement {
    let at = move |s: StyleRefinement| {
        let frame = wipe.frame();
        let start = match side {
            Side::Left => 0.0,
            Side::Right => wipe.line(),
        };
        s.left(px(frame.left - start))
            .top(px(frame.top))
            .w(px(frame.width))
            .h(px(frame.height))
    };
    let large = computed(move || wipe.is_larger());
    let broken = signal(false);
    let failed = move || broken.get() || store.preview(id, FIT_SIDE).failed();
    let layer = move |src: Memo<Option<SharedString>>| {
        when(
            move || src.with(Option::is_some),
            move || {
                image(move || ImageSrc::from(src.get().unwrap_or_default()))
                    .absolute()
                    .inset_0()
                    .size_full()
                    .object_fit(ResizeMode::Contain)
                    .fade_duration(0.0)
                    .on_error(move |_: &str| broken.set(true))
            },
        )
    };
    // Coarse to fine, each over the one before, so there is never a gap.
    let card = computed(move || store.preview(id, CARD_SIDE).src());
    let fit = computed(move || store.preview(id, FIT_SIDE).src());
    let full = computed(move || {
        let wanted = large.get() && fit.with(Option::is_some);
        wanted.then(|| store.preview(id, FULL_SIDE).src()).flatten()
    });
    view()
        .absolute()
        .inset_0()
        .accessibility_elements_hidden(true)
        .child(
            view()
                .absolute()
                .style_with(at)
                .child(layer(card))
                .child(layer(fit))
                .child(layer(full)),
        )
        .child(when(failed, move || {
            view()
                .absolute()
                .inset_0()
                .items_center()
                .justify_center()
                .gap(px(8.0))
                .p(px(20.0))
                .text_color(strip_muted)
                .type_small()
                .child(icon(IconName::PictureOff, 28.0))
                .child(
                    text(if video {
                        "Dupe can’t show a still of this video."
                    } else {
                        "Dupe can’t show this picture."
                    })
                    .text_center(),
                )
        }))
}

/// Moves the pictures while they reach past the box.
fn mover(wipe: Wipe) -> impl IntoElement {
    let from = stored((0.0_f32, 0.0_f32));
    when(
        move || wipe.is_larger(),
        move || {
            view()
                .absolute()
                .inset_0()
                .cursor(move || {
                    if wipe.panning.get() {
                        Cursor::Grabbing
                    } else {
                        Cursor::Grab
                    }
                })
                .claim_touches(TouchClaim::on_start())
                .keep_touches(true)
                .on_responder_grant(move |_: &ResponderEvent| {
                    let frame = untracked(|| wipe.frame());
                    from.replace((frame.left, frame.top));
                    wipe.panning.set(true);
                })
                .on_responder_move(move |e: &ResponderEvent| {
                    let (left, top) = from.get();
                    let moved = e.gesture.delta;
                    let frame = untracked(|| wipe.frame());
                    wipe.look_at(left + moved.x.0, top + moved.y.0, frame);
                })
                .on_responder_release(move |_: &ResponderEvent| wipe.panning.set(false))
                .on_responder_terminate(move |_: &ResponderEvent| wipe.panning.set(false))
        },
    )
}

/// The line and its handle: a slider over the whole box. While all of the
/// picture shows, a press anywhere brings the line there; otherwise presses
/// beside it move the picture.
fn handle(wipe: Wipe, left: Memo<Option<Item>>, right: Memo<Option<Item>>) -> impl IntoElement {
    let name = move |item: Memo<Option<Item>>| {
        item.with(|item| item.as_ref().map(Item::full_name).unwrap_or_default())
    };
    let label = move || {
        Some(SharedString::from(format!(
            "Line between {} on the left and {} on the right",
            name(left),
            name(right)
        )))
    };
    base::slider()
        .value(move || Some(wipe.at.get().into()))
        .accessibility_label(label)
        .on_change(move |value: &SliderValue| wipe.at.set(value.end()))
        .step(0.0)
        .absolute()
        .inset_0()
        .pointer_events(PointerEvents::BoxNone)
        .track_style(move |s| {
            s.flex_1().cursor(Cursor::EwResize).pointer_events(move || {
                if wipe.is_larger() {
                    PointerEvents::BoxNone
                } else {
                    PointerEvents::Auto
                }
            })
        })
        .indicator_style(|s| s.absolute().inset_0())
        .thumb_style(|s| s.w(px(40.0)).h_full().cursor(Cursor::EwResize))
        .render_thumb(|_| {
            view()
                .flex_1()
                .items_center()
                .justify_center()
                .child(
                    view()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left(px(18.0))
                        .w(px(4.0))
                        .bg(badge_ground)
                        .opacity(0.4),
                )
                .child(
                    view()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left(px(19.0))
                        .w(px(2.0))
                        .bg(crate::ui::handle),
                )
                .child(
                    view()
                        .size(px(40.0))
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .bg(crate::ui::handle)
                        .text_color(on_handle)
                        .shadow_md()
                        .group_focus_visible(focus_ring)
                        .child(icon(IconName::Wipe, 20.0)),
                )
                .into_element()
        })
}

/// A copy's name and size, over its side of the picture.
fn name_tag(shown: Shown, item: Memo<Option<Item>>, side: Side) -> View {
    let store = shown.store;
    let id = computed(move || item.with(|item| item.as_ref().map(|item| item.id)));
    let read = move |read: fn(&Item) -> String| {
        move || {
            or_blank(
                item.with(|i| i.as_ref().map(read).unwrap_or_default())
                    .into(),
            )
        }
    };
    let fate = computed(move || {
        shown.state.with(|state| {
            let fates = state.as_ref().map_or(&[][..], |s| &s.files);
            let own = fates.iter().find(|(file, _)| Some(*file) == id.get());
            own.map(|(_, fate)| fate.clone())
        })
    });
    let is_kept = move || fate.with(|fate| matches!(fate, Some(Fate::Keep { .. })));
    let is_video = computed(move || item.with(|i| i.as_ref().is_some_and(|i| i.video)));
    let failed = move || {
        id.get()
            .is_some_and(|id| store.preview(id, FIT_SIDE).failed())
    };
    // What dupe cannot show, another program may; not once it is in the trash folder.
    let elsewhere =
        move || (is_video.get() || failed()) && fate.with(|fate| *fate != Some(Fate::Gone));
    view()
        .absolute()
        .bottom(px(14.0))
        .map(|tag| match side {
            Side::Left => tag.left(px(14.0)).items_start(),
            Side::Right => tag.right(px(14.0)).items_end(),
        })
        .max_w(relative(0.44))
        .gap(px(8.0))
        .pointer_events(PointerEvents::BoxNone)
        .child(when(elsewhere, move || {
            button()
                .label(move || match is_video.get() {
                    true => "Open in video player",
                    false => "Open in photo viewer",
                })
                .variant(ButtonVariant::Strip)
                .icon(move || is_video.get().then_some(IconName::Play))
                .accessibility_label(move || {
                    let name = item.with(|item| item.as_ref().map(Item::full_name));
                    let what = if is_video.get() {
                        "video player"
                    } else {
                        "photo viewer"
                    };
                    let name = name.unwrap_or_default();
                    Some(SharedString::from(format!("Open {name} in your {what}")))
                })
                .on_press(move || {
                    let path = id
                        .get_untracked()
                        .and_then(|id| untracked(|| store.path_of(id)));
                    if let Some(path) = path {
                        store.open(path);
                    }
                })
        }))
        .child(
            view()
                .max_w_full()
                .when(side == Side::Right, View::items_end)
                .px(px(12.0))
                .py(px(8.0))
                .rounded(radius_strip)
                .bg(badge_ground)
                .text_color(on_badge)
                .type_small()
                .pointer_events(PointerEvents::None)
                .child(
                    view()
                        .max_w_full()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            text(read(|item| item.name.to_string()))
                                .semibold()
                                .flex_shrink(1.0)
                                .number_of_lines(1u32)
                                .text_overflow(nsh_core::EllipsizeMode::Middle),
                        )
                        .child(when(is_kept, || badge(BadgeKind::Keep, "Keep").flex_none())),
                )
                .child(
                    text(read(Item::measures))
                        .text_color(badge_muted)
                        .number_of_lines(1u32)
                        .text_overflow(nsh_core::EllipsizeMode::Middle)
                        .when(side == Side::Right, Text::text_right)
                        .tabular_nums(),
                ),
        )
}

/// Says what a video's pictures are, under them.
pub fn stills_note(shown: Shown) -> impl IntoElement {
    let video = move || {
        let facts = shown.facts.get();
        facts.is_some_and(|facts| facts.items.iter().any(|item| item.video))
    };
    when(video, || {
        text("These are stills from the same moment of each video.")
            .type_small()
            .text_color(muted)
    })
}

/// Has the next group's pictures made while the user looks at this one.
fn fetch_the_next(shown: Shown) {
    let store = shown.store;
    let done = computed(move || {
        let ready = |id| store.preview(id, FIT_SIDE) != Preview::Pending;
        shown.pair.get().is_some_and(|(a, b)| ready(a) && ready(b))
    });
    effect(move || {
        let next = shown.neighbours.with(|n| n.after).filter(|_| done.get());
        let Some(state) = next.and_then(|next| store.group(next)) else {
            return;
        };
        let (mut kept, rest): (Vec<_>, Vec<_>) = state
            .files
            .iter()
            .partition(|(_, fate)| matches!(fate, Fate::Keep { .. }));
        kept.extend(rest);
        for (file, _) in kept.into_iter().take(2) {
            store.preview(*file, FIT_SIDE);
        }
    });
}
