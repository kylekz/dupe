//! Moving files to the trash folder and back. Nothing here deletes or overwrites a file.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Where duplicates go.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum TrashPlace {
    /// `<root>\<name>\<relative folder>\file.jpg`
    InScanned { name: String },
    /// `<file's folder>\<name>\file.jpg`
    NextToFile { name: String },
    /// `<path>\<relative folder>\file.jpg`
    Folder { path: PathBuf },
}

impl Default for TrashPlace {
    fn default() -> Self {
        Self::InScanned {
            name: "!trash".into(),
        }
    }
}

/// Why a name cannot be a trash folder's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NameProblem {
    Empty,
    /// Holds one of `\ / : * ? " < > |` or a control character.
    Character(char),
    /// Ends in a dot or a space, which Windows drops.
    Ending,
    /// `CON`, `NUL`, `COM1`…, with or without an extension; `.` or `..`.
    Reserved,
    /// Longer than 255 UTF-16 units.
    TooLong,
}

/// Checked by Windows' rules on every system, so a folder works wherever the drive is plugged in.
pub fn check_name(name: &str) -> Result<(), NameProblem> {
    let _ = name;
    todo!()
}

/// Where `rel` (a file relative to `root`) goes, before any ` (2)` for a name already taken there.
pub fn destination(root: &Path, place: &TrashPlace, rel: &Path) -> PathBuf {
    let _ = (root, place, rel);
    todo!()
}

/// A file to move, with the copy that stays.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoveRequest {
    pub path: PathBuf,
    /// Its size at scan time: a file that changed since is not moved.
    pub size: u64,
    pub modified_ms: Option<i64>,
    pub kept: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenameRequest {
    pub path: PathBuf,
    pub new_name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum EntryState {
    /// Written before the move; still set after a crash in the middle.
    Planned,
    InTrash,
    Restored,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub original: PathBuf,
    pub trashed: PathBuf,
    pub kept: PathBuf,
    pub size: u64,
    pub state: EntryState,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Renamed {
    pub from: PathBuf,
    pub to: PathBuf,
}

/// One clean-up.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Batch {
    pub id: String,
    /// Milliseconds since 1970 UTC.
    pub when_ms: i64,
    pub root: PathBuf,
    pub place: TrashPlace,
    pub entries: Vec<Entry>,
    /// Kept files that lost their copy mark, still under the new name.
    pub renamed: Vec<Renamed>,
}

/// Why one file stayed where it was.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Trouble {
    /// Another program has it open.
    InUse,
    /// It changed or went away since the scan.
    Changed,
    /// The copy that was to stay is no longer there, so this one is not moved.
    KeptMissing,
    NoPermission,
    DiskFull,
    Other(String),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    pub done: Vec<PathBuf>,
    pub failed: Vec<(PathBuf, Trouble)>,
}

/// The record of every clean-up, one JSON file per [`Batch`] in a folder of
/// dupe's own, written before anything moves so a crash loses nothing.
#[derive(Debug, Clone)]
pub struct Journal {
    dir: PathBuf,
}

impl Journal {
    pub fn open(dir: impl Into<PathBuf>) -> std::io::Result<Self> {
        let dir = dir.into();
        std::fs::create_dir_all(&dir)?;
        Ok(Self { dir })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Moves the files, then renames the kept ones. `on_file` is called after each move.
    /// Errors only when the journal itself cannot be written, before anything moved.
    pub fn execute(
        &self,
        root: &Path,
        place: &TrashPlace,
        moves: &[MoveRequest],
        renames: &[RenameRequest],
        on_file: &mut dyn FnMut(usize),
    ) -> std::io::Result<(Batch, Report)> {
        let _ = (root, place, moves, renames, on_file);
        todo!()
    }

    /// Every clean-up with a file still in a trash folder, newest first. Entries
    /// whose trashed file is gone are left out.
    pub fn batches(&self) -> Vec<Batch> {
        todo!()
    }

    /// Puts files (`trashed` paths of the batch) back where they came from. When a
    /// kept file took the old name, it gets its own name back first. When something
    /// else has it, the file comes back beside it with a ` (restored)` mark.
    pub fn restore(&self, batch: &str, trashed: &[PathBuf]) -> std::io::Result<Report> {
        let _ = (batch, trashed);
        todo!()
    }

    /// Notes that these trashed files were sent to the system's recycle bin.
    pub fn forget(&self, batch: &str, trashed: &[PathBuf]) -> std::io::Result<()> {
        let _ = (batch, trashed);
        todo!()
    }

    /// The trash folders clean-ups under `root` used, for [`crate::scan::ScanOptions::exclude`].
    pub fn trash_folders(&self, root: &Path) -> Vec<PathBuf> {
        let _ = root;
        todo!()
    }
}
