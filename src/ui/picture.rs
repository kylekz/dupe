//! Pictures: thumbnails, the ring around the kept one, and the labels over them.

use nsh_core::{
    canvas::{LineCap, Path, svg_path},
    element::Painter,
    prelude::*,
};

use super::{icon::*, tokens::*};

/// The props of [`Thumb`].
#[derive(Debug, Clone, PartialEq, Props)]
pub struct ThumbProps {
    /// The preview's file. `None` while it is being made, or when `failed`.
    pub src: Prop<Option<SharedString>>,
    /// There is no preview: dupe cannot show this file.
    #[prop(default)]
    pub failed: Prop<bool>,
    /// What stands in for a picture that cannot be shown: the format ("RAW").
    pub fallback: Prop<Option<SharedString>>,
    /// It is a video (its stand-in is a film strip).
    #[prop(default)]
    pub video: Prop<bool>,
    /// Gray and faded: this file goes to the trash folder. Full color comes
    /// back while the pointer is on the `group` around it.
    #[prop(default)]
    pub dimmed: Prop<bool>,
    /// Shows all of the picture instead of filling the box with it.
    #[prop(default)]
    pub contain: Prop<bool>,
}

/// A picture with rounded corners. Give it a size, and its labels
/// ([`badge`]) and [`KeepRing`] as siblings in a `relative()` box.
#[component]
pub fn Thumb(props: ThumbProps, _cx: Scope<NoEvent>) -> impl IntoElement {
    // The file that did not load: another one gets its own try.
    let broken = signal(None::<SharedString>);
    let given = computed(move || props.src.get().filter(|_| !props.failed.get()));
    let shown = computed(move || given.get().filter(|_| given.get() != broken.get()));
    // Asked only while nothing is shown: then a file that is given did not load.
    let missing = move || props.failed.get() || given.with(Option::is_some);
    view()
        .overflow_hidden()
        .rounded(radius_picture)
        .bg(strip_slot)
        .accessibility_elements_hidden(true)
        .child(
            when(
                move || shown.with(Option::is_some),
                move || {
                    image(move || {
                        nsh_core::element::ImageSrc::from(shown.get().unwrap_or_default())
                    })
                    .size_full()
                    .object_fit(move || {
                        if props.contain.get() {
                            ResizeMode::Contain
                        } else {
                            ResizeMode::Cover
                        }
                    })
                    .fade_duration(move || if reduce_motion() { 0.0 } else { INSTANT })
                    .on_error(move |_: &str| broken.set(given.get_untracked()))
                    .style_with(move |s| {
                        if props.dimmed.get() {
                            s.opacity(0.6)
                                .grayscale(1.0)
                                .group_hover(|s| s.opacity(1.0).grayscale(0.0))
                        } else {
                            s
                        }
                    })
                },
            )
            .otherwise(move || {
                when(missing, move || {
                    view()
                        .size_full()
                        .items_center()
                        .justify_center()
                        .gap(px(4.0))
                        .text_color(strip_muted)
                        .child(dynamic(move || {
                            let name = if props.video.get() {
                                IconName::Film
                            } else {
                                IconName::PictureOff
                            };
                            icon(name, 22.0)
                        }))
                        .child(when(
                            move || props.fallback.with(Option::is_some),
                            move || {
                                text(move || props.fallback.get().unwrap_or_default())
                                    .type_caption()
                                    .medium()
                            },
                        ))
                })
            }),
        )
}

/// The size of the box the ring was drawn for.
const RING: (f32, f32) = (188.0, 125.0);
/// How far the ring reaches past the picture, on each side.
const RING_OUT: (f32, f32) = (6.0, 5.0);
const RING_LENGTH: f32 = 760.0;
const RING_PATH: &str = "M24 5C70 0 128 2 170 5C186 8 188 30 186 62C187 95 186 115 167 120C120 126 60 124 19 120C4 117 1 96 3 60C2 27 4 9 30 4C54 0 82 2 106 8";

/// The props of [`KeepRing`].
#[derive(Debug, Clone, PartialEq, Props)]
pub struct KeepRingProps {
    /// Already there: it does not draw itself in (a picture scrolled back
    /// into view). Read once.
    #[prop(default)]
    pub still: Prop<bool>,
}

/// The yellow ring around the picture that is kept, drawn as if by hand.
/// Put it over the picture in a `relative()` box; it fills the box and
/// reaches a little past it, so nothing around may clip.
#[component]
pub fn KeepRing(props: KeepRingProps, _cx: Scope<NoEvent>) -> impl IntoElement {
    let still = props.still.get_untracked() || untracked(reduce_motion);
    let offset = animated_value(if still { 0.0 } else { RING_LENGTH });
    let area = signal(Size::<Points>::default());
    let path: Path = svg_path(RING_PATH);
    // Starts once it has a size, so the first stroke is not lost.
    let started = stored(still);
    effect(move || {
        if area.get().width.0 > 0.0 && !started.replace(true) {
            offset.timing(0.0, DRAW, Easing::EaseOut);
        }
    });
    canvas(move || {
        let area = area.get();
        Painter::new()
            .scale(area.width.0 / RING.0, area.height.0 / RING.1)
            .line_width(px(3.6))
            .line_cap(LineCap::Round)
            .line_dash(&[px(RING_LENGTH), px(RING_LENGTH)])
            .line_dash_offset(&offset)
            .stroke_color(keep().light)
            .stroke_path(&path)
    })
    .absolute()
    .left(px(-RING_OUT.0))
    .right(px(-RING_OUT.0))
    .top(px(-RING_OUT.1))
    .bottom(px(-RING_OUT.1))
    .pointer_events(PointerEvents::None)
    .accessibility_elements_hidden(true)
    .on_layout(move |e: &Bounds<Points>| area.set(e.size))
}

/// What a label over a picture says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BadgeKind {
    /// "Keep", yellow.
    Keep,
    /// "Trash".
    Trash,
    /// A video's length.
    Time,
}

/// A label over a picture. Place it: `.absolute().left(px(7.0)).bottom(px(8.0))`.
pub fn badge(kind: BadgeKind, label: impl IntoReactive<SharedString>) -> View {
    let base = view()
        .flex_row()
        .items_center()
        .rounded(radius_badge)
        .type_caption()
        .py(px(2.0));
    match kind {
        BadgeKind::Keep => base
            .px(px(7.0))
            .bg(keep)
            .text_color(on_keep)
            .font_weight(FontWeight::BOLD)
            .child(text(label)),
        BadgeKind::Trash => base
            .px(px(7.0))
            .bg(badge_ground)
            .text_color(on_badge)
            .medium()
            .child(text(label)),
        BadgeKind::Time => base
            .px(px(6.0))
            .gap(px(4.0))
            .bg(badge_ground)
            .text_color(handle)
            .text_size(px(12.0))
            .tabular_nums()
            .child(icon(IconName::Play, 10.0))
            .child(text(label)),
    }
}
