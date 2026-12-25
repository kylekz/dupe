use nsh_base as base;
use nsh_core::prelude::*;

use super::tokens::*;

/// The props of [`Progress`].
#[derive(Debug, Clone, PartialEq, Props)]
pub struct ProgressProps {
    /// 0 to 1; `None` while the end is not known.
    pub value: Prop<Option<f32>>,
    /// What is in progress, for screen readers.
    pub label: Prop<SharedString>,
}

/// A progress bar, 10 tall and as wide as its place.
#[component]
pub fn Progress(props: ProgressProps, _cx: Scope<NoEvent>) -> impl IntoElement {
    let unknown = computed(move || props.value.get().is_none());
    base::progress()
        .value(move || props.value.get().unwrap_or(0.0) * 100.0)
        .indeterminate(unknown)
        .accessibility_label(move || Some(props.label.get()))
        .relative()
        .w_full()
        .track_style(|s| {
            s.h(px(10.0))
                .rounded(radius_strip)
                .bg(line)
                .overflow_hidden()
        })
        .indicator_style(move |s| {
            s.h_full()
                .rounded(radius_strip)
                .bg(primary)
                .opacity(move || if unknown.get() { 0.0_f32 } else { 1.0 })
        })
        .child(when(unknown, sliding))
}

/// The share of the bar that slides along it while the end is not known.
const SLIDER: f32 = 0.3;

/// A segment sliding along the bar; at rest in its middle with reduced motion.
#[component]
fn Sliding() -> impl IntoElement {
    let width = signal(px(0.0));
    let at = animated_value(0.0);
    let running = stored(None::<Animation>);
    effect(move || {
        let width = width.get().0;
        if let Some(old) = running.replace(None) {
            old.stop();
        }
        if reduce_motion() {
            at.set(width * (1.0 - SLIDER) / 2.0);
        } else if width > 0.0 {
            let slide = Animation::timing(
                &at,
                width,
                Timing {
                    duration_ms: 1400.0,
                    easing: Easing::EaseInOut,
                    ..Timing::default()
                },
            );
            at.set(-width * SLIDER);
            let slide = slide.looped(None);
            slide.start();
            running.replace(Some(slide));
        }
    });
    view()
        .absolute()
        .inset_0()
        .overflow_hidden()
        .rounded(radius_strip)
        .on_layout(move |bounds: &Bounds<Points>| width.set(bounds.size.width))
        .child(
            view()
                .h_full()
                .w(relative(SLIDER))
                .rounded(radius_strip)
                .bg(primary)
                .bind_translate_x(&at),
        )
}
