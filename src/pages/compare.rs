//! One group's copies against each other: the wipe, how each rule sees them,
//! and what to keep.

mod against;
mod facts;
mod keep;
mod picture;
mod table;
mod wipe;

use std::rc::Rc;

use dupe_core::{FileId, GroupId, rules::DecidedBy};
use nsh_core::prelude::*;

use self::{
    against::toolbar,
    facts::{Facts, Verdict},
    keep::keep,
    picture::{picture, stills_note},
    table::table,
    wipe::{Wipe, sharper},
};
use super::{back_button, back_keys, spacer};
use crate::{
    format,
    store::{Fate, Filter, GroupState, Page, Store, store},
    ui::*,
};

/// The width of the panel with the table of rules, for up to three copies.
const DETAILS_WIDTH: f32 = 440.0;
/// How much wider it gets for each copy more, up to [`DETAILS_MOST`].
const DETAILS_MORE: f32 = 104.0;
const DETAILS_MOST: f32 = 648.0;

/// The props of [`Compare`].
#[derive(Debug, Clone, PartialEq, Props)]
pub struct CompareProps {
    /// The group's index in the report. The page stays while it changes, so
    /// going through many groups keeps the zoom and the keyboard's place.
    pub group: Prop<u32>,
}

/// What the parts of the page share.
#[derive(Clone, Copy)]
struct Shown {
    store: Store,
    group: Memo<GroupId>,
    neighbours: Memo<Neighbours>,
    facts: Memo<Option<Rc<Facts>>>,
    verdict: Memo<Option<Rc<Verdict>>>,
    state: Memo<Option<GroupState>>,
    /// The copies on the left and on the right.
    pair: Memo<Option<(FileId, FileId)>>,
    /// The pair as the user set it, for one group.
    chosen: Signal<Option<(GroupId, FileId, FileId)>>,
    wipe: Wipe,
    /// The list of copies to compare against is open.
    choosing: Signal<bool>,
}

impl Shown {
    fn new(store: Store, group: Prop<u32>) -> Self {
        let group = computed(move || group.get() as usize);
        let neighbours = computed(move || {
            let filter = store.filter();
            Neighbours::of(&store.groups(filter), group.get(), filter)
        });
        let facts = computed(move || {
            let rules = store.setting(|s| s.rules.clone());
            let facts = store.report(|report| Facts::of(report, group.get(), &rules));
            let mut facts = facts.flatten()?;
            // A kept file may have lost its copy mark since the scan.
            facts.name_as(|id| store.path_of(id));
            Some(Rc::new(facts))
        });
        let verdict = computed(move || {
            let rules = store.setting(|s| s.rules.clone());
            let verdict = store.report(|report| Verdict::of(report, group.get(), &rules));
            verdict.flatten().map(Rc::new)
        });
        let state = computed(move || store.group(group.get()));
        let chosen = signal(None::<(GroupId, FileId, FileId)>);
        let pair = computed(move || {
            if let Some((of, left, right)) = chosen.get()
                && of == group.get()
            {
                return Some((left, right));
            }
            let facts = facts.get()?;
            let kept = state.with(|s| kept(s.as_ref()).first().copied());
            let left = kept.or(facts.items.first().map(|item| item.id))?;
            let right = facts.items.iter().find(|item| item.id != left)?;
            Some((left, right.id))
        });
        let pixels = computed(move || match (facts.get(), pair.get()) {
            (Some(facts), Some(pair)) => sharper(&facts, pair),
            _ => (1.0, 1.0),
        });
        Self {
            store,
            group,
            neighbours,
            facts,
            verdict,
            state,
            pair,
            chosen,
            wipe: Wipe::new(pixels),
            choosing: signal(false),
        }
    }

    /// Files of the group, in the page's order.
    fn files(&self) -> Vec<FileId> {
        self.facts.with(|facts| match facts {
            Some(facts) => facts.items.iter().map(|item| item.id).collect(),
            None => Vec::new(),
        })
    }

    /// Keeps `files`. The rules' own choice goes back to the rules. A copy
    /// picked while it is not on screen comes up on the left; nothing else moves.
    fn keep(&self, files: Vec<FileId>) {
        let group = self.group.get_untracked();
        if let Some((left, right)) = self.pair.get_untracked() {
            let left = match files[..] {
                [one] if one != left && one != right => one,
                _ => left,
            };
            self.chosen.set(Some((group, left, right)));
        }
        let ruled = self.verdict.with_untracked(|v| v.as_ref()?.choice);
        if files.len() == 1 && ruled == files.first().copied() {
            self.store.unpick(group);
        } else if !files.is_empty() {
            self.store.pick(group, files);
        }
    }

    /// The group cannot change: files of it moved, or are moving now.
    fn fixed(&self) -> bool {
        self.state.with(|s| s.as_ref().is_none_or(|s| s.settled))
            || self.store.moving().is_some()
            || self.store.restoring().is_some()
    }

    fn go(&self, group: Option<GroupId>) {
        if let Some(group) = group {
            batch(|| {
                self.wipe.recenter();
                self.chosen.set(None);
                self.choosing.set(false);
                self.store.go(Page::Compare(group));
            });
        }
    }
}

/// The files of a group that stay as it is decided now.
fn kept(state: Option<&GroupState>) -> Vec<FileId> {
    let files = state.map_or(&[][..], |s| &s.files);
    let stay = files
        .iter()
        .filter(|(_, fate)| matches!(fate, Fate::Keep { .. }));
    stay.map(|(id, _)| *id).collect()
}

/// The groups before and after this one, among those the review shows.
#[derive(Debug, Clone, PartialEq, Default)]
struct Neighbours {
    before: Option<GroupId>,
    after: Option<GroupId>,
    /// `3 of 8`, `2 left to pick`.
    place: SharedString,
}

impl Neighbours {
    fn of(groups: &[GroupId], group: GroupId, filter: Filter) -> Self {
        // A group that got its pick has left the filter's list.
        let at = groups.partition_point(|id| *id < group);
        let here = groups.get(at) == Some(&group);
        let count = |n: usize| format::count(n);
        Self {
            before: at.checked_sub(1).map(|at| groups[at]),
            after: groups.get(at + usize::from(here)).copied(),
            place: match (filter, here) {
                (Filter::NeedsPick, _) if groups.is_empty() => "None left to pick".into(),
                (Filter::NeedsPick, _) => format!("{} left to pick", count(groups.len())).into(),
                (_, true) => format!("{} of {}", count(at + 1), count(groups.len())).into(),
                (_, false) => SharedString::default(),
            },
        }
    }
}

/// One group's copies, side by side.
#[component]
pub fn Compare(props: CompareProps) -> impl IntoElement {
    let store = store();
    let shown = Shown::new(store, props.group);
    let neighbours = shown.neighbours;
    let back = move || shown.go(neighbours.with_untracked(|n| n.before));
    let next = move || shown.go(neighbours.with_untracked(|n| n.after));
    keys(shown, back, next);
    back_keys(store, move || !shown.choosing.get());
    let fact = move |read: fn(&Facts) -> SharedString| {
        move || {
            or_blank(
                shown
                    .facts
                    .with(|f| f.as_deref().map(read).unwrap_or_default()),
            )
        }
    };
    page(
        header_bar()
            .child(back_button(store, "All groups"))
            .child(title(fact(|f| f.title.clone())).min_w(px(90.0)))
            // The first to give way in a small window.
            .child(
                text(fact(|f| f.what.clone()))
                    .flex_shrink(20.0)
                    .min_w(px(0.0))
                    .truncate()
                    .text_color(muted),
            )
            .child(spacer())
            .child(text_if_any(
                move || neighbours.with(|n| n.place.clone()),
                |place| place.flex_none().text_color(muted).tabular_nums(),
            ))
            .child(
                view()
                    .flex_row()
                    .flex_none()
                    .gap(px(8.0))
                    .child(
                        button()
                            .label("Previous")
                            .shortcut("p")
                            .accessibility_label("Previous group")
                            .disabled(move || neighbours.with(|n| n.before.is_none()))
                            .on_press(back),
                    )
                    .child(
                        button()
                            .label("Next")
                            .shortcut("n")
                            .accessibility_label("Next group")
                            .disabled(move || neighbours.with(|n| n.after.is_none()))
                            .on_press(next),
                    ),
            ),
        view()
            .flex_1()
            .flex_row()
            .child(
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .px(px(24.0))
                    .py(px(20.0))
                    .gap(px(14.0))
                    .child(toolbar(shown))
                    .child(picture(shown))
                    .child(stills_note(shown)),
            )
            .child(details(shown)),
        None,
    )
}

/// The panel at the right.
fn details(shown: Shown) -> impl IntoElement {
    let width = move || {
        let copies = shown.files().len().max(3) - 3;
        let width = (DETAILS_WIDTH + copies as f32 * DETAILS_MORE).min(DETAILS_MOST);
        px(width * font_scale().max(1.0))
    };
    let heading = move || {
        let choice = shown.verdict.with(|v| v.as_ref().and_then(|v| v.choice));
        shown.state.with(|state| {
            let Some(state) = state else {
                return " ".into();
            };
            let kept = kept(Some(state));
            let overruled = state.by == Some(DecidedBy::You) && choice.is_some();
            facts::heading(state.by, kept.len(), state.files.len(), overruled)
        })
    };
    view()
        .w(width)
        // The pictures keep the larger part of a small window.
        .max_w(relative(0.46))
        .flex_none()
        .bg(panel)
        .border_l_1()
        .border_color(line)
        .child(
            scroll().flex_1().child(
                view()
                    .px(px(20.0))
                    .py(px(24.0))
                    .gap(px(28.0))
                    .child(
                        view()
                            .gap(px(12.0))
                            .child(
                                text(heading)
                                    .type_heading()
                                    .role(AccessibilityRole::Header)
                                    .accessibility_level(2)
                                    .accessibility_live_region(|| nsh_core::LiveRegion::Polite),
                            )
                            .child(table(shown))
                            .child(text_if_any(
                                move || {
                                    let said = |v: &Rc<Verdict>| v.explained.clone();
                                    let said = shown.verdict.with(|v| v.as_ref().map(said));
                                    said.unwrap_or_default()
                                },
                                |said| said.text_color(muted),
                            )),
                    )
                    .child(keep(shown)),
            ),
        )
}

/// The keys for going through many groups without the mouse. A focused
/// control's own keys come first.
fn keys(shown: Shown, back: impl Fn() + Copy + 'static, next: impl Fn() + Copy + 'static) {
    on_key("p", move |_| back());
    on_key("n", move |_| next());
    on_key("z", move |_| shown.wipe.cycle_zoom());
    // `1` keeps the first copy, and so on; `0` keeps all.
    for (at, key) in ["1", "2", "3", "4", "5", "6", "7", "8", "9"]
        .into_iter()
        .enumerate()
    {
        on_key(key, move |_| {
            if !untracked(|| shown.fixed())
                && let Some(file) = untracked(|| shown.files()).get(at)
            {
                shown.keep(vec![*file]);
            }
        });
    }
    on_key("0", move |_| {
        if !untracked(|| shown.fixed()) {
            shown.keep(untracked(|| shown.files()));
        }
    });
    let held = KeyOptions {
        repeat: true,
        ..KeyOptions::default()
    };
    for (key, by) in [("left", -1.0), ("right", 1.0)] {
        on_key_with(key, held, move |_| shown.wipe.nudge(by));
    }
    for (key, x, y) in [
        ("shift+left", -0.1, 0.0),
        ("shift+right", 0.1, 0.0),
        ("shift+up", 0.0, -0.1),
        ("shift+down", 0.0, 0.1),
    ] {
        on_key_with(key, held, move |_| shown.wipe.pan_by(x, y));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn neighbours_follow_the_filter() {
        let all = Neighbours::of(&[0, 1, 2], 1, Filter::All);
        assert_eq!((all.before, all.after), (Some(0), Some(2)));
        assert_eq!(&*all.place, "2 of 3");
        let last = Neighbours::of(&[0, 1, 2], 2, Filter::All);
        assert_eq!((last.before, last.after), (Some(1), None));
        // Picked, so it is no longer in the list it was opened from.
        let picked = Neighbours::of(&[3, 9], 5, Filter::NeedsPick);
        assert_eq!((picked.before, picked.after), (Some(3), Some(9)));
        assert_eq!(&*picked.place, "2 left to pick");
        let done = Neighbours::of(&[], 5, Filter::NeedsPick);
        assert_eq!((done.before, done.after), (None, None));
        assert_eq!(&*done.place, "None left to pick");
    }
}
