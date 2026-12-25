//! The engine's plan, with what earlier clean-ups of the same scan already did.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

use dupe_core::{
    FileId, GroupId, ScanReport,
    folders::FolderTies,
    plan::{Plan, PlannedMove},
    rules::{DecidedBy, Outcome, Rule},
    trash::{Batch, EntryState, Report},
};

/// What moved since the scan. The report still lists every file where the scan found it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Done {
    /// Files now in a trash folder, and where they are there.
    pub gone: HashMap<FileId, PathBuf>,
    /// Files under another name than the scan found, with their new path: kept
    /// ones that lost their copy mark, and ones that came back beside their old name.
    pub renamed: HashMap<FileId, PathBuf>,
    /// Groups with a file gone keep the decision that moved it: a rule
    /// changed later must not pick a copy that is no longer there.
    pub settled: HashMap<GroupId, Outcome>,
}

impl Done {
    /// Every file of the report that is not where the scan found it, and where it is.
    pub fn moved(&self) -> HashMap<FileId, PathBuf> {
        let mut moved = self.renamed.clone();
        moved.extend(self.gone.clone());
        moved
    }

    /// Where `file` is, or was when it went to the trash folder.
    fn place<'a>(&'a self, report: &'a ScanReport, file: FileId) -> &'a Path {
        match self.renamed.get(&file) {
            Some(path) => path,
            None => &report.files[file].path,
        }
    }

    /// Takes in a clean-up of `report` that followed `plan`.
    pub fn add(&mut self, report: &ScanReport, plan: &Plan, batch: &Batch) {
        // By where they are now: one kept can have the old name of one that went.
        let ids: HashMap<_, _> = (0..report.files.len())
            .filter(|id| !self.gone.contains_key(id))
            .map(|id| (self.place(report, id).to_owned(), id))
            .collect();
        for entry in &batch.entries {
            if entry.state == EntryState::InTrash
                && let Some(id) = ids.get(&entry.original)
            {
                self.gone.insert(*id, entry.trashed.clone());
            }
        }
        for renamed in &batch.renamed {
            if let Some(id) = ids.get(&renamed.from) {
                self.renamed.insert(*id, renamed.to.clone());
            }
        }
        for (id, group) in report.groups.iter().enumerate() {
            if group.files.iter().any(|f| self.gone.contains_key(f))
                && let Some(outcome) = plan.outcomes.get(id)
            {
                self.settled.entry(id).or_insert_with(|| outcome.clone());
            }
        }
    }

    /// Takes in a restore, and answers with the files of `report` that are
    /// back. While others of their group are gone they stay where they are,
    /// as what the user put back is not to go again.
    pub fn take_back(&mut self, report: &ScanReport, restored: &Report) -> Vec<FileId> {
        let trashed: HashSet<_> = restored.done.iter().collect();
        let mut back: Vec<_> = self
            .gone
            .iter()
            .filter(|(_, path)| trashed.contains(path))
            .map(|(id, _)| *id)
            .collect();
        back.sort_unstable();
        for &id in &back {
            self.gone.remove(&id);
            let old = self.place(report, id).to_owned();
            if let Some(now) = restored.elsewhere.iter().find(|e| e.from == old) {
                self.renamed.insert(id, now.to.clone());
            } else {
                // A kept file that had this name got its own back first.
                self.renamed
                    .retain(|other, path| *other == id || !is_same(path, &old));
            }
        }
        for own in &restored.own_names {
            self.renamed.retain(|_, path| !is_same(path, &own.from));
        }
        let gone = &self.gone;
        self.settled.retain(|id, outcome| {
            let files = &report.groups[*id].files;
            if let Outcome::Keep { files: kept, by } = outcome {
                let before = kept.len();
                kept.extend(files.iter().filter(|f| back.binary_search(f).is_ok()));
                if kept.len() > before {
                    *by = DecidedBy::You;
                }
            }
            files.iter().any(|f| gone.contains_key(f))
        });
        back
    }
}

/// Whether two full paths are one, as Windows compares them.
fn is_same(a: &Path, b: &Path) -> bool {
    a == b
        || cfg!(windows) && a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
}

/// A plan with the lookups the screens need.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Planned {
    pub plan: Plan,
    /// The new name of each kept file that loses its copy mark.
    pub renames: HashMap<FileId, String>,
    /// How many groups each rule decided.
    pub decided: HashMap<Rule, usize>,
    /// What preferring a folder would do for those that need a pick.
    pub ties: FolderTies,
}

impl Planned {
    /// `plan` with settled groups left as they were decided, and without the files that are
    /// gone. Its `ties` are not looked at yet.
    pub fn new(mut plan: Plan, report: &ScanReport, done: &Done) -> Self {
        if !done.settled.is_empty() {
            for (id, outcome) in &done.settled {
                if let Some(slot) = plan.outcomes.get_mut(*id) {
                    *slot = outcome.clone();
                }
            }
            // No file should be in two groups. If one is, staying in either wins.
            let staying: HashSet<_> = report
                .groups
                .iter()
                .zip(&plan.outcomes)
                .flat_map(|(group, outcome)| match outcome {
                    Outcome::Keep { files, .. } => files,
                    Outcome::Undecided => &group.files,
                })
                .copied()
                .collect();
            let mut moving = HashSet::new();
            plan.moves.clear();
            for (group, outcome) in report.groups.iter().zip(&plan.outcomes) {
                if let Outcome::Keep { files, .. } = outcome
                    && let Some(&kept) = files.first()
                {
                    let goes = |f: &&FileId| {
                        !staying.contains(*f) && !done.gone.contains_key(*f) && moving.insert(**f)
                    };
                    let files = group.files.iter().filter(goes);
                    plan.moves
                        .extend(files.map(|&file| PlannedMove { file, kept }));
                }
            }
            let settled: HashSet<_> = done
                .settled
                .keys()
                .flat_map(|id| &report.groups[*id].files)
                .collect();
            plan.renames.retain(|r| !settled.contains(&r.file));
            plan.bytes = plan.moves.iter().map(|m| report.files[m.file].size).sum();
            plan.undecided = plan
                .outcomes
                .iter()
                .filter(|o| **o == Outcome::Undecided)
                .count();
        }
        let renames = plan
            .renames
            .iter()
            .map(|r| (r.file, r.new_name.clone()))
            .collect();
        let mut decided = HashMap::new();
        for outcome in &plan.outcomes {
            if let Outcome::Keep {
                by: DecidedBy::Rule(rule),
                ..
            } = outcome
            {
                *decided.entry(*rule).or_insert(0) += 1;
            }
        }
        Self {
            plan,
            renames,
            decided,
            ties: FolderTies::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use dupe_core::{
        Format, Group, MatchLevel, MediaFile, MediaInfo,
        plan::PlannedRename,
        trash::{Entry, Renamed, TrashPlace},
    };

    use super::*;

    fn file(rel: &str) -> MediaFile {
        MediaFile {
            path: Path::new("/p").join(rel),
            rel: rel.into(),
            format: Format::Jpeg,
            size: 10,
            modified_ms: None,
            info: MediaInfo::default(),
        }
    }

    fn report() -> ScanReport {
        ScanReport {
            files: ["a (1).jpg", "a.jpg", "a2.jpg", "b.jpg", "b2.jpg"]
                .map(file)
                .into(),
            groups: [vec![0, 1, 2], vec![3, 4]]
                .map(|files| Group {
                    level: MatchLevel::Resaved,
                    files,
                })
                .into(),
            ..ScanReport::default()
        }
    }

    fn keep(file: FileId, rule: Rule) -> Outcome {
        Outcome::Keep {
            files: vec![file],
            by: DecidedBy::Rule(rule),
        }
    }

    fn plan(outcomes: Vec<Outcome>, moves: &[(FileId, FileId)]) -> Plan {
        Plan {
            outcomes,
            moves: moves
                .iter()
                .map(|&(file, kept)| PlannedMove { file, kept })
                .collect(),
            bytes: moves.len() as u64 * 10,
            ..Plan::default()
        }
    }

    fn batch(moved: &[&str]) -> Batch {
        Batch {
            id: "1".into(),
            when_ms: 0,
            root: "/p".into(),
            place: TrashPlace::default(),
            entries: moved
                .iter()
                .map(|name| Entry {
                    original: Path::new("/p").join(name),
                    trashed: Path::new("/p/!trash").join(name),
                    kept: PathBuf::new(),
                    size: 10,
                    state: EntryState::InTrash,
                })
                .collect(),
            renamed: vec![Renamed {
                from: "/p/a (1).jpg".into(),
                to: "/p/a.jpg".into(),
            }],
        }
    }

    #[test]
    fn a_settled_group_keeps_its_decision_when_the_rules_change() {
        let report = report();
        let first = plan(
            vec![keep(0, Rule::Resolution), Outcome::Undecided],
            &[(1, 0), (2, 0)],
        );
        let mut done = Done::default();
        // One of the two copies could not be moved.
        done.add(&report, &first, &batch(&["a.jpg"]));
        assert_eq!(done.gone, HashMap::from([(1, "/p/!trash/a.jpg".into())]));
        assert_eq!(done.renamed[&0], Path::new("/p/a.jpg"));

        // Now the rules would keep the copy that is gone.
        let mut second = plan(
            vec![keep(1, Rule::CleanName), keep(3, Rule::CleanName)],
            &[(0, 1), (2, 1), (4, 3)],
        );
        second.renames.push(PlannedRename {
            file: 0,
            new_name: "a.jpg".into(),
        });
        let planned = Planned::new(second, &report, &done);
        assert_eq!(planned.plan.outcomes[0], keep(0, Rule::Resolution));
        let moves: Vec<_> = planned
            .plan
            .moves
            .iter()
            .map(|m| (m.file, m.kept))
            .collect();
        assert_eq!(moves, [(2, 0), (4, 3)]);
        assert_eq!(planned.plan.bytes, 20);
        assert!(planned.renames.is_empty());
        assert_eq!(planned.decided[&Rule::Resolution], 1);
    }

    fn restored(names: &[&str], elsewhere: &[(&str, &str)]) -> Report {
        let path = |name: &str| Path::new("/p").join(name);
        Report {
            done: names.iter().map(|n| path("!trash").join(n)).collect(),
            failed: Vec::new(),
            elsewhere: elsewhere
                .iter()
                .map(|(from, to)| Renamed {
                    from: path(from),
                    to: path(to),
                })
                .collect(),
            own_names: Vec::new(),
        }
    }

    #[test]
    fn undo_opens_the_group_again() {
        let report = report();
        let first = plan(vec![keep(0, Rule::Resolution), Outcome::Undecided], &[]);
        let mut done = Done::default();
        done.add(&report, &first, &batch(&["a.jpg", "a2.jpg"]));
        // `a.jpg` had to get its name back from the file kept.
        assert_eq!(done.take_back(&report, &restored(&["a.jpg"], &[])), [1]);
        assert_eq!(done.gone.keys().collect::<Vec<_>>(), [&2]);
        assert!(done.renamed.is_empty());
        assert_eq!(done.take_back(&report, &restored(&["a2.jpg"], &[])), [2]);
        assert_eq!(done, Done::default());
    }

    #[test]
    fn a_file_put_back_does_not_go_again_with_the_rest_of_its_group() {
        let report = report();
        let first = plan(
            vec![keep(0, Rule::Resolution), Outcome::Undecided],
            &[(1, 0), (2, 0)],
        );
        let mut done = Done::default();
        done.add(&report, &first, &batch(&["a.jpg", "a2.jpg"]));
        done.take_back(&report, &restored(&["a2.jpg"], &[]));
        let planned = Planned::new(first, &report, &done);
        assert_eq!(planned.plan.moves, []);
        assert_eq!(
            planned.plan.outcomes[0],
            Outcome::Keep {
                files: vec![0, 2],
                by: DecidedBy::You
            }
        );
    }

    #[test]
    fn a_kept_file_that_has_its_own_name_again_is_looked_for_under_it() {
        let report = report();
        let first = plan(vec![keep(0, Rule::Resolution), Outcome::Undecided], &[]);
        let mut done = Done::default();
        // The kept `a (1).jpg` takes a name that none of the others had.
        let mut cleaned = batch(&["a2.jpg"]);
        cleaned.renamed[0].to = "/p/plain.jpg".into();
        done.add(&report, &first, &cleaned);
        assert_eq!(done.renamed[&0], Path::new("/p/plain.jpg"));
        let mut back = restored(&["a2.jpg"], &[]);
        back.own_names = vec![Renamed {
            from: "/p/plain.jpg".into(),
            to: "/p/a (1).jpg".into(),
        }];
        assert_eq!(done.take_back(&report, &back), [2]);
        assert_eq!(done, Done::default());
    }

    #[test]
    fn names_are_followed_through_moves_and_back() {
        let report = report();
        let first = plan(vec![keep(0, Rule::Resolution), Outcome::Undecided], &[]);
        let mut done = Done::default();
        // The kept `a (1).jpg` takes the name of `a.jpg`.
        done.add(&report, &first, &batch(&["a.jpg"]));
        // Something else has it by the time `a.jpg` comes back.
        let back = restored(&["a.jpg"], &[("a.jpg", "a (restored).jpg")]);
        done.take_back(&report, &back);
        assert_eq!(
            done.renamed,
            HashMap::from([(0, "/p/a.jpg".into()), (1, "/p/a (restored).jpg".into())])
        );
        // Now the file at `/p/a.jpg` goes, which the scan found elsewhere.
        done.add(&report, &first, &batch(&["a.jpg"]));
        assert_eq!(done.gone.keys().collect::<Vec<_>>(), [&0]);
    }

    #[test]
    fn a_file_in_two_groups_stays_when_either_keeps_it() {
        let mut report = report();
        report.groups[1].files = vec![2, 3, 4];
        let plan = plan(
            vec![keep(0, Rule::Resolution), keep(2, Rule::Resolution)],
            &[],
        );
        let done = Done {
            gone: HashMap::from([(1, "/p/!trash/a.jpg".into())]),
            settled: HashMap::from([(0, plan.outcomes[0].clone())]),
            ..Done::default()
        };
        let planned = Planned::new(plan, &report, &done);
        let moves: Vec<_> = planned.plan.moves.iter().map(|m| m.file).collect();
        assert_eq!(moves, [3, 4]);
    }
}
