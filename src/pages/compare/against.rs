//! What to compare the copy on the left with, and the zoom.

use dupe_core::FileId;
use nsh_base as base;
use nsh_core::prelude::*;

use super::{Shown, facts::Item, wipe::Zoom};
use crate::{format, ui::*};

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
