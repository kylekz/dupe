//! Two copies on top of each other at the same spot, with a line to drag
//! between them, a zoom and what to compare against.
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

use super::{
    Shown,
    facts::{Facts, Item},
};
use crate::{
    format,
    store::{Fate, Preview, Store},
    ui::*,
};

/// The sides of the previews this page asks for: the size of the review's
/// cards, which is there already, then one for the whole picture, then every
/// pixel nsh draws.
const CARD_SIDE: u32 = 400;
const FIT_SIDE: u32 = 2048;
const FULL_SIDE: u32 = 8192;

/// How large the pictures show.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Zoom {
    /// All of the picture.
    #[default]
    Fit,
    /// Two of the screen's pixels for one of the sharper copy.
    Twice,
    Four,
}

impl Zoom {
    const ALL: [Self; 3] = [Self::Fit, Self::Twice, Self::Four];

    fn label(self) -> &'static str {
        match self {
            Self::Fit => "Fit",
            Self::Twice => "2×",
            Self::Four => "4×",
        }
    }

    fn times(self) -> Option<f32> {
        match self {
            Self::Fit => None,
            Self::Twice => Some(2.0),
            Self::Four => Some(4.0),
        }
    }

    fn step(self, by: i32) -> Self {
        let at = Self::ALL.iter().position(|z| *z == self).unwrap_or(0) as i32;
        Self::ALL[(at + by).clamp(0, 2) as usize]
    }
}

/// How the pair shows. It stays while the user goes from group to group.
#[derive(Clone, Copy)]
pub struct Wipe {
    /// Where the line is, from 0 at the left to 100.
    at: Signal<f64>,
    zoom: Signal<Zoom>,
    /// The spot of the picture in the middle of the box, from 0 to 1.
    centre: Signal<(f32, f32)>,
    /// The box the pictures are in.
    room: Signal<Size<Points>>,
    /// The size of the sharper copy, in pixels.
    pixels: Memo<(f32, f32)>,
    panning: Signal<bool>,
    /// Points of a touchpad's scroll that have not made a step yet.
    rolled: Stored<f32>,
}

impl Wipe {
    pub fn new(pixels: Memo<(f32, f32)>) -> Self {
        Self {
            at: signal(50.0),
            zoom: signal(Zoom::Fit),
            centre: signal((0.5, 0.5)),
            room: signal(Size::default()),
            pixels,
            panning: signal(false),
            rolled: stored(0.0),
        }
    }

    /// Back to the middle of the picture, for another one.
    pub fn recenter(&self) {
        self.centre.set((0.5, 0.5));
    }

    /// Moves the line by one hundredth of the box.
    pub fn nudge(&self, by: f64) {
        self.at.update(|at| *at = (*at + by).clamp(0.0, 100.0));
    }

    /// Fit, 2×, 4×, and Fit again.
    pub fn cycle_zoom(&self) {
        self.zoom.update(|zoom| {
            *zoom = match *zoom {
                Zoom::Four => Zoom::Fit,
                other => other.step(1),
            }
        });
    }

    /// Looks further to the right and down, by shares of the box.
    pub fn pan_by(&self, x: f32, y: f32) {
        let room = self.room.get_untracked();
        self.move_by(-x * room.width.0, -y * room.height.0);
    }

    /// Moves the picture by this many points, no further than its edges.
    fn move_by(&self, x: f32, y: f32) {
        let frame = untracked(|| self.frame());
        self.look_at(frame.left + x, frame.top + y, frame);
    }

    /// Puts the picture's top left corner at a point of the box.
    fn look_at(&self, left: f32, top: f32, frame: Frame) {
        let room = self.room.get_untracked();
        let centre = |room: f32, start: f32, length: f32| {
            let half = (room / 2.0 / length).min(0.5);
            ((room / 2.0 - start) / length).clamp(half, 1.0 - half)
        };
        self.centre.set((
            centre(room.width.0, left, frame.width),
            centre(room.height.0, top, frame.height),
        ));
    }

    /// Zooms by `steps` and keeps the spot under the pointer where it is.
    fn zoom_at(&self, steps: i32, pointer: Point<Points>) {
        let before = untracked(|| self.frame());
        let zoom = self.zoom.get_untracked().step(steps);
        if zoom == self.zoom.get_untracked() {
            return;
        }
        let spot = |at: f32, start: f32, length: f32| ((at - start) / length).clamp(0.0, 1.0);
        let x = spot(pointer.x.0, before.left, before.width);
        let y = spot(pointer.y.0, before.top, before.height);
        batch(|| {
            self.zoom.set(zoom);
            let after = untracked(|| self.frame());
            self.look_at(
                pointer.x.0 - x * after.width,
                pointer.y.0 - y * after.height,
                after,
            );
        });
    }

    /// Where the picture is now (tracked).
    fn frame(&self) -> Frame {
        let room = self.room.get();
        Frame::new(
            (room.width.0, room.height.0),
            self.pixels.get(),
            self.zoom.get(),
            pixel_ratio(),
            self.centre.get(),
        )
    }

    /// The line's place in points (tracked).
    fn line(&self) -> f32 {
        self.room.get().width.0 * (self.at.get() / 100.0) as f32
    }

    /// The picture reaches past the box, so it can be moved (tracked).
    fn is_larger(&self) -> bool {
        let (room, frame) = (self.room.get(), self.frame());
        frame.width > room.width.0 + 0.5 || frame.height > room.height.0 + 0.5
    }
}

/// Where both copies are drawn, in points of the box. They share it: the
/// smaller one is scaled up to the sharper one, so each spot of the picture is
/// at one place and only the detail differs.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Frame {
    left: f32,
    top: f32,
    width: f32,
    height: f32,
}

impl Frame {
    /// `pixels` is the size of the sharper copy; `ratio` how many of the
    /// screen's pixels make a point.
    fn new(
        room: (f32, f32),
        pixels: (f32, f32),
        zoom: Zoom,
        ratio: f32,
        centre: (f32, f32),
    ) -> Self {
        let pixels = (pixels.0.max(1.0), pixels.1.max(1.0));
        let ratio = ratio.max(0.1);
        let scale = match zoom.times() {
            Some(times) => times / ratio,
            // A tiny picture does not show larger than at 2×.
            None => (room.0 / pixels.0).min(room.1 / pixels.1).min(2.0 / ratio),
        };
        let (width, height) = (pixels.0 * scale, pixels.1 * scale);
        let start = |room: f32, length: f32, centre: f32| {
            if length <= room {
                (room - length) / 2.0
            } else {
                (room / 2.0 - centre * length).clamp(room - length, 0.0)
            }
        };
        Self {
            left: start(room.0, width, centre.0),
            top: start(room.1, height, centre.1),
            width,
            height,
        }
    }
}

/// The size both copies are drawn at: that of the one with more pixels.
pub fn sharper(facts: &Facts, pair: (FileId, FileId)) -> (f32, f32) {
    let sizes = [pair.0, pair.1].map(|id| facts.item(id).and_then(|item| item.size));
    let most = sizes
        .into_iter()
        .flatten()
        .filter(|(w, h)| *w > 0 && *h > 0)
        .max_by_key(|(w, h)| u64::from(*w) * u64::from(*h));
    // Of neither known: any shape will do, as each picture keeps its own in it.
    most.map_or((3000.0, 2000.0), |(w, h)| (w as f32, h as f32))
}

/// What to compare against, and the zoom.
pub fn toolbar(shown: Shown) -> impl IntoElement {
    let wipe = shown.wipe;
    view()
        .flex_row()
        .flex_wrap()
        .flex_none()
        .items_center()
        .justify_between()
        .gap_x(px(20.0))
        .gap_y(px(10.0))
        .child(against(shown))
        .child(segments("Zoom").children(Zoom::ALL.map(|zoom| {
            segment()
                .label(zoom.label())
                .selected(move || wipe.zoom.get() == zoom)
                .min_w(px(48.0))
                .on_select(move || wipe.zoom.set(zoom))
        })))
}

/// How many letters fit where `letters` do at the usual text size.
fn at_most(letters: f32) -> usize {
    (letters / font_scale().max(1.0)) as usize
}

/// The most copies to list side by side.
const LISTED: usize = 3;

fn against(shown: Shown) -> impl IntoElement {
    let others = computed(move || {
        let (left, _) = shown.pair.get()?;
        let facts = shown.facts.get()?;
        let others = facts.items.iter().filter(|item| item.id != left);
        Some(others.cloned().collect::<Vec<_>>())
    });
    let choose = move |id: FileId| {
        if let Some((left, _)) = shown.pair.get_untracked() {
            shown
                .chosen
                .set(Some((shown.group.get_untracked(), left, id)));
        }
    };
    let is_on = move |id: FileId| shown.pair.get().is_some_and(|(_, right)| right == id);
    dynamic(move || {
        let others = others.get().unwrap_or_default();
        let one_of_few = others.len() <= LISTED;
        let label = text("Against").flex_none().text_color(muted);
        let choice = if one_of_few {
            segments("Compare against")
                .flex_shrink(1.0)
                .min_w(px(0.0))
                .children(others.into_iter().map(|item| {
                    let id = item.id;
                    segment()
                        .label(format::shorten(&item.full_name(), at_most(34.0)))
                        .selected(move || is_on(id))
                        .on_select(move || choose(id))
                }))
                .into_element()
        } else {
            against_menu(shown.choosing, others, is_on, choose).into_element()
        };
        view()
            .flex_row()
            .flex_shrink(1.0)
            .min_w(px(0.0))
            .items_center()
            .gap(px(10.0))
            .child(label)
            .child(choice)
    })
}

/// The list behind a button, for many copies.
fn against_menu(
    open: Signal<bool>,
    others: Vec<Item>,
    is_on: impl Fn(FileId) -> bool + Copy + 'static,
    choose: impl Fn(FileId) + Copy + 'static,
) -> impl IntoElement {
    let names: Vec<_> = others.iter().map(|i| (i.id, i.full_name())).collect();
    let now = move || {
        let name = names.iter().find(|(id, _)| is_on(*id));
        name.map_or("Choose a copy".into(), |(_, name)| {
            format::shorten(name, at_most(40.0))
        })
    };
    popover()
        .open(move || Some(open.get()))
        .on_open_change(move |e: &base::PopoverEvent| {
            if let base::PopoverEvent::OpenChange(next, _) = e {
                open.set(*next);
            }
        })
        .trigger(button().label(now).icon(IconName::ChevronDown))
        .child(
            view().w(px(360.0)).child(
                scroll().max_h(px(400.0)).child(
                    radio_group("Compare against")
                        .gap(px(14.0))
                        .p(px(4.0))
                        .children(others.into_iter().map(|item| {
                            let id = item.id;
                            radio()
                                .label(item.name.clone())
                                .note(SharedString::from(format!(
                                    "{} in {}",
                                    item.format, item.folder
                                )))
                                .checked(move || is_on(id))
                                .on_select(move || {
                                    choose(id);
                                    open.set(false);
                                })
                        })),
                ),
            ),
        )
}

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
        .on_wheel(move |e: &WheelEvent| roll(wipe, e))
        .child(half(store, wipe, right, Side::Right))
        .child(half(store, wipe, left, Side::Left))
        .child(mover(wipe))
        .child(handle(wipe, left, right))
        .child(name_tag(shown, left, Side::Left))
        .child(name_tag(shown, right, Side::Right))
}

fn roll(wipe: Wipe, e: &WheelEvent) {
    // A notch of a wheel is a step; a touchpad's points add up to one.
    let lines = match e.delta {
        WheelDelta::Lines(delta) => delta.y,
        WheelDelta::Points(delta) => delta.y.0 / 60.0,
    };
    let rolled = wipe.rolled.get() + lines;
    let steps = rolled.clamp(-1.0, 1.0).trunc();
    wipe.rolled.replace(if steps == 0.0 { rolled } else { 0.0 });
    if steps != 0.0 {
        // Away from the user is closer.
        wipe.zoom_at(-steps as i32, e.position);
    }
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
    let is_kept = computed(move || {
        shown.state.with(|state| {
            let fates = state.as_ref().map_or(&[][..], |s| &s.files);
            let own = fates.iter().find(|(file, _)| Some(*file) == id.get());
            own.is_some_and(|(_, fate)| matches!(fate, Fate::Keep { .. }))
        })
    });
    let is_video = computed(move || item.with(|i| i.as_ref().is_some_and(|i| i.video)));
    let elsewhere = move || {
        is_video.get()
            || id
                .get()
                .is_some_and(|id| store.preview(id, FIT_SIDE).failed())
    };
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
                        .child(when(
                            move || is_kept.get(),
                            || badge(BadgeKind::Keep, "Keep").flex_none(),
                        )),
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

#[cfg(test)]
mod tests {
    use super::*;

    const ROOM: (f32, f32) = (900.0, 800.0);

    #[test]
    fn fit_shows_all_of_the_picture_in_the_middle() {
        let frame = Frame::new(ROOM, (4032.0, 3024.0), Zoom::Fit, 1.0, (0.1, 0.9));
        assert_eq!((frame.width, frame.height), (900.0, 675.0));
        assert_eq!((frame.left, frame.top), (0.0, 62.5));
        let portrait = Frame::new(ROOM, (3024.0, 4032.0), Zoom::Fit, 1.0, (0.5, 0.5));
        assert_eq!((portrait.width, portrait.height), (600.0, 800.0));
        assert_eq!(portrait.left, 150.0);
    }

    #[test]
    fn zoom_counts_the_sharper_copys_pixels() {
        let frame = Frame::new(ROOM, (4032.0, 3024.0), Zoom::Twice, 1.0, (0.5, 0.5));
        assert_eq!((frame.width, frame.height), (8064.0, 6048.0));
        assert_eq!(frame.left, 450.0 - 4032.0);
        // On a dense screen a point is more than one of its pixels.
        let dense = Frame::new(ROOM, (4032.0, 3024.0), Zoom::Four, 2.0, (0.5, 0.5));
        assert_eq!(dense.width, 8064.0);
    }

    #[test]
    fn the_picture_never_leaves_an_edge_of_the_box_bare() {
        for centre in [(0.0, 0.0), (1.0, 1.0), (0.5, 0.0)] {
            let frame = Frame::new(ROOM, (4032.0, 3024.0), Zoom::Twice, 1.0, centre);
            assert!(frame.left <= 0.0 && frame.left + frame.width >= ROOM.0);
            assert!(frame.top <= 0.0 && frame.top + frame.height >= ROOM.1);
        }
        // One that is wide and low stays centered the other way.
        let wide = Frame::new(ROOM, (4000.0, 100.0), Zoom::Twice, 1.0, (0.0, 0.0));
        assert_eq!((wide.left, wide.top), (0.0, 300.0));
    }

    #[test]
    fn a_tiny_picture_gets_no_smaller_by_zooming_in() {
        let width = |zoom| Frame::new(ROOM, (120.0, 90.0), zoom, 1.0, (0.5, 0.5)).width;
        assert_eq!(width(Zoom::Fit), 240.0);
        assert_eq!(width(Zoom::Twice), 240.0);
        assert_eq!(width(Zoom::Four), 480.0);
    }
}
