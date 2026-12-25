//! What dupe writes down about each clean-up, and reading the truth from the
//! disk when it stopped halfway.

use std::{
    collections::HashSet,
    fs, io,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use super::{
    Batch, Entry, EntryState, Renamed, TrashPlace,
    disk::{self, Mark},
    paths, sys,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Record {
    pub id: String,
    /// Counts up by one for each clean-up, so a wrong clock cannot mix up their order.
    pub order: u64,
    pub when_ms: i64,
    #[serde(with = "paths::text")]
    pub root: PathBuf,
    pub place: TrashPlace,
    pub entries: Vec<Item>,
    #[serde(default)]
    pub renames: Vec<KeptName>,
    /// The folders dupe made for it, by [`paths::key`].
    #[serde(default)]
    pub made: Vec<String>,
}

/// An [`Entry`] and what the original was like.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Item {
    /// Its number in the clean-up.
    pub number: usize,
    #[serde(with = "paths::text")]
    pub original: PathBuf,
    #[serde(with = "paths::text")]
    pub trashed: PathBuf,
    #[serde(with = "paths::text")]
    pub kept: PathBuf,
    pub state: EntryState,
    pub seen: Mark,
}

/// A kept file's new name.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct KeptName {
    #[serde(with = "paths::text")]
    pub from: PathBuf,
    #[serde(with = "paths::text")]
    pub to: PathBuf,
    pub done: bool,
    pub seen: Mark,
}

impl Item {
    /// The original is still in its place, and not a copy that took its name.
    fn is_at_original(&self) -> bool {
        Mark::of(&self.original)
            .is_ok_and(|now| self.seen.looks_like(&now) && !self.seen.is_not(&now))
    }

    /// The trashed file is there, and is not another one that has its name now.
    /// Its write time does not count: a drive can round it, or move it an hour
    /// between summer and winter.
    fn is_in_trash(&self) -> bool {
        let is_it = || {
            disk::plain_file(&self.trashed).is_some_and(|now| {
                now.len() == self.seen.size
                    // Edited where it lies.
                    || Mark::of(&self.trashed).is_ok_and(|now| self.seen.is(&now))
            })
        };
        match self.state {
            EntryState::Restored => false,
            EntryState::InTrash => is_it(),
            EntryState::Planned => is_it() && !self.is_at_original(),
        }
    }

    fn entry(&self) -> Entry {
        Entry {
            original: self.original.clone(),
            trashed: self.trashed.clone(),
            kept: self.kept.clone(),
            size: self.seen.size,
            state: EntryState::InTrash,
        }
    }
}

impl KeptName {
    /// The file under the new name is the kept one.
    pub fn is_there(&self) -> bool {
        Mark::of(&self.to).is_ok_and(|now| self.seen.is(&now) || self.seen.looks_like(&now))
    }

    /// The kept file still has its new name.
    fn holds(&self) -> bool {
        let Ok(now) = Mark::of(&self.to) else {
            return false;
        };
        if disk::is_there(&self.from) {
            // The restored original can look just like it.
            return self.done && self.seen.is(&now);
        }
        // An editor can have saved a new file in its place.
        self.done || self.is_there()
    }
}

impl Record {
    pub fn file(&self, folder: &Path) -> PathBuf {
        folder.join(format!("{}.json", self.id))
    }

    pub fn write(&self, folder: &Path) -> io::Result<()> {
        disk::write_whole(&self.file(folder), &serde_json::to_vec(self)?)
    }

    /// Only for a clean-up that moved nothing.
    pub fn remove(&self, folder: &Path) {
        let _ = fs::remove_file(sys::real(&self.file(folder)));
    }

    /// Works out from the disk what a run that was cut short had done. True when that changed anything.
    pub fn settle(&mut self) -> bool {
        let mut changed = false;
        self.entries.retain_mut(|item| {
            if item.state != EntryState::Planned {
                return true;
            }
            if item.is_in_trash() {
                item.state = EntryState::InTrash;
                changed = true;
            } else if !disk::is_there(&item.trashed) && item.is_at_original() {
                changed = true;
                return false;
            }
            true
        });
        self.renames.retain_mut(|name| {
            if name.done {
                return true;
            }
            if name.holds() {
                name.done = true;
                changed = true;
            } else if disk::is_there(&name.from) {
                changed = true;
                return false;
            }
            true
        });
        changed
    }

    pub fn batch(&self, entries: Vec<Entry>) -> Batch {
        Batch {
            id: self.id.clone(),
            when_ms: self.when_ms,
            root: self.root.clone(),
            place: self.place.clone(),
            entries,
            renamed: (self.renames.iter())
                .filter(|name| name.holds())
                .map(|name| Renamed {
                    from: name.from.clone(),
                    to: name.to.clone(),
                })
                .collect(),
        }
    }
}

/// Every record in `folder`, newest first. One that cannot be read is left where it is.
pub(super) fn load_all(folder: &Path) -> Vec<Record> {
    let Ok(files) = fs::read_dir(sys::real(folder)) else {
        return Vec::new();
    };
    let mut records: Vec<Record> = files
        .flatten()
        .map(|file| file.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "json")
        })
        .filter_map(|path| serde_json::from_slice(&disk::read_whole(&path).ok()?).ok())
        .collect();
    records.sort_by_key(|record| std::cmp::Reverse((record.order, record.when_ms)));
    records
}

/// The entries of each record whose file is in the trash folder. When two
/// clean-ups name one path there, the file is the newer one's.
pub(super) fn in_trash(records: &[Record]) -> Vec<Vec<Entry>> {
    let mut claimed = HashSet::new();
    records
        .iter()
        .map(|record| {
            (record.entries.iter())
                .filter(|item| item.is_in_trash() && claimed.insert(paths::key(&item.trashed)))
                .map(Item::entry)
                .collect()
        })
        .collect()
}

/// The folders that dupe made for any of `records`, by key.
pub(super) fn made(records: &[Record]) -> HashSet<String> {
    records
        .iter()
        .flat_map(|record| record.made.clone())
        .collect()
}

/// A file of each folder that `records` moved files to, there or not.
pub(super) fn one_file_per_folder(records: &[Record]) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    (records.iter().flat_map(|record| &record.entries))
        .filter(|item| {
            item.trashed
                .parent()
                .is_some_and(|folder| seen.insert(folder))
        })
        .map(|item| item.trashed.clone())
        .collect()
}
