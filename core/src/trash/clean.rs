//! Into the trash folder: the plan of a clean-up, and carrying it out.

use std::{
    collections::HashSet,
    io,
    path::{Path, PathBuf},
};

use super::{
    Batch, EntryState, MoveRequest, RenameRequest, Report, TrashPlace, Trouble, absolute,
    disk::{self, Mark, Mover, Stop},
    keys, paths,
    place::{self, MAX_TRIES, check_name, free_name},
    record::{self, Item, KeptName, Record},
};

/// Carries out the clean-up that `record` was made for. Errors only before anything moved.
pub(super) fn run(
    folder: &Path,
    earlier: &[Record],
    mut record: Record,
    moves: &[MoveRequest],
    renames: &[RenameRequest],
    on_file: &mut dyn FnMut(usize),
) -> io::Result<(Batch, Report)> {
    let mut report = Report::default();
    record.plan_moves(moves, &mut report);
    record.plan_renames(renames, &mut report);
    if !record.entries.is_empty() || !record.renames.is_empty() {
        record.write(folder)?;
    }
    let _ = disk::point("planned");

    let in_trash = record::in_trash(earlier);
    let mut run = Run {
        mover: Mover::new(folder),
        folder,
        record,
        in_trash: keys(in_trash.iter().flatten().map(|entry| &entry.trashed)),
        out_of_reach: Vec::new(),
    };
    let mut stayed = HashSet::new();
    for (number, request) in moves.iter().enumerate() {
        let entries = &run.record.entries;
        if let Ok(index) = entries.binary_search_by_key(&number, |item| item.number) {
            match run.move_one(index, request) {
                Ok(()) => {
                    run.record.entries[index].state = EntryState::InTrash;
                    report.done.push(request.path.clone());
                }
                Err(stop) => {
                    // With a copy left behind it stays planned, to be looked at again later.
                    if !matches!(stop, Stop::LeftCopy(_)) {
                        stayed.insert(number);
                    }
                    report.failed.push((request.path.clone(), stop.into()));
                }
            }
        }
        on_file(number + 1);
    }

    let Run {
        mut mover,
        mut record,
        ..
    } = run;
    let made = record::made(std::slice::from_ref(&record));
    record.entries.retain(|item| {
        let stayed = stayed.contains(&item.number);
        if stayed {
            disk::remove_empty_folders(&item.trashed, &made);
        }
        !stayed
    });
    // A kept file may now take the name of one that left, and look just like
    // it. What moved must be on disk before that, or a crash could mix them up.
    if !record.renames.is_empty() {
        match record.write(folder) {
            Ok(()) => rename_kept(&mut mover, &mut record, &mut report),
            Err(error) => {
                for name in record.renames.drain(..) {
                    report.failed.push((name.from, disk::no_record(&error)));
                }
            }
        }
    }
    if record.entries.is_empty() && record.renames.is_empty() {
        let _ = record.remove(folder);
    } else {
        // The files are where they are: a record that is behind is worked out from them.
        let _ = record.write(folder);
    }
    let entries = record::in_trash(std::slice::from_ref(&record)).remove(0);
    Ok((record.batch(entries), report))
}

impl Record {
    /// Adds an entry for each file that is there, with a free name for it.
    /// Whether it may go is looked at right before it does.
    fn plan_moves(&mut self, moves: &[MoveRequest], report: &mut Report) {
        let mut names = HashSet::new();
        let mut looked_at = HashSet::new();
        for (number, request) in moves.iter().enumerate() {
            let planned = absolute(&request.path).and_then(|original| {
                Ok((Mark::of(&original)?, absolute(&request.kept)?, original))
            });
            let (seen, kept, original) = match planned {
                Ok(planned) => planned,
                Err(error) => {
                    report.failed.push((request.path.clone(), gone_or(&error)));
                    continue;
                }
            };
            let (_, wanted) = self.spot(&original);
            let trashed = free_name(&wanted, "", |path| {
                !names.contains(&paths::key(path)) && !disk::is_there(path)
            })
            .unwrap_or(wanted);
            names.insert(paths::key(&trashed));
            let folders = trashed.ancestors().skip(1);
            let folders = folders.take_while(|folder| looked_at.insert(paths::key(folder)));
            let missing = disk::not_there(folders);
            self.made.extend(missing.map(|folder| paths::key(&folder)));
            self.entries.push(Item {
                number,
                original,
                trashed,
                kept,
                state: EntryState::Planned,
                seen,
                sent: false,
            });
        }
    }

    fn plan_renames(&mut self, renames: &[RenameRequest], report: &mut Report) {
        for request in renames {
            let planned = if check_name(&request.new_name).is_err() {
                Err(Trouble::Other(
                    "The new name is not one Windows allows.".into(),
                ))
            } else {
                absolute(&request.path)
                    .and_then(|from| Ok((Mark::of(&from)?, from)))
                    .map_err(|error| gone_or(&error))
            };
            match planned {
                Ok((seen, from)) => self.renames.push(KeptName {
                    to: from.with_file_name(&request.new_name),
                    from,
                    done: false,
                    seen,
                }),
                Err(trouble) => report.failed.push((request.path.clone(), trouble)),
            }
        }
    }

    /// The trash folder for `original`, and the name it would like there.
    pub(super) fn spot(&self, original: &Path) -> (PathBuf, PathBuf) {
        let name = original.file_name().map(PathBuf::from).unwrap_or_default();
        let (root, rel) = match paths::below(&self.root, original) {
            Some(rel) if !rel.as_os_str().is_empty() => (self.root.as_path(), rel),
            // Not in the scanned folder: treated as if it were at its top.
            _ => match self.place {
                TrashPlace::NextToFile { .. } => (original.parent().unwrap_or(&self.root), name),
                _ => (self.root.as_path(), name),
            },
        };
        (
            place::trash_folder(root, &self.place, &rel),
            place::destination(root, &self.place, &rel),
        )
    }

    /// Whether `path` is in the trash folder this clean-up uses.
    fn is_trash(&self, path: &Path) -> bool {
        match &self.place {
            TrashPlace::InScanned { name } => paths::below(&self.root.join(name), path).is_some(),
            TrashPlace::NextToFile { name } => paths::below(&self.root, path).is_some_and(|rel| {
                (rel.parent().into_iter().flat_map(Path::components))
                    .any(|part| paths::fold(part.as_os_str()) == paths::fold(name.as_ref()))
            }),
            TrashPlace::Folder { path: folder } => paths::below(folder, path).is_some(),
        }
    }
}

/// A clean-up at work.
struct Run<'a> {
    mover: Mover<'a>,
    folder: &'a Path,
    record: Record,
    /// What earlier clean-ups have in their trash folders, by key.
    in_trash: HashSet<String>,
    /// Trash folders that could not be made or went away, so that each file
    /// does not wait for the same drive again.
    out_of_reach: Vec<(PathBuf, Trouble)>,
}

impl Run<'_> {
    fn move_one(&mut self, index: usize, request: &MoveRequest) -> Result<(), Stop> {
        self.check(index, request).map_err(Stop::Trouble)?;
        // Someone may have cleared dupe's folder in the meantime.
        if !disk::is_there(&self.record.file(self.folder)) {
            self.write_record()?;
        }
        let (trash, _) = self.record.spot(&self.record.entries[index].original);
        if let Some((_, trouble)) = (self.out_of_reach.iter()).find(|(folder, _)| *folder == trash)
        {
            return Err(Stop::Trouble(trouble.clone()));
        }
        let result = self.place(index);
        if let Err(Stop::Trouble(trouble)) = &result
            && !disk::is_folder(&trash)
        {
            self.out_of_reach.push((trash, trouble.clone()));
        }
        result?;

        // Two names for one file can get past every check on some network
        // drives. If the copy that stays left with this one, bring it back.
        let item = &self.record.entries[index];
        if disk::plain_file(&item.kept).is_none() {
            let name = format!("{}-{}b", self.record.id, item.number);
            if self
                .mover
                .carry(&item.trashed, &item.original, &name, true)
                .is_ok()
            {
                return Err(Stop::Trouble(Trouble::KeptMissing));
            }
        }
        Ok(())
    }

    /// Everything that can hold a file back: both files are what the scan saw,
    /// they are two files, and the one that stays is not in a trash folder.
    fn check(&self, index: usize, request: &MoveRequest) -> Result<(), Trouble> {
        let Item { original, kept, .. } = &self.record.entries[index];
        let now = disk::plain_file(original).ok_or(Trouble::Changed)?;
        if !disk::is_as_scanned(&now, request.size, request.modified_ms) {
            return Err(Trouble::Changed);
        }
        if self.is_trash(original) {
            return Err(Trouble::Other("It is already in the trash folder.".into()));
        }
        if disk::is_cloud_only(&now) {
            return Err(Trouble::Other(
                "It is only in the cloud now. Dupe leaves such files alone.".into(),
            ));
        }
        let now = disk::plain_file(kept).ok_or(Trouble::KeptMissing)?;
        if !disk::is_as_scanned(&now, request.kept_size, request.kept_modified_ms) {
            return Err(Trouble::KeptChanged);
        }
        if self.is_trash(kept) {
            return Err(Trouble::Other(
                "The copy that would stay is itself in the trash folder.".into(),
            ));
        }
        match disk::is_same_file(original, kept) {
            Ok(false) => Ok(()),
            Ok(true) => Err(Trouble::Other(
                "It is the same file as the copy that stays, under another name or path. \
                 There is only one."
                    .into(),
            )),
            Err(error) => Err(disk::trouble(&error)),
        }
    }

    /// In this clean-up's trash folder, or moved to its own by an earlier one.
    fn is_trash(&self, path: &Path) -> bool {
        self.record.is_trash(path) || self.in_trash.contains(&paths::key(path))
    }

    /// Moves the entry's file to its place in the trash folder, or under the
    /// next free name when something took that one since.
    fn place(&mut self, index: usize) -> Result<(), Stop> {
        let item = &self.record.entries[index];
        let (_, wanted) = self.record.spot(&item.original);
        let name = format!("{}-{}", self.record.id, item.number);
        for _ in 0..MAX_TRIES {
            let item = &self.record.entries[index];
            if let Some(folder) = item.trashed.parent() {
                disk::make_folders(folder)?;
            }
            match self
                .mover
                .carry(&item.original, &item.trashed, &name, false)
            {
                Err(Stop::Taken) => {}
                Err(Stop::Trouble(_)) if !disk::is_there(&item.original) => {
                    return Err(Stop::Trouble(Trouble::Changed));
                }
                other => return other,
            }
            let names = keys(self.record.entries.iter().map(|item| &item.trashed));
            let free = free_name(&wanted, "", |path| {
                !names.contains(&paths::key(path)) && !disk::is_there(path)
            })
            .ok_or(Stop::Taken)?;
            // On record before the move, or a crash would leave it unlisted.
            let taken = std::mem::replace(&mut self.record.entries[index].trashed, free);
            if let Err(stop) = self.write_record() {
                self.record.entries[index].trashed = taken;
                return Err(stop);
            }
        }
        Err(Stop::Taken)
    }

    fn write_record(&self) -> Result<(), Stop> {
        (self.record.write(self.folder)).map_err(|error| Stop::Trouble(disk::no_record(&error)))
    }
}

fn gone_or(error: &io::Error) -> Trouble {
    match error.kind() {
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => Trouble::Changed,
        _ => disk::trouble(error),
    }
}

/// Gives the kept files their new names, and keeps on record only those that got one.
fn rename_kept(mover: &mut Mover, record: &mut Record, report: &mut Report) {
    let left = keys(record.entries.iter().map(|item| &item.original));
    let stayed = keys(report.failed.iter().map(|(path, _)| path));
    record.renames.retain_mut(|name| {
        if !Mark::of(&name.from).is_ok_and(|now| name.seen.looks_like(&now)) {
            report.failed.push((name.from.clone(), Trouble::Changed));
            return false;
        }
        let trouble = match mover.rename(&name.from, &name.to) {
            Ok(()) => {
                name.done = true;
                // On FAT a file's number changes with its name.
                if let Ok(seen) = Mark::of(&name.to) {
                    name.seen = seen;
                }
                return true;
            }
            Err(Stop::Taken) => {
                let to = paths::key(&name.to);
                if stayed.contains(&to) && !left.contains(&to) {
                    // By a file that could not leave, and the report says so.
                    return false;
                }
                Trouble::Other(
                    "Another file has the name it would get, so it keeps its own.".into(),
                )
            }
            Err(stop) => stop.into(),
        };
        report.failed.push((name.from.clone(), trouble));
        false
    });
}
