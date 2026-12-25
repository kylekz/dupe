//! What preferring one folder over the others would decide: how a nested backup is
//! settled at once, whose copies differ by nothing but the folder they are in.

use std::{collections::HashMap, path::PathBuf};

use rayon::prelude::*;

use crate::{
    Group, MatchLevel, ScanReport, names,
    rules::{Outcome, Rule, RuleSet, ask, holds},
};

/// What [`Rule::PreferredFolder`] could do for the groups that need a pick.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FolderTies {
    /// The groups whose copies have one name and tie on every rule in use, so that only
    /// their folders are left to tell them apart.
    pub groups: usize,
    /// How many groups each folder would decide, for the copy in it, if it were preferred
    /// after those that are now. Folders that would decide none are not in here.
    pub folders: HashMap<PathBuf, usize>,
    /// How many the folders preferred now would decide, while the rule is not in use.
    pub chosen: usize,
}

/// Looks at the groups that `outcomes`, one for each group of `report`, leaves undecided.
/// Asks the rules again for each folder on the way to a copy, so it takes a few times as
/// long as making the plan did: some 70 ms for 5,000 groups that all tie.
pub fn folder_ties(report: &ScanReport, rules: &RuleSet, outcomes: &[Outcome]) -> FolderTies {
    let mut with = rules.clone();
    let in_use = with.order.contains(&Rule::PreferredFolder);
    if !in_use {
        with.order.push(Rule::PreferredFolder);
    }
    let open = report.groups.iter().zip(outcomes);
    let open: Vec<&Group> = open
        .filter(|(_, outcome)| **outcome == Outcome::Undecided)
        .map(|(group, _)| group)
        .collect();
    let ties: Vec<Tie> = open
        .into_par_iter()
        .filter_map(|group| tie(report, group, rules, &with, in_use))
        .collect();
    let mut all = FolderTies::default();
    for tie in ties {
        all.groups += usize::from(tie.same_name);
        all.chosen += usize::from(tie.chosen);
        for folder in tie.folders {
            *all.folders.entry(folder).or_default() += 1;
        }
    }
    all
}

struct Tie {
    same_name: bool,
    /// The folders preferred now decide it once their rule is in use.
    chosen: bool,
    /// Else those of which one more would.
    folders: Vec<PathBuf>,
}

/// `with` is `rules` with the preferred folders in use.
fn tie(
    report: &ScanReport,
    group: &Group,
    rules: &RuleSet,
    with: &RuleSet,
    in_use: bool,
) -> Option<Tie> {
    if group.level == MatchLevel::Similar || group.files.iter().any(|&f| f >= report.files.len()) {
        return None;
    }
    let (left, None) = ask(report, group, rules, |_, _| {}) else {
        return None;
    };
    let names: Vec<String> = left.iter().map(|&id| report.files[id].name()).collect();
    let same_name = names.iter().all(|name| names::same(name, &names[0]));
    if !in_use && ask(report, group, with, |_, _| {}).1.is_some() {
        return Some(Tie {
            same_name,
            chosen: true,
            folders: Vec::new(),
        });
    }

    let mut with = with.clone();
    let mut folders: Vec<PathBuf> = Vec::new();
    for &id in &left {
        for folder in report.files[id].folder().ancestors() {
            // One that holds them all tells none apart, and nor do those around it.
            if left.iter().all(|&id| holds(folder, &report.files[id])) {
                break;
            }
            if folders.iter().any(|known| known == folder) {
                continue;
            }
            with.preferred_folders.push(folder.to_owned());
            let (kept, decided) = ask(report, group, &with, |_, _| {});
            with.preferred_folders.pop();
            if decided.is_some() && holds(folder, &report.files[kept[0]]) {
                folders.push(folder.to_owned());
            }
        }
    }
    Some(Tie {
        same_name,
        chosen: false,
        folders,
    })
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::{
        MediaFile,
        rules::{
            decide,
            sample::{file, report},
        },
    };

    /// Ties with its like on every rule but the ones about names and folders.
    fn photo(rel: &str) -> MediaFile {
        file(rel, (4000, 3000), 50, 20240817, true)
    }

    fn groups(groups: &[&[&str]]) -> ScanReport {
        let files = |rels: &&[&str]| rels.iter().map(|rel| photo(rel)).collect();
        let groups = groups
            .iter()
            .map(|rels| (MatchLevel::Identical, files(rels)));
        report(groups.collect())
    }

    fn ties(report: &ScanReport, rules: &RuleSet) -> FolderTies {
        let groups = report.groups.iter();
        let outcomes: Vec<_> = groups.map(|g| decide(report, g, rules, None)).collect();
        folder_ties(report, rules, &outcomes)
    }

    fn folders(ties: &FolderTies) -> Vec<(&str, usize)> {
        let mut folders: Vec<_> = ties
            .folders
            .iter()
            .map(|(folder, groups)| (folder.to_str().unwrap(), *groups))
            .collect();
        folders.sort_unstable();
        folders
    }

    #[test]
    fn a_nested_backup_is_settled_by_a_folder() {
        let mut report = groups(&[
            &["Backup/old/Camera/a.jpg", "Camera/a.jpg"],
            &["Backup/old/Camera/b.jpg", "Camera/b.jpg"],
            &["Backup/old/Videos/c.jpg", "Videos/c.jpg"],
            // Decided by its name.
            &["Backup/old/Camera/d.jpg", "Camera/d (1).jpg"],
            // Not by a folder alone: the names differ too.
            &["Camera/e.jpg", "Videos/f.jpg"],
            // No folder has only one of them.
            &["Camera/g.jpg", "Camera/h.jpg"],
            &["Backup/old/Camera/s.jpg", "Camera/s.jpg"],
        ]);
        report.groups[6].level = MatchLevel::Similar;
        let ties = ties(&report, &RuleSet::default());
        assert_eq!(ties.groups, 3);
        assert_eq!(ties.chosen, 0);
        let backup = |rel: &str| Path::new("Backup/old").join(rel);
        assert_eq!(ties.folders[Path::new("Backup")], 3);
        assert_eq!(ties.folders[&backup("")], 3);
        assert_eq!(ties.folders[&backup("Camera")], 2);
        assert_eq!(ties.folders[&backup("Videos")], 1);
        assert_eq!(ties.folders[Path::new("Camera")], 3);
        assert_eq!(ties.folders[Path::new("Videos")], 2);
        assert_eq!(ties.folders.len(), 6);
    }

    #[test]
    fn a_folder_counts_what_is_left_for_it() {
        let report = groups(&[
            &["Backup/a.jpg", "Camera/a.jpg"],
            &["Backup/b.jpg", "Phone/b.jpg"],
            &["Phone/c.jpg", "To print/c.jpg", "To print/sent/c.jpg"],
        ]);
        let mut rules = RuleSet {
            preferred_folders: vec!["Camera".into()],
            ..RuleSet::default()
        };
        // Chosen before, and the rule is out of use.
        let off = ties(&report, &rules);
        assert_eq!((off.groups, off.chosen), (3, 1));
        let left = [("Backup", 1), ("Phone", 2), ("To print/sent", 1)];
        assert_eq!(folders(&off), left);

        rules.order.push(Rule::PreferredFolder);
        let on = ties(&report, &rules);
        assert_eq!((on.groups, on.chosen), (2, 0));
        assert_eq!(folders(&on), left);

        // As it says, so it is.
        rules.preferred_folders.push("Phone".into());
        assert_eq!(ties(&report, &rules), FolderTies::default());
    }

    #[test]
    fn a_folder_can_leave_the_rest_to_the_next_rule() {
        let report = groups(&[&["A/x/a.jpg", "A/a (1).jpg", "B/a.jpg"]]);
        let rules = RuleSet {
            order: vec![Rule::PreferredFolder, Rule::CleanName],
            ..RuleSet::default()
        };
        assert_eq!(
            folders(&ties(&report, &rules)),
            [("A", 1), ("A/x", 1), ("B", 1)]
        );
    }
}
