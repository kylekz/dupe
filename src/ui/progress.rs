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
    let unknown = move || props.value.get().is_none();
    base::progress()
        .value(move || props.value.get().unwrap_or(0.0) * 100.0)
        .indeterminate(unknown)
        .accessibility_label(move || Some(props.label.get()))
        .w_full()
        .track_style(|s| {
            s.h(px(10.0))
                .rounded(radius_strip)
                .bg(line)
                .overflow_hidden()
        })
        .indicator_style(|s| s.h_full().rounded(radius_strip).bg(primary))
}
