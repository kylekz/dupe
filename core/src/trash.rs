//! Moving files to the trash folder and back. Nothing here deletes or overwrites a file.
//!
//! How that holds:
//! - Every move is a rename that fails when the name is taken. To another drive
//!   it is a copy under a temporary name, compared byte for byte with the
//!   original, put in place by such a rename, and only then is the original removed.
//! - Before the first move the whole plan is on disk. After a crash the plan and
//!   the files together tell what happened, so no entry has to be up to date.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    ffi::{OsStr, OsString},
    fmt, fs, io,
    path::{Component, Path, PathBuf},
    thread,
    time::{Duration, Instant, SystemTime},
};

use serde::{Deserialize, Serialize};

mod disk;
pub(crate) mod paths;
mod record;
#[cfg(unix)]
#[path = "trash/unix.rs"]
mod sys;
#[cfg(windows)]
#[path = "trash/windows.rs"]
mod sys;
#[cfg(test)]
mod tests;

use disk::{Mark, Mover, Stop};
pub(crate) use disk::{read_whole, set_aside, write_whole};
use record::{Item, KeptName, Record};

/// Where duplicates go.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum TrashPlace {
    /// `<root>\<name>\<relative folder>\file.jpg`
    InScanned { name: String },
    /// `<file's folder>\<name>\file.jpg`
    NextToFile { name: String },
    /// `<path>\<relative folder>\file.jpg`
    Folder {
        #[serde(with = "paths::text")]
        path: PathBuf,
    },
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
    if name.is_empty() {
        return Err(NameProblem::Empty);
    }
    if name == "." || name == ".." || is_device(name) {
        return Err(NameProblem::Reserved);
    }
    if let Some(character) = name
        .chars()
        .find(|c| c.is_control() || r#"\/:*?"<>|"#.contains(*c))
    {
        return Err(NameProblem::Character(character));
    }
    if name.ends_with(['.', ' ']) {
        return Err(NameProblem::Ending);
    }
    if name.encode_utf16().count() > MAX_NAME {
        return Err(NameProblem::TooLong);
    }
    Ok(())
}

/// The names Windows gives to devices in every folder, whatever follows a dot.
fn is_device(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default();
    let stem = stem.trim_end_matches(' ').to_ascii_uppercase();
    if ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].contains(&stem.as_str()) {
        return true;
    }
    let number = stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"));
    let mut number = number.unwrap_or_default().chars();
    matches!(
        (number.next(), number.next()),
        (Some('0'..='9' | '¹' | '²' | '³'), None)
    )
}

/// Why a trash folder cannot be used for a scanned folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaceProblem {
    Name(NameProblem),
    /// Not a full path, from the drive or the share down.
    NotFull,
    /// It is the scanned folder, or a folder that holds it: files would land
    /// among the photos and be found again.
    HoldsScanned,
}

impl fmt::Display for PlaceProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Name(_) => "This name cannot be used for a folder. Choose another one.",
            Self::NotFull => "The trash folder needs a full path, starting with its drive.",
            Self::HoldsScanned => {
                "The trash folder holds the folder you are cleaning up. Choose another one."
            }
        })
    }
}

/// Whether `place` can take files from `root`. It does not look at whether the
/// folder can be made or written to: only a move can tell.
pub fn check_place(root: &Path, place: &TrashPlace) -> Result<(), PlaceProblem> {
    let trash = match place {
        TrashPlace::InScanned { name } => {
            check_name(name).map_err(PlaceProblem::Name)?;
            root.join(name)
        }
        TrashPlace::NextToFile { name } => {
            return check_name(name).map_err(PlaceProblem::Name);
        }
        TrashPlace::Folder { path } => {
            for part in path.components() {
                match part {
                    Component::ParentDir => return Err(PlaceProblem::NotFull),
                    // dupe could make such a folder, and Explorer could not open it.
                    Component::Normal(name) if cfg!(windows) => {
                        check_name(&name.to_string_lossy()).map_err(PlaceProblem::Name)?;
                    }
                    _ => {}
                }
            }
            if !path.is_absolute() {
                return Err(PlaceProblem::NotFull);
            }
            path.clone()
        }
    };
    let holds = |trash: &Path, root: &Path| paths::below(trash, root).is_some();
    if holds(&trash, root) || holds(&paths::resolved(&trash), &paths::resolved(root)) {
        return Err(PlaceProblem::HoldsScanned);
    }
    Ok(())
}

/// Where `rel` (a file relative to `root`) goes, before any ` (2)` for a name already taken there.
pub fn destination(root: &Path, place: &TrashPlace, rel: &Path) -> PathBuf {
    // Joining a full path, or one with "..", would lead out of the trash folder.
    let rel: PathBuf = rel
        .components()
        .filter(|part| matches!(part, Component::Normal(_)))
        .collect();
    trash_folder(root, place, &rel).join(match place {
        TrashPlace::InScanned { .. } | TrashPlace::Folder { .. } => rel.as_os_str(),
        TrashPlace::NextToFile { .. } => rel.file_name().unwrap_or_default(),
    })
}

/// The trash folder itself, for the file `rel`.
fn trash_folder(root: &Path, place: &TrashPlace, rel: &Path) -> PathBuf {
    match place {
        TrashPlace::InScanned { name } => root.join(name),
        TrashPlace::NextToFile { name } => {
            let folder = rel.parent().unwrap_or(Path::new(""));
            root.join(folder).join(name)
        }
        TrashPlace::Folder { path } => path.clone(),
    }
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
    #[serde(with = "paths::text")]
    pub original: PathBuf,
    #[serde(with = "paths::text")]
    pub trashed: PathBuf,
    /// Where the copy that stayed was then. [`Batch::renamed`] has its name now.
    #[serde(with = "paths::text")]
    pub kept: PathBuf,
    pub size: u64,
    pub state: EntryState,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Renamed {
    #[serde(with = "paths::text")]
    pub from: PathBuf,
    #[serde(with = "paths::text")]
    pub to: PathBuf,
}

/// One clean-up.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Batch {
    pub id: String,
    /// Milliseconds since 1970 UTC.
    pub when_ms: i64,
    #[serde(with = "paths::text")]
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

/// How it went, by the paths that were asked for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    pub done: Vec<PathBuf>,
    /// These stayed where they were. A kept file in here only stayed under its old name.
    pub failed: Vec<(PathBuf, Trouble)>,
    /// Restored files whose old name was taken: from the old path to where they are now.
    pub elsewhere: Vec<Renamed>,
}

/// The record of every clean-up, one JSON file per [`Batch`] in a folder of
/// dupe's own, written before anything moves so a crash loses nothing.
#[derive(Debug, Clone)]
pub struct Journal {
    dir: PathBuf,
}

/// How many names to try before giving up on a file.
const MAX_TRIES: usize = 10_000;
/// The longest file name: UTF-16 units on Windows, bytes elsewhere.
const MAX_NAME: usize = 255;
/// How often a long run brings its record up to date.
const CHECKPOINT: Duration = Duration::from_secs(2);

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

        let mut report = Report::default();
        let mut record = self.new_record(&root, place);
        let planned = record.plan_moves(moves, &mut report);
        record.plan_renames(renames, &mut report);
        if !record.entries.is_empty() || !record.renames.is_empty() {
            record.write(&self.dir)?;
        }
        let _ = disk::point("planned");

        let mut run = Run {
            mover: Mover::new(&self.dir),
            folder: &self.dir,
            record,
            written: Instant::now(),
            out_of_reach: Vec::new(),
        };
        let mut full = false;
        let mut failed = HashSet::new();
        for (index, request) in moves.iter().enumerate() {
            if let Some(item) = planned[index] {
                let result = if full {
                    Err(Stop::Trouble(Trouble::DiskFull))
                } else {
                    run.move_one(item, request)
                };
                match result {
                    Ok(()) => {
                        run.record.entries[item].state = EntryState::InTrash;
                        report.done.push(request.path.clone());
                    }
                    Err(stop) => {
                        // With a copy left behind it stays planned, to be looked at again later.
                        if !matches!(stop, Stop::LeftCopy(_)) {
                            failed.insert(item);
                        }
                        let trouble = match stop {
                            Stop::Taken => no_name(),
                            Stop::Trouble(trouble) | Stop::LeftCopy(trouble) => trouble,
                        };
                        full |= trouble == Trouble::DiskFull;
                        report.failed.push((request.path.clone(), trouble));
                    }
                }
                run.checkpoint();
            }
            on_file(index + 1);
        }

        let Run {
            mut mover,
            mut record,
            ..
        } = run;
        let made = keys(&record.made);
        let mut item = 0;
        record.entries.retain(|entry| {
            let failed = failed.contains(&item);
            if failed {
                remove_empty_folders(&entry.trashed, &made);
            }
            item += 1;
            !failed
        });
        // A kept file may now take the name of one that left, and look just like
        // it. What moved must be on disk before that, or a crash could mix them up.
        if !record.renames.is_empty() {
            match record.write(&self.dir) {
                Ok(()) => rename_kept(&mut mover, &mut record, &mut report),
                Err(error) => {
                    for name in record.renames.drain(..) {
                        report.failed.push((name.from, disk::no_record(&error)));
                    }
                }
            }
        }
        if record.entries.is_empty() && record.renames.is_empty() {
            record.remove(&self.dir);
        } else {
            // The files are where they are: a record that is behind is worked out from them.
            let _ = record.write(&self.dir);
        }
        let entries = record::in_trash(std::slice::from_ref(&record)).remove(0);
        Ok((record.batch(entries), report))
    }

    /// Every clean-up with a file still in a trash folder, newest first. Entries
    /// whose trashed file is gone are left out.
    pub fn batches(&self) -> Vec<Batch> {
        let records = record::load_all(&self.dir);
        let entries = record::in_trash(&records);
        (records.iter().zip(entries))
            .filter(|(_, entries)| !entries.is_empty())
            .map(|(record, entries)| record.batch(entries))
            .collect()
    }

    /// Puts files (`trashed` paths of the batch) back where they came from. When a
    /// kept file took the old name, it gets its own name back first. When something
    /// else has it, the file comes back beside it with a ` (restored)` mark, and
    /// [`Report::elsewhere`] says so.
    pub fn restore(&self, batch: &str, trashed: &[PathBuf]) -> io::Result<Report> {
        let lock = self.lock()?;
        if lock.alone {
            self.settle();
        }
        let records = record::load_all(&self.dir);
        let (mut record, present) = find(&records, batch)?;
        let made = keys(records.iter().flat_map(|record| &record.made));
        let items: HashMap<String, usize> = (record.entries.iter().enumerate())
            .map(|(index, item)| (paths::key(&item.trashed), index))
            .filter(|(key, _)| present.contains(key))
            .collect();
        let mut kept: BTreeMap<String, KeptName> = std::mem::take(&mut record.renames)
            .into_iter()
            .map(|name| (paths::key(&name.to), name))
            .collect();
        let mut mover = Mover::new(&self.dir);
        let mut report = Report::default();
        let mut full = false;
        for path in trashed {
            let result = match items.get(&paths::key(path)) {
                None => Err(Trouble::Changed),
                Some(_) if full => Err(Trouble::DiskFull),
                Some(&item) => {
                    let item = &mut record.entries[item];
                    let name = format!("{}-{}r", record.id, item.number);
                    restore_one(&mut mover, item, &mut kept, &name)
                }
            };
            match result {
                Ok(moved) => {
                    remove_empty_folders(path, &made);
                    report.done.push(path.clone());
                    report.elsewhere.extend(moved);
                }
                Err(trouble) => {
                    full |= trouble == Trouble::DiskFull;
                    report.failed.push((path.clone(), trouble));
                }
            }
        }
        record.renames = kept.into_values().collect();
        // Whether a file is in the trash folder is read from the disk, so this may fail.
        let _ = record.write(&self.dir);
        Ok(report)
    }

    /// Notes that these trashed files were sent to the system's recycle bin.
    /// One that is still in the trash folder stays on record.
    pub fn forget(&self, batch: &str, trashed: &[PathBuf]) -> io::Result<()> {
        let _lock = self.lock()?;
        let records = record::load_all(&self.dir);
        let (mut record, _) = find(&records, batch)?;
        let gone = keys(trashed.iter().filter(|path| !disk::is_there(path)));
        record
            .entries
            .retain(|item| !gone.contains(&paths::key(&item.trashed)));
        record.write(&self.dir)?;
        let made = keys(records.iter().flat_map(|record| &record.made));
        for path in trashed {
            remove_empty_folders(path, &made);
        }
        Ok(())
    }

    /// The trash folders clean-ups under `root` used, for [`crate::scan::ScanOptions::exclude`].
    /// Never `root` itself or a folder that holds it.
    pub fn trash_folders(&self, root: &Path) -> Vec<PathBuf> {
        let mut seen = HashSet::new();
        let mut folders = Vec::new();
        for record in record::load_all(&self.dir) {
            let here = paths::below(root, &record.root).is_some();
            for folder in record.folders {
                let inside = paths::below(root, &folder).is_some();
                let holds = paths::below(&folder, root).is_some();
                if (here || inside) && !holds && seen.insert(paths::key(&folder)) {
                    folders.push(folder);
                }
            }
        }
        folders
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
        Mover::new(&self.dir).settle();
        for mut record in record::load_all(&self.dir) {
            if record.settle() {
                let _ = record.write(&self.dir);
            }
        }
    }

    fn new_record(&self, root: &Path, place: &TrashPlace) -> Record {
        let newest = record::load_all(&self.dir)
            .first()
            .map(|record| record.order);
        let order = newest.map_or(1, |newest| newest.saturating_add(1));
        let when_ms = disk::to_ms(SystemTime::now());
        Record {
            id: format!("{when_ms}-{order}"),
            order,
            when_ms,
            root: root.to_path_buf(),
            place: place.clone(),
            entries: Vec::new(),
            renames: Vec::new(),
            folders: Vec::new(),
            made: Vec::new(),
        }
    }
}

fn keys<'a>(paths: impl IntoIterator<Item = &'a PathBuf>) -> HashSet<String> {
    paths.into_iter().map(|path| paths::key(path)).collect()
}

/// The record called `batch`, with the keys of its files that are in the trash folder.
fn find(records: &[Record], batch: &str) -> io::Result<(Record, HashSet<String>)> {
    let index = records
        .iter()
        .position(|record| record.id == batch)
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "dupe has no record of this clean-up any more. Its files are still in the trash folder.",
            )
        })?;
    let present = record::in_trash(records).swap_remove(index);
    let present = keys(present.iter().map(|entry| &entry.trashed));
    Ok((records[index].clone(), present))
}

impl Record {
    /// Adds an entry for each file that can go, with a free name for it. Gives
    /// each request's place in `entries`; the others are in `report`.
    fn plan_moves(&mut self, moves: &[MoveRequest], report: &mut Report) -> Vec<Option<usize>> {
        let mut names = HashSet::new();
        let mut folders = HashSet::new();
        let mut looked_at = HashSet::new();
        moves
            .iter()
            .enumerate()
            .map(|(number, request)| {
                let planned = absolute(&request.path)
                    .and_then(|original| Ok((Mark::of(&original)?, original)))
                    .map_err(|error| gone_or(&error))
                    .and_then(|(seen, original)| {
                        if !is_as_scanned(request, &seen) {
                            return Err(Trouble::Changed);
                        }
                        if self.is_trash(&original) {
                            return Err(Trouble::Other(
                                "It is already in the trash folder.".into(),
                            ));
                        }
                        Ok((seen, original))
                    });
                let (seen, original) = match planned {
                    Ok(planned) => planned,
                    Err(trouble) => {
                        report.failed.push((request.path.clone(), trouble));
                        return None;
                    }
                };
                let (folder, wanted) = self.spot(&original);
                let trashed = free_name(&wanted, "", |path| {
                    !names.contains(&paths::key(path)) && !disk::is_there(path)
                })
                .unwrap_or(wanted);
                names.insert(paths::key(&trashed));
                if folders.insert(paths::key(&folder)) {
                    self.folders.push(folder);
                }
                let missing = trashed
                    .ancestors()
                    .skip(1)
                    .take_while(|folder| looked_at.insert(paths::key(folder)));
                self.made.extend(not_there(missing));
                self.entries.push(Item {
                    number,
                    original,
                    trashed,
                    kept: request.kept.clone(),
                    state: EntryState::Planned,
                    seen,
                });
                Some(self.entries.len() - 1)
            })
            .collect()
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
    fn spot(&self, original: &Path) -> (PathBuf, PathBuf) {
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
            trash_folder(root, &self.place, &rel),
            destination(root, &self.place, &rel),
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
    written: Instant,
    /// Trash folders that could not be made or went away, so that each file
    /// does not wait for the same drive again.
    out_of_reach: Vec<(PathBuf, Trouble)>,
}

impl Run<'_> {
    fn move_one(&mut self, index: usize, request: &MoveRequest) -> Result<(), Stop> {
        self.check(index, request).map_err(Stop::Trouble)?;
        let original = self.record.entries[index].original.clone();
        let (trash, _) = self.record.spot(&original);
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
        if disk::plain_file(&request.kept).is_none() {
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

    /// Whether the file is still the one that was scanned, and its copy is still there.
    fn check(&self, index: usize, request: &MoveRequest) -> Result<(), Trouble> {
        let item = &self.record.entries[index];
        let Some(meta) = disk::plain_file(&item.original) else {
            return Err(Trouble::Changed);
        };
        if !item.looks_unchanged() {
            return Err(Trouble::Changed);
        }
        if disk::is_cloud_only(&meta) {
            return Err(Trouble::Other(
                "It is only in the cloud now. dupe leaves such files alone.".into(),
            ));
        }
        let Some(kept) = disk::plain_file(&request.kept) else {
            return Err(Trouble::KeptMissing);
        };
        if kept.len() == 0 && request.size > 0 {
            return Err(Trouble::KeptMissing);
        }
        if absolute(&request.kept).is_ok_and(|kept| self.record.is_trash(&kept)) {
            return Err(Trouble::Other(
                "The copy that would stay is itself in the trash folder.".into(),
            ));
        }
        match disk::is_same_file(&item.original, &request.kept) {
            Ok(false) => Ok(()),
            Ok(true) => Err(Trouble::Other(
                "It is the same file as the copy that stays, under another name or path. \
                 There is only one."
                    .into(),
            )),
            Err(error) => Err(disk::trouble(&error)),
        }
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
                disk::make_folders(folder).map_err(|error| Stop::Trouble(no_folder(&error)))?;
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
            let names: HashSet<String> = (self.record.entries.iter())
                .map(|item| paths::key(&item.trashed))
                .collect();
            let free = free_name(&wanted, "", |path| {
                !names.contains(&paths::key(path)) && !disk::is_there(path)
            })
            .ok_or(Stop::Taken)?;
            // On record before the move, or a crash would leave it unlisted.
            let taken = std::mem::replace(&mut self.record.entries[index].trashed, free);
            if let Err(error) = self.record.write(self.folder) {
                self.record.entries[index].trashed = taken;
                return Err(Stop::Trouble(disk::no_record(&error)));
            }
        }
        Err(Stop::Taken)
    }

    fn checkpoint(&mut self) {
        if self.written.elapsed() >= CHECKPOINT {
            let _ = self.record.write(self.folder);
            self.written = Instant::now();
        }
    }
}

fn is_as_scanned(request: &MoveRequest, seen: &Mark) -> bool {
    seen.size == request.size
        && (request.modified_ms.is_none() || disk::same_time(seen.modified_ms, request.modified_ms))
}

fn gone_or(error: &io::Error) -> Trouble {
    match error.kind() {
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => Trouble::Changed,
        _ => disk::trouble(error),
    }
}

fn no_name() -> Trouble {
    Trouble::Other("Every name it could get there is taken.".into())
}

fn no_folder(error: &io::Error) -> Trouble {
    match disk::trouble(error) {
        Trouble::Other(_) => Trouble::Other(format!(
            "The folder it would go to could not be made. The system said: {error}"
        )),
        other => other,
    }
}

/// Gives the kept files their new names, and keeps on record only those that got one.
fn rename_kept(mover: &mut Mover, record: &mut Record, report: &mut Report) {
    let entries = &record.entries;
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
                // When that is a file that could not leave, the report has it already.
                let stayed = (report.failed.iter()).any(|(path, _)| paths::same(path, &name.to));
                if stayed
                    && !entries
                        .iter()
                        .any(|item| paths::same(&item.original, &name.to))
                {
                    return false;
                }
                Trouble::Other(
                    "Another file has the name it would get, so it keeps its own.".into(),
                )
            }
            Err(Stop::Trouble(trouble) | Stop::LeftCopy(trouble)) => trouble,
        };
        report.failed.push((name.from.clone(), trouble));
        false
    });
}

/// Puts one file back. `kept` is the kept files under their new names, by
/// those; `name` is this move's own. Gives where the file is now when that is
/// not its old path.
fn restore_one(
    mover: &mut Mover,
    item: &mut Item,
    kept: &mut BTreeMap<String, KeptName>,
    name: &str,
) -> Result<Option<Renamed>, Trouble> {
    let original = &item.original;
    let missing: Vec<PathBuf> = not_there(original.ancestors().skip(1)).collect();
    let result = (|| {
        if let Some(folder) = original.parent() {
            disk::make_folders(folder).map_err(|error| no_folder(&error))?;
        }
        let key = paths::key(original);
        if let Some(name) = kept.get(&key).filter(|name| name.is_there()) {
            match mover.rename(&name.to, &name.from) {
                Ok(()) => {
                    kept.remove(&key);
                }
                // Its own name is taken too, so it stays and the other gets the mark.
                Err(Stop::Taken) => {}
                Err(Stop::Trouble(trouble) | Stop::LeftCopy(trouble)) => return Err(trouble),
            }
        }
        let mut to = original.clone();
        for _ in 0..MAX_TRIES {
            match mover.carry(&item.trashed, &to, name, true) {
                Ok(()) => return Ok(to),
                Err(Stop::Taken) => {
                    to = free_name(original, " (restored)", |path| !disk::is_there(path))
                        .ok_or_else(no_name)?;
                }
                Err(Stop::Trouble(_)) if !disk::is_there(&item.trashed) => {
                    return Err(Trouble::Changed);
                }
                Err(Stop::Trouble(trouble) | Stop::LeftCopy(trouble)) => return Err(trouble),
            }
        }
        Err(no_name())
    })();
    match result {
        Ok(to) => {
            item.state = EntryState::Restored;
            Ok((to != *original).then(|| Renamed {
                from: original.clone(),
                to,
            }))
        }
        Err(trouble) => {
            remove_empty_folders(original, &keys(&missing));
            Err(trouble)
        }
    }
}

/// The first of `folders`, from the inside out, up to one that is there.
fn not_there<'a>(folders: impl Iterator<Item = &'a Path>) -> impl Iterator<Item = PathBuf> {
    folders
        .take_while(|folder| !disk::is_there(folder))
        .map(Path::to_path_buf)
}

/// Removes the folders above `file` that dupe made and that are empty now.
fn remove_empty_folders(file: &Path, made: &HashSet<String>) {
    for folder in file.ancestors().skip(1) {
        if !made.contains(&paths::key(folder)) {
            break;
        }
        match disk::remove_empty_folder(folder) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => break,
            _ => {}
        }
    }
}

/// `wanted`, or with an empty `mark` the first of ` (2)`, ` (3)`… that is free;
/// with a mark, the first of ` (restored)`, ` (restored 2)`….
fn free_name(wanted: &Path, mark: &str, is_free: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    let first = if mark.is_empty() {
        wanted.to_path_buf()
    } else {
        marked(wanted, mark)
    };
    std::iter::once(first)
        .chain((2..MAX_TRIES).map(|number| match mark.strip_suffix(')') {
            Some(open) => marked(wanted, &format!("{open} {number})")),
            None => marked(wanted, &format!(" ({number})")),
        }))
        .find(|path| is_free(path))
}

/// `photo.jpg` with `mark` before the extension. A name that gets too long loses the end of its stem.
fn marked(path: &Path, mark: &str) -> PathBuf {
    let with = |stem: &OsStr| -> OsString {
        let mut name = stem.to_os_string();
        name.push(mark);
        if let Some(extension) = path.extension() {
            name.push(".");
            name.push(extension);
        }
        name
    };
    let stem = path.file_stem().unwrap_or_default();
    let mut name = with(stem);
    if let Some(mut stem) = stem.to_str() {
        while units(&name) > MAX_NAME
            && let Some((end, _)) = stem.char_indices().next_back()
            && end > 0
        {
            stem = &stem[..end];
            name = with(stem.as_ref());
        }
    }
    path.with_file_name(name)
}

fn units(name: &OsStr) -> usize {
    #[cfg(windows)]
    {
        std::os::windows::ffi::OsStrExt::encode_wide(name).count()
    }
    #[cfg(not(windows))]
    {
        name.len()
    }
}

fn absolute(path: &Path) -> io::Result<PathBuf> {
    if path.is_absolute() {
        // Windows' own way would drop a dot or space at the end of the name.
        Ok(path.to_path_buf())
    } else {
        std::path::absolute(path)
    }
}
