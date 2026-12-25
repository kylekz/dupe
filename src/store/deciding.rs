//! What the scan found, and what the rules and the user's picks make of it.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use dupe_core::{
    FileId, GroupId, MatchLevel, MediaFile, MediaKind, ScanReport,
    folders::folder_ties,
    rules::{Outcome, Rule},
};
use nsh_core::prelude::*;

use super::{Fate, Filter, GroupState, Planned, Preview, Shared, Store, thumbs::Picture};

impl Store {
    /// Puts `rule` in use, last, or out of use.
    pub fn use_rule(&self, rule: Rule, on: bool) {
        self.change(|s| {
            s.rules.order.retain(|r| *r != rule);
            if on {
                s.rules.order.push(rule);
            }
        });
    }

    /// Moves `rule` to place `to` (0 is asked first).
    pub fn move_rule(&self, rule: Rule, to: usize) {
        self.change(|s| {
            let order = &mut s.rules.order;
            if let Some(from) = order.iter().position(|r| *r == rule) {
                order.remove(from);
                order.insert(to.min(order.len()), rule);
            }
        });
    }

    /// How many groups `rule` decides now.
    pub fn decided_by(&self, rule: Rule) -> usize {
        self.planned
            .with(|p| p.decided.get(&rule).copied().unwrap_or(0))
    }

    pub fn has_report(&self) -> bool {
        self.report.with(Option::is_some)
    }

    /// One value of the scan's report (tracked); `None` before a scan ends.
    pub fn report<T>(&self, read: impl FnOnce(&ScanReport) -> T) -> Option<T> {
        self.report.with(|r| r.as_deref().map(read))
    }

    /// One value of a file (tracked). Its `path` is where the scan found
    /// it: [`path_of`](Self::path_of) knows of a new name.
    pub fn file<T>(&self, file: FileId, read: impl FnOnce(&MediaFile) -> T) -> Option<T> {
        self.report(|r| r.files.get(file).map(read)).flatten()
    }

    /// Where a file is now, a kept one under its new name.
    pub fn path_of(&self, file: FileId) -> Option<PathBuf> {
        self.done
            .with(|d| d.renamed.get(&file).cloned())
            .or_else(|| self.file(file, |f| f.path.clone()))
    }

    /// A preview at most `max_side` wide or tall (tracked: it comes when it is made).
    pub fn preview(&self, file: FileId, max_side: u32) -> Preview {
        match self.file(file, |f| f.path.clone()) {
            Some(path) => self.previews.get(Picture::Scanned(file, path), max_side),
            None => Preview::Failed,
        }
    }

    /// A preview of any picture or video: one a running scan names, or one
    /// in a trash folder. A path not absolute is one in the scanned folder.
    pub fn preview_of(&self, path: &Path, max_side: u32) -> Preview {
        let path = self.folder.with_untracked(|root| root.join(path));
        self.previews.get(Picture::At(path), max_side)
    }

    /// Makes the plan again, in the background: the engine may look at the disk.
    pub(super) fn replan(&self) {
        let Some(report) = self.report.get_untracked() else {
            return;
        };
        let asked = self.plan_asked.get_untracked() + 1;
        self.plan_asked.set(asked);
        let engine = self.engine();
        let rules = self.settings.with_untracked(|s| s.rules.clone());
        let picks = self.picks.get_untracked();
        let done = self.done.get_untracked();
        let this = *self;
        self.task(async move {
            let planned = blocking(move || {
                let mut planned = Planned::new(engine.plan(&report, &rules, &picks), &report, &done);
                planned.ties = folder_ties(&report, &rules, &planned.plan.outcomes);
                planned
            })
            .await;
            // A newer change has its own plan coming.
            if this.plan_asked.get_untracked() != asked {
                return;
            }
            match planned {
                Ok(planned) => batch(|| {
                    this.planned.set(Shared::new(planned));
                    this.planned_for.set(asked);
                }),
                Err(error) => {
                    log::error!("plan: {error}");
                    this.say("The rules could not be applied because of a fault in Dupe. Nothing was moved.");
                }
            }
        });
    }

    /// One value of the plan (tracked).
    pub fn plan<T>(&self, read: impl FnOnce(&Planned) -> T) -> T {
        self.planned.with(|p| read(p))
    }

    /// The plan is of the rules and picks as they are now: only then may files move.
    pub fn is_planned(&self) -> bool {
        self.plan_asked.get() == self.planned_for.get()
    }

    /// A group as it is decided now. Read it in a `computed`, so a card
    /// changes only when its own group does.
    pub fn group(&self, group: GroupId) -> Option<GroupState> {
        let files = self.report(|r| r.groups.get(group).map(|g| g.files.clone()))??;
        let done = self.done.get();
        let settled = done.settled.contains_key(&group);
        self.planned.with(|p| {
            let (by, kept) = match p.plan.outcomes.get(group) {
                Some(Outcome::Keep { files, by }) => (Some(*by), files.as_slice()),
                _ => (None, &[][..]),
            };
            let files = files
                .into_iter()
                .map(|file| {
                    let fate = if done.gone.contains_key(&file) {
                        Fate::Gone
                    } else if by.is_none() {
                        Fate::Undecided
                    } else if kept.contains(&file) {
                        Fate::Keep {
                            rename: p.renames.get(&file).cloned(),
                        }
                    } else {
                        Fate::Trash
                    };
                    (file, fate)
                })
                .collect();
            Some(GroupState { by, files, settled })
        })
    }

    /// Keeps `files` of `group`, whatever the rules say. A settled group stays as it is.
    pub fn pick(&self, group: GroupId, files: Vec<FileId>) {
        self.set_pick(group, Some(files));
    }

    /// Gives `group` back to the rules.
    pub fn unpick(&self, group: GroupId) {
        self.set_pick(group, None);
    }

    fn set_pick(&self, group: GroupId, files: Option<Vec<FileId>>) {
        if self.is_moving_untracked()
            || self.done.with_untracked(|d| d.settled.contains_key(&group))
        {
            return;
        }
        let mut picks = self.picks.with_untracked(|p| (**p).clone());
        let changed = match &files {
            Some(files) => picks.insert(group, files.clone()).as_ref() != Some(files),
            None => picks.remove(&group).is_some(),
        };
        if changed {
            batch(|| {
                self.picks.set(Shared::new(picks));
                self.replan();
            });
        }
    }

    pub fn filter(&self) -> Filter {
        self.filter.get()
    }

    pub fn filter_untracked(&self) -> Filter {
        self.filter.get_untracked()
    }

    pub fn set_filter(&self, filter: Filter) {
        self.filter.set(filter);
    }

    /// The groups `filter` lets through, in the report's order. Read it in a `computed`.
    pub fn groups(&self, filter: Filter) -> Vec<GroupId> {
        self.report(|report| {
            let kind = |group: GroupId| {
                let first = report.groups[group].files.first();
                first.map(|f| report.files[*f].kind())
            };
            (0..report.groups.len())
                .filter(|&id| match filter {
                    Filter::All => true,
                    Filter::NeedsPick => self.planned.with(|p| {
                        // No plan yet is not a tie.
                        p.plan.outcomes.get(id) == Some(&Outcome::Undecided)
                    }),
                    Filter::Identical => report.groups[id].level == MatchLevel::Identical,
                    Filter::Resaved => report.groups[id].level == MatchLevel::Resaved,
                    Filter::Similar => report.groups[id].level == MatchLevel::Similar,
                    Filter::Videos => kind(id) == Some(MediaKind::Video),
                    Filter::NotMoved => self.moved.with(|moved| {
                        moved.as_ref().is_some_and(|moved| {
                            let files = &report.groups[id].files;
                            !moved.stayed.is_empty()
                                && files.iter().any(|f| moved.stayed.contains_key(f))
                        })
                    }),
                })
                .collect()
        })
        .unwrap_or_default()
    }
}

/// How many groups each filter lets through.
pub fn filter_counts(store: Store) -> Memo<HashMap<Filter, usize>> {
    computed(move || {
        Filter::ALL
            .into_iter()
            .chain(Filter::SOMETIMES)
            .map(|filter| (filter, store.groups(filter).len()))
            .collect()
    })
}
