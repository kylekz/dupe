//! "Keep the copy with": the rules in their order, those not in use, and
//! what happens to the kept name.

use dupe_core::rules::Rule;
use nsh_core::{element::Cursor, prelude::*};

use super::folders::{folder_label, folders_popover};
use crate::{format, store::Store, ui::*};

/// What a rule is called, here and in the strips it decides.
pub fn rule_name(rule: Rule) -> &'static str {
    match rule {
        Rule::Resolution => "Higher resolution",
        Rule::Metadata => "Original metadata",
        Rule::Format => "Better format",
        Rule::Size => "Larger file",
        Rule::CleanName => "Clean filename",
        Rule::PreferredFolder => "Preferred folder",
        Rule::Older => "Older file",
    }
}

/// What it looks at.
fn rule_note(store: Store, rule: Rule) -> SharedString {
    match rule {
        Rule::Resolution => "Most pixels wins".into(),
        Rule::Metadata => "Date, camera, location".into(),
        Rule::Format => "RAW, HEIC, PNG, JPEG".into(),
        Rule::Size => "Within the same format".into(),
        Rule::CleanName => "No “(1)” or “- Copy”".into(),
        Rule::PreferredFolder => {
            let folders = store.setting(|s| s.rules.preferred_folders.clone());
            let names: Vec<_> = folders.iter().map(|f| folder_label(store, f)).collect();
            match names.len() {
                0 => "No folder chosen yet".into(),
                1..=3 => names.join(", ").into(),
                n => format!("{}, and {} more", names[..2].join(", "), n - 2).into(),
            }
        }
        Rule::Older => "Earliest date on disk".into(),
    }
}

/// A line of the panel. All are rows of one list, so a rule that comes into
/// use keeps its switch, and the keyboard's focus stays on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Line {
    Rule(Rule),
    /// No rule is in use.
    None,
    /// "Not in use", above the others.
    Rest,
}

/// Where a dragged rule would land.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Landing {
    Before(Rule),
    After(Rule),
    /// Among those not in use.
    Out,
}

/// The panel at the left of the review, `width` wide.
pub fn rules_panel(store: Store, width: Memo<f32>) -> impl IntoElement {
    let lines = computed(move || {
        let order = store.setting(|s| s.rules.order.clone());
        let mut lines: Vec<_> = order.iter().copied().map(Line::Rule).collect();
        if order.is_empty() {
            lines.push(Line::None);
        }
        let rest = Rule::ALL.into_iter().filter(|r| !order.contains(r));
        let rest: Vec<_> = rest.map(Line::Rule).collect();
        if !rest.is_empty() {
            lines.push(Line::Rest);
            lines.extend(rest);
        }
        lines
    });
    let landing = signal(None::<Landing>);
    scroll()
        .w(move || px(width.get()))
        .flex_none()
        .bg(panel)
        .border_r_1()
        .border_color(line)
        .child(
            view()
                .pt(px(22.0))
                .px(px(20.0))
                .pb(px(24.0))
                .type_body()
                .text_color(ink)
                .child(
                    text("Keep the copy with")
                        .type_heading()
                        .role(AccessibilityRole::Header)
                        .accessibility_level(2),
                )
                .child(
                    text("The first rule that separates the copies decides. Ties go to the next one.")
                        .type_small()
                        .text_color(muted)
                        .mt(px(4.0))
                        .mb(px(20.0)),
                )
                .child(view().h(px(1.0)).bg(line))
                .child(each(
                    lines,
                    |l| *l,
                    move |l, _| match l.get_untracked() {
                        Line::Rule(rule) => rule_row(store, rule, landing).into_element(),
                        Line::None => text("No rule is in use, so every group needs your pick.")
                            .type_caption()
                            .text_color(muted)
                            .py(px(12.0))
                            .into_element(),
                        Line::Rest => rest_heading(store, landing).into_element(),
                    },
                ))
                .child(tidy_row(store)),
        )
}

fn rest_heading(store: Store, landing: Signal<Option<Landing>>) -> impl IntoElement {
    drop_target(store, landing, |_| Some(Landing::Out), view())
        .pt(px(20.0))
        .child(
            text("Not in use")
                .type_small()
                .semibold()
                .text_color(muted)
                .role(AccessibilityRole::Header)
                .accessibility_level(3),
        )
}

/// Makes `target` take a dragged rule: `place` tells where it lands from
/// whether the pointer is in the lower half.
fn drop_target(
    store: Store,
    landing: Signal<Option<Landing>>,
    place: impl Fn(bool) -> Option<Landing> + Copy + 'static,
    target: View,
) -> View {
    let of = move |e: &DragEvent| place(e.position.y.0 > e.size.height.0 / 2.0);
    target
        .can_drop(|value: &DragValue| value.downcast_ref::<Rule>().is_some())
        .on_drag_over(move |e: &DragEvent| {
            let next = of(e);
            if landing.get_untracked() != next {
                landing.set(next);
            }
        })
        .on_drag_leave(move |_: &DragEvent| landing.set(None))
        .on_drop(move |e: &DragEvent| {
            landing.set(None);
            if let (Some(rule), Some(to)) = (e.value.downcast_ref::<Rule>(), of(e)) {
                land(store, *rule, to);
            }
        })
}

/// Puts `rule` where it was dropped.
fn land(store: Store, rule: Rule, to: Landing) {
    store.change(|s| {
        let order = &mut s.rules.order;
        let (other, after) = match to {
            Landing::Before(other) => (other, 0),
            Landing::After(other) => (other, 1),
            Landing::Out => return order.retain(|r| *r != rule),
        };
        if other == rule {
            return;
        }
        order.retain(|r| *r != rule);
        if let Some(at) = order.iter().position(|r| *r == other) {
            order.insert(at + after, rule);
        }
    });
    say_place(store, rule);
}

/// Tells a screen reader where a rule went.
fn say_place(store: Store, rule: Rule) {
    let order = untracked(|| store.setting(|s| s.rules.order.clone()));
    let name = rule_name(rule);
    announce_for_accessibility(match order.iter().position(|r| *r == rule) {
        Some(at) => format!("{name}, number {} of {}", at + 1, order.len()),
        None => format!("{name}, not in use"),
    });
}

fn rule_row(store: Store, rule: Rule, landing: Signal<Option<Landing>>) -> impl IntoElement {
    let place = computed(move || store.setting(|s| s.rules.order.iter().position(|r| *r == rule)));
    let used = computed(move || place.get().is_some());
    let last = move || store.setting(|s| s.rules.order.last() == Some(&rule));
    let name = rule_name(rule);
    let target = move |lower: bool| {
        Some(match (untracked(|| used.get()), lower) {
            (false, _) => Landing::Out,
            (true, false) => Landing::Before(rule),
            (true, true) => Landing::After(rule),
        })
    };
    let mark = move |at: Landing| {
        when(
            move || landing.get() == Some(at),
            move || {
                view()
                    .absolute()
                    .left_0()
                    .right_0()
                    .h(px(3.0))
                    .rounded(px(1.5))
                    .bg(primary)
                    .pointer_events(PointerEvents::None)
                    .map(|v| match at {
                        Landing::Before(_) => v.top(px(-2.0)),
                        _ => v.bottom(px(-2.0)),
                    })
            },
        )
    };
    let words = view()
        .flex_1()
        .min_w(px(0.0))
        .gap(px(1.0))
        .child(text(name).style_with(move |s| {
            s.font_weight(if used.get() {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::MEDIUM
            })
        }))
        .child(
            text(move || rule_note(store, rule))
                .type_caption()
                .text_color(muted),
        )
        .child(when(used, move || {
            text(move || match store.decided_by(rule) {
                0 => "Decides nothing here".to_owned(),
                n => format!("Decides {}", format::plural(n, "group")),
            })
            .type_caption()
            .semibold()
        }));
    let words = if rule == Rule::PreferredFolder {
        words.child(
            view()
                .mt(px(5.0))
                .items_start()
                .child(folders_popover(store)),
        )
    } else {
        words
    };
    drop_target(store, landing, target, view())
        .relative()
        .flex_row()
        .gap(px(10.0))
        .style_with(move |s| {
            if used.get() {
                s.items_start().py(px(9.0)).border_b_1().border_color(line)
            } else {
                s.items_center().pt(px(6.0)).pb(px(6.0)).mt(px(4.0))
            }
        })
        .cursor(Cursor::Grab)
        .app_class(Some("data-dragging:opacity-40".into()))
        .drag_value(DragValue::new(rule))
        .drag_preview(
            text(name)
                .style_with(overlay_surface)
                .semibold()
                .px(px(12.0))
                .py(px(8.0)),
        )
        .child(when(used, move || {
            text(move || (place.get().unwrap_or(0) + 1).to_string())
                .w(px(18.0))
                .flex_none()
                .text_size(px(15.0))
                .line_height(px(19.0))
                .font_weight(FontWeight::BOLD)
        }))
        .child(words)
        .child(
            view()
                .flex_row()
                .flex_none()
                .items_center()
                .gap(px(2.0))
                .child(when(used, move || movers(store, rule, place, last)))
                .child(
                    switch()
                        .label(name)
                        .checked(used)
                        .on_change(move |on: &bool| store.use_rule(rule, *on)),
                ),
        )
        .child(mark(Landing::Before(rule)))
        .child(mark(Landing::After(rule)))
}

/// The up and down buttons of a rule in use.
fn movers(
    store: Store,
    rule: Rule,
    place: Memo<Option<usize>>,
    last: impl Fn() -> bool + Copy + 'static,
) -> impl IntoElement {
    let (both, up, down) = (element_ref(), element_ref(), element_ref());
    let first = move || place.get() == Some(0);
    // At an end of the list the button pressed goes out. Someone on the
    // keyboard is handed the other one.
    let focused = stored(false);
    both.on_focus_in(move || {
        focused.replace(true);
    });
    both.on_focus_out(move || {
        focused.replace(false);
    });
    let step = move |by: isize| {
        let Some(at) = place.get_untracked() else {
            return;
        };
        store.move_rule(rule, at.saturating_add_signed(by));
        say_place(store, rule);
        if focused.get() {
            if untracked(first) {
                down.focus();
            } else if untracked(last) {
                up.focus();
            }
        }
    };
    let name = rule_name(rule);
    view()
        .flex_row()
        .element_ref(&both)
        .gap(px(2.0))
        .mr(px(6.0))
        .child(
            icon_button()
                .icon(IconName::ChevronUp)
                .label(format!("Move {name} up"))
                .quiet(true)
                .disabled(first)
                .element_ref(&up)
                .on_press(move || step(-1)),
        )
        .child(
            icon_button()
                .icon(IconName::ChevronDown)
                .label(format!("Move {name} down"))
                .quiet(true)
                .disabled(last)
                .element_ref(&down)
                .on_press(move || step(1)),
        )
}

fn tidy_row(store: Store) -> impl IntoElement {
    const NAME: &str = "Tidy the kept name";
    view()
        .flex_row()
        .items_center()
        .gap(px(10.0))
        .mt(px(20.0))
        .pt(px(16.0))
        .border_t_1()
        .border_color(line)
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .gap(px(1.0))
                .child(text(NAME).semibold())
                .child(
                    text("Drops “(1)” or “- Copy” from the file that stays, when the plain name is free")
                        .type_caption()
                        .text_color(muted),
                ),
        )
        .child(
            switch()
                .label(NAME)
                .checked(move || store.setting(|s| s.rules.tidy_names))
                .on_change(move |on: &bool| {
                    let on = *on;
                    store.change(|s| s.rules.tidy_names = on);
                }),
        )
}
