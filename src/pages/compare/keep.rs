//! What to keep of the group.

use std::rc::Rc;

use dupe_core::{FileId, GroupId, rules::DecidedBy};
use nsh_core::prelude::*;

use super::{Shown, facts};
use crate::{store::Fate, ui::*};

/// One copy's row.
#[derive(Debug, Clone, PartialEq)]
struct Choice {
    id: FileId,
    label: SharedString,
    note: SharedString,
    kept: bool,
}

/// The copies to keep: one of them, all, or several.
pub fn keep(shown: Shown) -> impl IntoElement {
    let ids = computed(move || Rc::<[FileId]>::from(shown.files()));
    let options = computed(move || options(shown));
    let kept = computed(move || {
        let kept: Vec<_> = options.with(|o| o.iter().filter(|o| o.kept).map(|o| o.id).collect());
        Rc::<[FileId]>::from(kept)
    });
    let total = move || ids.with(|ids| ids.len());
    // Asked for by its button, or the pick needs it already.
    let asked = signal(None::<GroupId>);
    let several = computed(move || {
        let some = kept.with(|kept| (2..total()).contains(&kept.len()));
        some || (total() > 2 && asked.get() == Some(shown.group.get()))
    });
    let fixed = computed(move || shown.fixed());
    let option = move |id: FileId| {
        computed(move || {
            let all = options.get();
            all.iter().find(|option| option.id == id).cloned()
        })
    };
    let toggle = move |id: FileId, on: bool| {
        let now = kept.get_untracked();
        let next = ids.get_untracked();
        let next = next.iter().filter(|other| match **other == id {
            true => on,
            false => now.contains(other),
        });
        // As a pick, even of the rules' own choice: more boxes may follow.
        let next: Vec<_> = next.copied().collect();
        if !next.is_empty() {
            shown.store.pick(shown.group.get_untracked(), next);
        }
    };
    let one = move || {
        dynamic(move || {
            let ids = ids.get();
            let many = ids.len();
            radio_group("Keep")
                .children(ids.iter().map(|id| {
                    let id = *id;
                    let option = option(id);
                    row(radio()
                        .items_center()
                        .gap(px(12.0))
                        .label(read(option, |o| o.label.clone()))
                        .note(move || Some(read(option, |o| o.note.clone())()))
                        .checked(move || {
                            option.with(|o| o.as_ref().is_some_and(|o| o.kept))
                                && kept.with(|kept| kept.len()) == 1
                        })
                        .disabled(fixed)
                        .on_select(move || shown.keep(vec![id])))
                }))
                .child(row(radio()
                    .items_center()
                    .gap(px(12.0))
                    .label(facts::all_of(many))
                    .note("Nothing in this group moves")
                    .checked(move || kept.with(|kept| kept.len()) == many)
                    .disabled(fixed)
                    .on_select(move || shown.keep(untracked(|| shown.files())))))
        })
    };
    let some = move || {
        dynamic(move || {
            let ids = ids.get();
            view().children(ids.iter().map(|id| {
                let id = *id;
                let option = option(id);
                let on = move || option.with(|o| o.as_ref().is_some_and(|o| o.kept));
                row(checkbox()
                    .self_stretch()
                    .gap(px(12.0))
                    .label(read(option, |o| o.label.clone()))
                    .note(move || Some(read(option, |o| o.note.clone())()))
                    .checked(on)
                    // One copy always stays.
                    .disabled(move || fixed.get() || (on() && kept.with(|k| k.len()) == 1))
                    .on_change(move |on: &bool| toggle(id, *on)))
            }))
        })
    };
    let by_you = move || {
        shown
            .state
            .with(|s| s.as_ref().and_then(|s| s.by) == Some(DecidedBy::You))
    };
    view()
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(8.0))
                .min_h(px(26.0))
                .mb(px(8.0))
                .child(
                    text("Keep")
                        .type_heading()
                        .flex_1()
                        .role(AccessibilityRole::Header)
                        .accessibility_level(2),
                )
                .child(when(
                    move || by_you() && !fixed.get(),
                    move || {
                        button()
                            .label("Back to the rules")
                            .size(ButtonSize::XSmall)
                            .on_press(move || {
                                asked.set(None);
                                shown.store.unpick(shown.group.get_untracked());
                            })
                    },
                ))
                .child(when(
                    move || total() > 2 && !fixed.get(),
                    move || {
                        button()
                            .label(move || {
                                if several.get() {
                                    "Keep one"
                                } else {
                                    "Keep several"
                                }
                            })
                            .size(ButtonSize::XSmall)
                            .on_press(move || {
                                if !several.get_untracked() {
                                    asked.set(Some(shown.group.get_untracked()));
                                    return;
                                }
                                asked.set(None);
                                let now = kept.get_untracked();
                                if now.len() > 1 {
                                    shown.keep(vec![now[0]]);
                                }
                            })
                    },
                )),
        )
        .child(when(move || several.get(), some).otherwise(one))
        .child(
            view().border_t_1().border_color(line).pt(px(12.0)).child(
                text(move || footnote(shown, total()))
                    .type_small()
                    .text_color(muted),
            ),
        )
}

fn row(option: impl IntoElement) -> View {
    view()
        .min_h(px(44.0))
        .py(px(4.0))
        .justify_center()
        .border_t_1()
        .border_color(line)
        .child(option)
}

fn read(
    option: Memo<Option<Choice>>,
    read: fn(&Choice) -> SharedString,
) -> impl Fn() -> SharedString + 'static {
    move || or_blank(option.with(|o| o.as_ref().map(read).unwrap_or_default()))
}

/// Why nothing can be chosen, or the keys that choose.
fn footnote(shown: Shown, copies: usize) -> SharedString {
    let settled = shown.state.with(|s| s.as_ref().is_some_and(|s| s.settled));
    if settled {
        return "The other copies are in the trash folder. Restore them there to choose again."
            .into();
    }
    let numbers = if copies == 2 {
        "1 and 2".into()
    } else {
        format!("1 to {}", copies.min(9))
    };
    let all = facts::all_of(copies).to_lowercase();
    format!("Keys: {numbers} keep one copy, 0 keeps {all}, N and P change the group, Z zooms.")
        .into()
}

fn options(shown: Shown) -> Rc<[Choice]> {
    let (Some(facts), Some(state)) = (shown.facts.get(), shown.state.get()) else {
        return Rc::new([]);
    };
    let choice = shown.verdict.with(|v| v.as_ref().and_then(|v| v.choice));
    let first_kept = super::kept(Some(&state)).first().copied();
    let measure = choice.or(first_kept);
    let store = shown.store;
    let options = facts.items.iter().map(|item| {
        let fate = state.files.iter().find(|(id, _)| *id == item.id);
        let fate = fate.map(|(_, fate)| fate);
        let mut notes = Vec::new();
        if item.namesake {
            notes.push(format!("In {}", item.folder));
        }
        if fate == Some(&Fate::Gone) {
            notes.push("In the trash folder".into());
        } else if choice == Some(item.id) {
            notes.push("Picked by your rules".into());
        } else {
            let difference = measure.filter(|other| *other != item.id).and_then(|other| {
                store.report(|r| {
                    Some(facts::difference(
                        r.files.get(item.id)?,
                        r.files.get(other)?,
                    ))
                })?
            });
            notes.extend(difference.filter(|text| !text.is_empty()));
        }
        if let Some(Fate::Keep { rename: Some(name) }) = fate {
            notes.push(format!("Becomes {name}"));
        }
        if notes.is_empty() {
            notes.push(format!("In {}", item.folder));
        }
        Choice {
            id: item.id,
            label: item.name.clone(),
            note: notes.join(". ").into(),
            kept: matches!(fate, Some(Fate::Keep { .. })),
        }
    });
    options.collect()
}
