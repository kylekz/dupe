//! From rules and picks to the exact moves and renames, before anything is touched.

use std::collections::HashMap;

use crate::{
    FileId, GroupId, ScanReport,
    rules::{Outcome, Rule, RuleSet},
};

/// The user's picks: the files to keep, by group.
pub type Picks = HashMap<GroupId, Vec<FileId>>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedMove {
    pub file: FileId,
    /// The copy that stays (the first, when several do).
    pub kept: FileId,
}

/// A kept file that drops its copy mark. Its folder does not change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedRename {
    pub file: FileId,
    pub new_name: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    /// One per group, in the report's order.
    pub outcomes: Vec<Outcome>,
    pub moves: Vec<PlannedMove>,
    pub renames: Vec<PlannedRename>,
    /// The size of every file in `moves`.
    pub bytes: u64,
    /// Groups left alone.
    pub undecided: usize,
}

impl Plan {
    /// How many groups `rule` decided.
    pub fn decided_by(&self, rule: Rule) -> usize {
        let _ = rule;
        todo!()
    }
}

/// Decides every group of `report`.
///
/// A rename is planned only when the plain name is free: no file has it (names
/// compare without case, as Windows does), or the file that has it is itself in
/// `moves`; and no other planned rename wants it. `exists` tells whether a path
/// exists on disk, so tests need no files.
pub fn build_plan(
    report: &ScanReport,
    rules: &RuleSet,
    picks: &Picks,
    exists: &dyn Fn(&std::path::Path) -> bool,
) -> Plan {
    let _ = (report, rules, picks, exists);
    todo!()
}
