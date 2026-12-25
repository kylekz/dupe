//! Moving files to the trash folder and back. Nothing here deletes or overwrites a file.
//!
//! How that holds:
//! - Every move is a rename that fails when the name is taken. To another drive
//!   it is a copy under a temporary name, compared byte for byte with the
//!   original, put in place by such a rename, and only then is the original removed.
//! - Before the first move the whole plan is on disk. After a crash the plan and
//!   the files together tell what happened, so no entry has to be up to date.
//!
//! The parts: [`place`] says where files go, [`clean`] moves them there,
//! [`back`] brings them back, [`disk`] is the one place that moves a file, and
//! [`record`] is what dupe writes down.

use std::{
    collections::HashSet,
    fmt, fs, io,
    path::{Path, PathBuf},
    thread,
    time::{Duration, SystemTime},
};

use serde::{Deserialize, Serialize};

mod back;
mod clean;
mod disk;
pub(crate) mod paths;
mod place;
mod record;
#[cfg(unix)]
#[path = "trash/unix.rs"]
mod sys;
#[cfg(windows)]
#[path = "trash/windows.rs"]
mod sys;
#[cfg(test)]
mod tests;

use crate::Format;
pub(crate) use disk::{read_whole, set_aside, write_whole};
pub use place::{NameProblem, PlaceProblem, TrashPlace, check_name, check_place, destination};
use record::Record;

/// A file to move, with the copy that stays. The sizes and write times are
/// those of the scan: when either file has changed since, nothing says that
/// they are still copies, and the file is not moved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoveRequest {
    pub path: PathBuf,
    pub size: u64,
    /// `None` when the scan could not tell; then the size alone decides.
    pub modified_ms: Option<i64>,
    pub kept: PathBuf,
    pub kept_size: u64,
    pub kept_modified_ms: Option<i64>,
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub original: PathBuf,
    pub trashed: PathBuf,
    /// Where the copy that stayed was then. [`Batch::renamed`] has its name now.
    pub kept: PathBuf,
    pub size: u64,
    pub state: EntryState,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Renamed {
    pub from: PathBuf,
    pub to: PathBuf,
}

/// One clean-up.
#[derive(Debug, Clone, PartialEq, Eq)]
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
    /// It changed or went away since the scan, or since it was moved.
    Changed,
    /// The copy that was to stay is no longer there, so this one is not moved.
    KeptMissing,
    /// The copy that was to stay is another file now, or was edited, so this
    /// one may be the last of its kind and is not moved.
    KeptChanged,
    NoPermission,
    DiskFull,
    Other(String),
}

impl fmt::Display for Trouble {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InUse => "Another program has it open. Close it there and try again.",
            Self::Changed => "It changed or went away in the meantime.",
            Self::KeptMissing => "The copy to keep is no longer there, so this one stayed.",
            Self::KeptChanged => {
                "The copy to keep has changed since the scan, so this one stayed. Scan again."
            }
            Self::NoPermission => "You don’t have permission to move it.",
            Self::DiskFull => "There is not enough room for it on the drive it would go to.",
            Self::Other(what) => what,
        })
    }
}

impl std::error::Error for Trouble {}

/// How it went, by the paths that were asked for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    pub done: Vec<PathBuf>,
    /// These stayed where they were. A kept file in here only stayed under its
    /// old name. It has no line of its own when the file whose name it would
    /// have got is in here.
    pub failed: Vec<(PathBuf, Trouble)>,
    /// Restored files whose old name was taken: from the old path to where they are now.
    pub elsewhere: Vec<Renamed>,
    /// Kept files that have the name back they had before the clean-up: from the
    /// name it gave them to their own.
    pub own_names: Vec<Renamed>,
}

impl Report {
    /// Adds what another part of the same work did.
    pub fn append(&mut self, part: Self) {
        let Self {
            done,
            failed,
            elsewhere,
            own_names,
        } = part;
        self.done.extend(done);
        self.failed.extend(failed);
        self.elsewhere.extend(elsewhere);
        self.own_names.extend(own_names);
    }
}

/// The record of every clean-up: one JSON file each, in a folder of dupe's own,
/// written before anything moves so a crash loses nothing. What is in those
/// files is dupe's own business, and more than a [`Batch`] shows.
#[derive(Debug, Clone)]
pub struct Journal {
    dir: PathBuf,
}

/// Held while files move, so that two windows never work at once.
struct Lock {
    _file: fs::File,
    /// False where the drive cannot lock: then nothing old is cleared up.
    alone: bool,
}

impl Journal {
    /// Opens the record, and finishes the bookkeeping of a clean-up that was cut short.
    pub fn open(dir: impl Into<PathBuf>) -> io::Result<Self> {
        let journal = Self { dir: dir.into() };
        fs::create_dir_all(&journal.dir)?;
        // Without the lock another window is at work, and nothing was cut short.
        if let Ok(Some(lock)) = journal.try_lock()
            && lock.alone
        {
            journal.settle();
        }
        Ok(journal)
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Moves the files, then renames the kept ones. `on_file` is called after
    /// each move, done or not, with how many files are dealt with so far.
    ///
    /// Errors only before anything moved: when the journal itself cannot be
    /// written, when another window is moving files (`WouldBlock`), or when
    /// [`check_place`] turns `place` down (`InvalidInput`).
    pub fn execute(
        &self,
        root: &Path,
        place: &TrashPlace,
        moves: &[MoveRequest],
        renames: &[RenameRequest],
        on_file: &mut dyn FnMut(usize),
    ) -> io::Result<(Batch, Report)> {
        let root = absolute(root)?;
        check_place(&root, place)
            .map_err(|problem| io::Error::new(io::ErrorKind::InvalidInput, problem.to_string()))?;
        let _lock = self.lock()?;
        let records = record::load_all(&self.dir);
        let now = disk::to_ms(SystemTime::now());
        let record = self.new_record(now, &records, &root, place);
        clean::run(&self.dir, &records, record, moves, renames, on_file)
    }

    /// Every clean-up with a file still in a trash folder, newest first. Entries
    /// whose trashed file is gone, or is another file now, are left out.
    pub fn batches(&self) -> Vec<Batch> {
        let records = record::load_all(&self.dir);
        let entries = record::in_trash(&records);
        (records.iter().zip(entries))
            .filter(|(_, entries)| !entries.is_empty())
            .map(|(record, entries)| record.batch(entries))
            .collect()
    }

    /// Puts files (`trashed` paths of the batch) back where they came from. When a
    /// kept file took the old name, it gets its own name back first; it also does
    /// once every copy it was kept instead of is back, so that undoing a clean-up
    /// leaves the folder as it was. When something else has the old name, the file comes back beside it with a ` (restored)` mark, and
    /// [`Report::elsewhere`] says so. When the scanned folder itself is not
    /// there, as when its drive is away, everything stays in the trash folder.
    pub fn restore(&self, batch: &str, trashed: &[PathBuf]) -> io::Result<Report> {
        let lock = self.lock()?;
        if lock.alone {
            self.settle();
        }
        let records = record::load_all(&self.dir);
        let index = find(&records, batch)?;
        Ok(back::run(&self.dir, &records, index, trashed))
    }

    /// Clears up after these trashed files were sent to the system's recycle
    /// bin: the folders dupe made for them go when they are empty. The files
    /// stay on record, so one that comes back from the bin can still be restored.
    pub fn forget(&self, batch: &str, trashed: &[PathBuf]) -> io::Result<()> {
        let _lock = self.lock()?;
        let records = record::load_all(&self.dir);
        find(&records, batch)?;
        let made = record::made(&records);
        for path in trashed {
            disk::remove_empty_folders(path, &made);
        }
        Ok(())
    }

    /// The trash folders in `root` with files in them, for
    /// [`crate::scan::ScanOptions::exclude`]. Never `root` itself, and never one
    /// with photos of the person's own in it.
    pub fn trash_folders(&self, root: &Path) -> Vec<PathBuf> {
        let records = record::load_all(&self.dir);
        let in_trash = record::in_trash(&records);
        let ours = keys(in_trash.iter().flatten().map(|entry| &entry.trashed));
        let real_root = paths::resolved(root);
        let in_root = |folder: &Path| {
            paths::inside(root, folder) || paths::inside(&real_root, &paths::resolved(folder))
        };
        let mut seen = HashSet::new();
        let mut folders = Vec::new();
        for (record, entries) in records.iter().zip(&in_trash) {
            for entry in entries {
                let (folder, _) = record.spot(&entry.original);
                if seen.insert(paths::key(&folder))
                    && in_root(&folder)
                    && !has_others(&folder, &ours)
                {
                    folders.push(folder);
                }
            }
        }
        folders
    }

    /// Whether there are photos or videos in `folder` that no clean-up on record
    /// put there. While it is the chosen trash folder a scan would leave them
    /// out, so whoever picks it should be told.
    pub fn has_own_photos(&self, folder: &Path) -> bool {
        let in_trash = record::in_trash(&record::load_all(&self.dir));
        has_others(
            folder,
            &keys(in_trash.iter().flatten().map(|entry| &entry.trashed)),
        )
    }

    fn try_lock(&self) -> io::Result<Option<Lock>> {
        let file = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.dir.join("lock"))?;
        Ok(match file.try_lock() {
            Ok(()) => Some(Lock {
                _file: file,
                alone: true,
            }),
            Err(fs::TryLockError::WouldBlock) => None,
            Err(fs::TryLockError::Error(_)) => Some(Lock {
                _file: file,
                alone: false,
            }),
        })
    }

    fn lock(&self) -> io::Result<Lock> {
        for _ in 0..30 {
            if let Some(lock) = self.try_lock()? {
                return Ok(lock);
            }
            thread::sleep(Duration::from_millis(if cfg!(test) { 1 } else { 100 }));
        }
        Err(io::Error::new(
            io::ErrorKind::WouldBlock,
            "dupe is already moving files in another window. Wait until it is done, then try again.",
        ))
    }

    /// Clears up after a run that was cut short. Only call this with the lock.
    fn settle(&self) {
        disk::Mover::new(&self.dir).settle();
        for mut record in record::load_all(&self.dir) {
            if record.settle() {
                let _ = record.write(&self.dir);
            }
        }
    }

    fn new_record(
        &self,
        when_ms: i64,
        records: &[Record],
        root: &Path,
        place: &TrashPlace,
    ) -> Record {
        let newest = records.first().map_or(0, |record| record.order);
        let mut record = Record {
            id: String::new(),
            order: newest,
            when_ms,
            root: root.to_path_buf(),
            place: place.clone(),
            entries: Vec::new(),
            renames: Vec::new(),
            made: Vec::new(),
        };
        // A record that cannot be read may have the name, when the clock was put back.
        while record.id.is_empty() || disk::is_there(&record.file(&self.dir)) {
            record.order = record.order.saturating_add(1);
            record.id = format!("{when_ms}-{}", record.order);
        }
        record
    }
}

/// Where the record called `batch` is in `records`.
fn find(records: &[Record], batch: &str) -> io::Result<usize> {
    records
        .iter()
        .position(|record| record.id == batch)
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "dupe has no record of this clean-up any more. Its files are still in the trash folder.",
            )
        })
}

/// Whether `folder` holds a photo or video other than `ours`, by their keys.
fn has_others(folder: &Path, ours: &HashSet<String>) -> bool {
    let mut folders = vec![folder.to_path_buf()];
    while let Some(folder) = folders.pop() {
        let entries = fs::read_dir(sys::real(&folder)).into_iter().flatten();
        for entry in entries.flatten() {
            let name = entry.file_name();
            // Hidden: macOS puts notes on files (`._a.jpg`) beside them.
            if name.as_encoded_bytes().starts_with(b".") {
                continue;
            }
            let path = folder.join(name);
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => folders.push(path),
                Ok(kind)
                    if kind.is_file()
                        && Format::of(&path).is_some()
                        && !ours.contains(&paths::key(&path)) =>
                {
                    return true;
                }
                _ => {}
            }
        }
    }
    false
}

fn keys<'a>(paths: impl IntoIterator<Item = &'a PathBuf>) -> HashSet<String> {
    paths.into_iter().map(|path| paths::key(path)).collect()
}

fn absolute(path: &Path) -> io::Result<PathBuf> {
    if path.is_absolute() {
        // Windows' own way would drop a dot or space at the end of the name.
        Ok(path.to_path_buf())
    } else {
        std::path::absolute(path)
    }
}
