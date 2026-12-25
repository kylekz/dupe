//! Out of the trash folder.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::{Path, PathBuf},
};

use super::{
    EntryState, Renamed, Report, Trouble,
    disk::{self, Mover, Stop},
    keys, paths,
    place::{MAX_TRIES, free_name},
    record::{self, Item, KeptName, Record},
};

/// Restores the files `trashed` of the clean-up `records[index]`.
pub(super) fn run(folder: &Path, records: &[Record], index: usize, trashed: &[PathBuf]) -> Report {
    let in_trash = record::in_trash(records).swap_remove(index);
    let present = keys(in_trash.iter().map(|entry| &entry.trashed));
    let made = record::made(records);
    let mut record = records[index].clone();
    let items: HashMap<String, usize> = (record.entries.iter().enumerate())
        .map(|(index, item)| (paths::key(&item.trashed), index))
        .filter(|(key, _)| present.contains(key))
        .collect();
    let mut back = Back {
        mover: Mover::new(folder),
        kept: std::mem::take(&mut record.renames)
            .into_iter()
            .map(|name| (paths::key(&name.to), name))
            .collect(),
        own_names: Vec::new(),
    };
    // Its drive may be away, or another one may have its letter. Making the
    // folder anew there would scatter the files.
    let no_root = (!disk::is_folder(&record.root)).then(|| {
        Trouble::Other(format!(
            "The folder it came from is not there: {}. Connect its drive or make the folder, \
             then try again.",
            record.root.display()
        ))
    });
    let mut report = Report::default();
    for path in trashed {
        let result = match (items.get(&paths::key(path)), &no_root) {
            (None, _) => Err(Trouble::Changed),
            (Some(_), Some(trouble)) => Err(trouble.clone()),
            (Some(&item), None) => {
                let item = &mut record.entries[item];
                let name = format!("{}-{}r", record.id, item.number);
                back.restore(item, &name)
            }
        };
        match result {
            Ok(elsewhere) => {
                disk::remove_empty_folders(path, &made);
                report.done.push(path.clone());
                report.elsewhere.extend(elsewhere);
            }
            Err(trouble) => report.failed.push((path.clone(), trouble)),
        }
    }
    let still_gone = keys(
        (record.entries.iter())
            .filter(|item| item.state != EntryState::Restored)
            .map(|item| &item.kept),
    );
    back.give_back_names(&still_gone);
    report.own_names = back.own_names;
    record.renames = back.kept.into_values().collect();
    // Whether a file is in the trash folder is read from the disk, so this may fail.
    let _ = record.write(folder);
    report
}

/// A restore at work.
struct Back<'a> {
    mover: Mover<'a>,
    /// The kept files that got a new name, by the key of it.
    kept: BTreeMap<String, KeptName>,
    /// The ones that have their own name again.
    own_names: Vec<Renamed>,
}

impl Back<'_> {
    /// Puts one file back. `name` is this move's own. Gives where the file is
    /// now when that is not its old path.
    fn restore(&mut self, item: &mut Item, name: &str) -> Result<Option<Renamed>, Trouble> {
        let original = item.original.clone();
        let folders = original.ancestors().skip(1);
        let missing: HashSet<String> = disk::not_there(folders).map(|f| paths::key(&f)).collect();
        if let Some(folder) = original.parent() {
            disk::make_folders(folder)?;
        }
        let made_way = self.make_way(&original)?;
        match self.carry(&item.trashed, &original, name) {
            Ok(to) => {
                item.state = EntryState::Restored;
                if made_way || to == original {
                    // Whatever kept file had this name has left it.
                    let left = self.kept.remove(&paths::key(&original));
                    self.own_names
                        .extend(left.filter(|_| made_way).map(own_name));
                }
                let elsewhere = to != original;
                Ok(elsewhere.then_some(Renamed { from: original, to }))
            }
            Err(trouble) => {
                if made_way && let Some(kept) = self.kept.get_mut(&paths::key(&original)) {
                    kept.done = self.mover.rename(&kept.from, &kept.to).is_ok();
                }
                disk::remove_empty_folders(&original, &missing);
                Err(trouble)
            }
        }
    }

    /// Gives a kept file that took the name `original` its own name back. True when it did.
    fn make_way(&mut self, original: &Path) -> Result<bool, Trouble> {
        let Some(name) = self.kept.get(&paths::key(original)) else {
            return Ok(false);
        };
        if !name.is_there() {
            return Ok(false);
        }
        match self.mover.rename(&name.to, &name.from) {
            Ok(()) => Ok(true),
            // Its own name is taken too, so it stays and the other gets the mark.
            Err(Stop::Taken) => Ok(false),
            Err(stop) => Err(stop.into()),
        }
    }

    /// Gives the kept files their own names back whose copies are all restored.
    /// `still_gone` holds the ones with a copy that is not. A name that is taken
    /// by now stays taken: the file is safe under the one it has.
    fn give_back_names(&mut self, still_gone: &HashSet<String>) {
        let mover = &mut self.mover;
        let own_names = &mut self.own_names;
        self.kept.retain(|_, name| {
            let back = !still_gone.contains(&paths::key(&name.from))
                && name.is_there()
                && mover.rename(&name.to, &name.from).is_ok();
            if back {
                own_names.push(own_name(name.clone()));
            }
            !back
        });
    }

    /// Moves the file to `original`, or beside it when something has the name.
    fn carry(&mut self, trashed: &Path, original: &Path, name: &str) -> Result<PathBuf, Trouble> {
        let mut to = original.to_path_buf();
        for _ in 0..MAX_TRIES {
            match self.mover.carry(trashed, &to, name, true) {
                Ok(()) => return Ok(to),
                Err(Stop::Taken) => {
                    to = free_name(original, "restored", |path| !disk::is_there(path))
                        .ok_or(Stop::Taken)?;
                }
                Err(Stop::Trouble(_)) if !disk::is_there(trashed) => return Err(Trouble::Changed),
                Err(stop) => return Err(stop.into()),
            }
        }
        Err(Stop::Taken.into())
    }
}

/// From the name a clean-up gave a kept file to its own.
fn own_name(name: KeptName) -> Renamed {
    Renamed {
        from: name.to,
        to: name.from,
    }
}
