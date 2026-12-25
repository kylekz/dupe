//! The keep rules: asked in order, the first that separates the copies decides.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::{FileId, Group, ScanReport};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Rule {
    /// Most pixels.
    Resolution,
    /// RAW, HEIC, AVIF, PNG/TIFF/BMP, JPEG, WebP, GIF. Videos always tie.
    Format,
    /// Most bytes, within 3 %. Skipped while the copies left are of different
    /// formats: a JPEG made from a HEIC is larger and worse.
    Size,
    /// Most of: date taken, camera, location.
    Metadata,
    /// No copy mark ([`crate::names`]).
    CleanName,
    /// The earliest of [`RuleSet::preferred_folders`] that holds the file.
    PreferredFolder,
    /// Earliest last write time.
    Older,
}

impl Rule {
    pub const ALL: [Self; 7] = [
        Self::Resolution,
        Self::Format,
        Self::Size,
        Self::Metadata,
        Self::CleanName,
        Self::PreferredFolder,
        Self::Older,
    ];
}

/// The user's rules.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RuleSet {
    /// The rules in use, first asked first. No rule twice.
    pub order: Vec<Rule>,
    /// Folders relative to the scanned folder, best first. Each covers what is inside it.
    pub preferred_folders: Vec<PathBuf>,
    /// Drop the copy mark from the kept file's name when the plain name is free.
    pub tidy_names: bool,
}

impl Default for RuleSet {
    fn default() -> Self {
        Self {
            order: vec![
                Rule::Resolution,
                Rule::Format,
                Rule::Size,
                Rule::Metadata,
                Rule::CleanName,
            ],
            preferred_folders: Vec::new(),
            tidy_names: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DecidedBy {
    Rule(Rule),
    /// The user picked.
    You,
}

/// What happens to a group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// These stay (at least one, in the group's order), the others go to the trash folder.
    Keep { files: Vec<FileId>, by: DecidedBy },
    /// Every rule ties, or the group is only similar: nothing moves until the user picks.
    Undecided,
}

/// Decides `group`. `pick` is the user's own choice of files to keep, which
/// wins over every rule; an empty pick, or one with files of other groups only, is ignored.
pub fn decide(
    report: &ScanReport,
    group: &Group,
    rules: &RuleSet,
    pick: Option<&[FileId]>,
) -> Outcome {
    let _ = (report, group, rules, pick);
    todo!()
}
