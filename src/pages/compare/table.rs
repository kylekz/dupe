//! The rules against the copies.

use nsh_core::prelude::*;

use super::{
    Shown,
    facts::{Cell, Facts, Item, Row, Verdict, Weight},
};
use crate::{format, ui::*};

/// The narrowest a copy's column gets before the table scrolls sideways.
const COLUMN: f32 = 98.0;
/// Room at the left of the columns for the winner's yellow, which reaches a
/// little out of its cell.
const BLEED: f32 = 8.0;
/// The most of a name the head of a column shows, over its three lines.
const NAME: usize = 32;

/// The table: rules stay at the left while many copies scroll sideways.
pub fn table(shown: Shown) -> impl IntoElement {
    dynamic(move || {
        let facts = shown.facts.get()?;
        let verdict = shown.verdict.get()?;
        Some(
            view()
                .flex_row()
                .type_small()
                .tabular_nums()
                .role(AccessibilityRole::Table)
                .label("How each rule sees the copies")
                .child(labels(&verdict))
                .child(columns(shown, &facts, &verdict)),
        )
    })
}

/// A row's height, the same at both sides of the split.
fn line_of(row: View, last: bool) -> View {
    row.min_h(px(41.0))
        .py(px(11.0))
        .when(!last, |row| row.border_b_1().border_color(line))
}

/// The first column. A screen reader hears each label with its row instead.
fn labels(verdict: &Verdict) -> View {
    let last = verdict.rows.len().saturating_sub(1);
    let rows = verdict.rows.iter().enumerate().map(|(at, row)| {
        let label = text(row.label.clone()).number_of_lines(1u32);
        let label = match row.decides {
            true => label.semibold(),
            false => label.medium().text_color(muted),
        };
        let turn = row.turn.clone();
        line_of(view(), at == last)
            .child(label)
            .when_some(turn, |v, turn| v.tooltip(hint(move || turn.clone())))
    });
    view()
        .flex_none()
        .w(move || px(96.0 * font_scale().max(1.0)))
        .accessibility_elements_hidden(true)
        .child(
            view()
                .flex_1()
                .justify_end()
                .pb(px(10.0))
                .border_b_1()
                .border_color(line)
                .child(text("Rule").medium().text_color(muted)),
        )
        .children(rows)
}

fn columns(shown: Shown, facts: &Facts, verdict: &Verdict) -> impl IntoElement {
    let copies = facts.items.len() as f32;
    let narrowest = move || copies * COLUMN * font_scale().max(1.0) + BLEED;
    let room = signal(0.0);
    let last = verdict.rows.len().saturating_sub(1);
    let head = view()
        .flex_row()
        .items_end()
        .pl(px(BLEED))
        .border_b_1()
        .border_color(line)
        .role(AccessibilityRole::Row)
        .children(facts.items.iter().map(name));
    let rows = verdict.rows.iter().enumerate().map(|(at, row)| {
        line_of(view(), at == last)
            .flex_row()
            .pl(px(BLEED))
            .accessible(true)
            .role(AccessibilityRole::Row)
            .label(spoken(row, facts))
            .children(
                row.cells
                    .iter()
                    .zip(facts.items.iter())
                    .map(|(value, item)| cell(shown, value, item)),
            )
    });
    scroll()
        .horizontal()
        .bounces(false)
        .flex_1()
        .min_w(px(0.0))
        .on_layout(move |frame: &Bounds<Points>| room.set(frame.size.width.0))
        .child(
            view()
                .w(move || px(room.get().max(narrowest())))
                .child(head)
                .children(rows),
        )
}

/// The head of a copy's column.
fn name(item: &Item) -> View {
    let full = SharedString::from(item.full_name());
    column()
        .pb(px(10.0))
        .role(AccessibilityRole::ColumnHeader)
        .child(
            text(format::shorten(&item.name, NAME))
                .semibold()
                .number_of_lines(3u32),
        )
        .tooltip(hint(move || full.clone()))
}

fn column() -> View {
    view().flex_1().min_w(px(0.0)).pr(px(8.0))
}

fn cell(shown: Shown, cell: &Cell, item: &Item) -> View {
    let value = text(cell.text.clone()).number_of_lines(1u32).max_w_full();
    let id = item.id;
    // Yellow is for what is kept: not when the user keeps another copy.
    let is_kept = move || {
        shown
            .state
            .with(|state| super::kept(state.as_ref()).contains(&id))
    };
    column().items_start().child(match cell.weight {
        Weight::Quiet => value.text_color(muted).into_element(),
        Weight::Plain => value.into_element(),
        Weight::Best => value.semibold().into_element(),
        Weight::Winner => view()
            .max_w_full()
            .px(px(6.0))
            .py(px(2.0))
            .mx(px(-6.0))
            .my(px(-2.0))
            .rounded(radius_badge)
            .style_with(move |s| {
                if is_kept() {
                    s.bg(crate::ui::keep).text_color(on_keep)
                } else {
                    s
                }
            })
            .child(value.font_weight(FontWeight::BOLD))
            .into_element(),
    })
}

/// A row as a screen reader says it.
fn spoken(row: &Row, facts: &Facts) -> SharedString {
    let mut said = row.label.to_string();
    for (cell, item) in row.cells.iter().zip(facts.items.iter()) {
        let best = match cell.weight {
            Weight::Best | Weight::Winner => ", best",
            _ => "",
        };
        said += &format!(". {}: {}{best}", item.full_name(), cell.text);
    }
    if let Some(turn) = &row.turn {
        said += &format!(". {turn}");
    }
    said.into()
}
