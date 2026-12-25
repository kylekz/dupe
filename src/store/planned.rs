//! The engine's plan, with what earlier clean-ups of the same scan already did.

use std::collections::{HashMap, HashSet};

use dupe_core::{
    FileId, GroupId, ScanReport,
    plan::{Plan, PlannedMove},
    rules::{DecidedBy, Outcome, Rule},
    trash::{Batch, EntryState},
};

/// What moved since the scan. The report still lists every file where the scan found it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Done {
    /// Files now in a trash folder.
    pub gone: HashSet<FileId>,
    /// Kept files that lost their copy mark, with their new path.
    pub renamed: HashMap<FileId, std::path::PathBuf>,
    /// Groups with a file gone keep the decision that moved it: a rule
    /// changed later must not pick a copy that is no longer there.
    pub settled: HashMap<GroupId, Outcome>,
}

impl Done {
    /// Takes in a clean-up of `report` that followed `plan`.
    pub fn add(&mut self, report: &ScanReport, plan: &Plan, batch: &Batch) {
        let ids: HashMap<_, _> = report
            .files
            .iter()
            .enumerate()
            .map(|(id, file)| (file.path.as_path(), id))
            .collect();
        for entry in &batch.entries {
            if entry.state == EntryState::InTrash
                && let Some(id) = ids.get(entry.original.as_path())
            {
                self.gone.insert(*id);
            }
        }
        for renamed in &batch.renamed {
            if let Some(id) = ids.get(renamed.from.as_path()) {
                self.renamed.insert(*id, renamed.to.clone());
            }
        }
        for (id, group) in report.groups.iter().enumerate() {
            if group.files.iter().any(|f| self.gone.contains(f))
                && let Some(outcome) = plan.outcomes.get(id)
            {
                self.settled.entry(id).or_insert_with(|| outcome.clone());
            }
        }
    }

    /// Takes back what a restore undid: `before` and `after` are the same
    /// clean-up as recorded before and after it (`None`: nothing of it is left).
    pub fn take_back(&mut self, report: &ScanReport, before: &Batch, after: Option<&Batch>) {
        let still = |path: &std::path::Path| {
            after.is_some_and(|b| {
                b.entries
                    .iter()
                    .any(|e| e.state == EntryState::InTrash && e.original == path)
            })
        };
        let back: HashSet<_> = before
            .entries
            .iter()
            .map(|e| e.original.as_path())
            .filter(|path| !still(path))
            .collect();
        self.gone
            .retain(|id| !back.contains(report.files[*id].path.as_path()));
        let unnamed: HashSet<_> = before
            .renamed
            .iter()
            .filter(|r| !after.is_some_and(|b| b.renamed.contains(r)))
            .map(|r| r.to.as_path())
            .collect();
        self.renamed
            .retain(|_, path| !unnamed.contains(path.as_path()));
        let gone = &self.gone;
        self.settled
            .retain(|id, _| report.groups[*id].files.iter().any(|f| gone.contains(f)));
    }
}

/// A plan with the lookups the screens need.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Planned {
    pub plan: Plan,
    /// The new name of each kept file that loses its copy mark.
    pub renames: HashMap<FileId, String>,
    /// How many groups each rule decided.
    pub decided: HashMap<Rule, usize>,
}

impl Planned {
    /// `plan` with settled groups left as they were decided, and without the files that are gone.
    pub fn new(mut plan: Plan, report: &ScanReport, done: &Done) -> Self {
        if !done.settled.is_empty() {
            for (id, outcome) in &done.settled {
                if let Some(slot) = plan.outcomes.get_mut(*id) {
                    *slot = outcome.clone();
                }
            }
            let mut moves = Vec::new();
            for (id, group) in report.groups.iter().enumerate() {
                if let Some(Outcome::Keep { files, .. }) = plan.outcomes.get(id) {
                    moves.extend(
                        group
                            .files
                            .iter()
                            .filter(|f| !files.contains(f) && !done.gone.contains(f))
                            .map(|f| PlannedMove {
                                file: *f,
                                kept: files[0],
                            }),
                    );
                }
            }
            let settled: HashSet<_> = done
                .settled
                .keys()
                .flat_map(|id| &report.groups[*id].files)
                .collect();
            plan.renames.retain(|r| !settled.contains(&r.file));
            plan.moves = moves;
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
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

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
        assert_eq!(done.gone, HashSet::from([1]));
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

    #[test]
    fn undo_opens_the_group_again() {
        let report = report();
        let first = plan(vec![keep(0, Rule::Resolution), Outcome::Undecided], &[]);
        let moved = batch(&["a.jpg", "a2.jpg"]);
        let mut done = Done::default();
        done.add(&report, &first, &moved);

        let mut half = moved.clone();
        half.entries[0].state = EntryState::Restored;
        half.renamed.clear();
        done.take_back(&report, &moved, Some(&half));
        assert_eq!(done.gone, HashSet::from([2]));
        assert!(done.renamed.is_empty());
        assert!(done.settled.contains_key(&0));

        done.take_back(&report, &half, None);
        assert_eq!(done, Done::default());
    }
}
