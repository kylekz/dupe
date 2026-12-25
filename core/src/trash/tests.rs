//! Real files in temporary folders, with faults and crashes put in at every step.

use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
};

use tempfile::TempDir;

use super::{place::*, *};

mod between;
mod crash;
mod moves;
mod random;
mod rules;
mod unlisted;
#[cfg(windows)]
mod windows;

/// What the code under test calls between its steps.
pub(super) mod fault {
    use std::{
        cell::{Cell, RefCell},
        io,
        panic::{AssertUnwindSafe, catch_unwind, resume_unwind},
    };

    type Hook = Box<dyn FnMut(&str) -> io::Result<()>>;

    thread_local! {
        static HOOK: RefCell<Option<Hook>> = const { RefCell::new(None) };
        static NUMBERS: Cell<bool> = const { Cell::new(true) };
    }

    /// False while a test plays a drive that has no file numbers.
    pub(crate) fn has_numbers() -> bool {
        NUMBERS.get()
    }

    pub(crate) fn without_numbers(body: impl FnOnce()) {
        NUMBERS.set(false);
        body();
        NUMBERS.set(true);
    }

    pub(crate) fn point(name: &str) -> io::Result<()> {
        // Out of its place while it runs, so that it can call the code under test.
        let Some(mut hook) = HOOK.take() else {
            return Ok(());
        };
        let result = hook(name);
        HOOK.set(Some(hook));
        result
    }

    /// Runs `body` with `hook` called at each step.
    pub(crate) fn with<T>(
        hook: impl FnMut(&str) -> io::Result<()> + 'static,
        body: impl FnOnce() -> T,
    ) -> T {
        HOOK.set(Some(Box::new(hook)));
        let result = body();
        HOOK.set(None);
        result
    }

    struct Crash;

    /// Ends the "process" here: nothing after it runs, as when the power goes.
    pub(crate) fn crash() -> ! {
        resume_unwind(Box::new(Crash))
    }

    /// The result of `body`, or `None` when it crashed.
    pub(crate) fn until_crash<T>(body: impl FnOnce() -> T) -> Option<T> {
        let result = catch_unwind(AssertUnwindSafe(body));
        HOOK.set(None);
        match result {
            Ok(value) => Some(value),
            Err(crash) if crash.is::<Crash>() => None,
            Err(failure) => resume_unwind(failure),
        }
    }
}

/// A scanned folder, a place for the trash folder, and dupe's own folder.
struct World {
    root: TempDir,
    journal: TempDir,
}

impl World {
    fn new() -> Self {
        Self::on(&std::env::temp_dir())
    }

    /// With its scanned folder in `drive`.
    fn on(drive: &Path) -> Self {
        Self {
            root: tempfile::tempdir_in(drive).unwrap(),
            journal: tempfile::tempdir().unwrap(),
        }
    }

    fn root(&self) -> &Path {
        self.root.path()
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.root().join(rel)
    }

    /// Writes a file, with a write time of its own so that times are tested too.
    fn write(&self, rel: &str, content: &str) -> PathBuf {
        let path = self.path(rel);
        put(&path, content);
        path
    }

    fn journal(&self) -> Journal {
        Journal::open(self.journal.path()).unwrap()
    }

    /// The journal as it is found, with nothing cleared up.
    fn untouched_journal(&self) -> Journal {
        Journal {
            dir: self.journal.path().to_path_buf(),
        }
    }

    fn run(&self, place: &TrashPlace, moves: &[MoveRequest]) -> (Batch, Report) {
        self.run_all(place, moves, &[])
    }

    fn run_all(
        &self,
        place: &TrashPlace,
        moves: &[MoveRequest],
        renames: &[RenameRequest],
    ) -> (Batch, Report) {
        self.journal()
            .execute(self.root(), place, moves, renames, &mut |_| {})
            .unwrap()
    }

    fn files(&self) -> BTreeMap<String, String> {
        files(self.root())
    }

    /// Nothing but the records and the lock may stay in dupe's own folder.
    fn assert_journal_is_clean(&self) {
        for name in files(self.journal.path()).keys() {
            assert!(name.ends_with(".json") || name == "lock", "left {name}");
        }
    }
}

fn put(path: &Path, content: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
    let seconds = 1_500_000_000 + content.len() as u64 * 1000;
    let time = SystemTime::UNIX_EPOCH + Duration::from_secs(seconds);
    let file = fs::File::options().write(true).open(path).unwrap();
    file.set_modified(time).unwrap();
}

/// Every file under `folder`, by its path with `/`, with its content.
fn files(folder: &Path) -> BTreeMap<String, String> {
    fn walk(top: &Path, folder: &Path, found: &mut BTreeMap<String, String>) {
        for entry in fs::read_dir(folder).unwrap().map(Result::unwrap) {
            let path = entry.path();
            if entry.file_type().unwrap().is_dir() {
                walk(top, &path, found);
            } else {
                let rel = path.strip_prefix(top).unwrap().to_string_lossy();
                let content = fs::read(&path).unwrap_or_default();
                found.insert(
                    rel.replace('\\', "/"),
                    String::from_utf8_lossy(&content).into_owned(),
                );
            }
        }
    }
    let mut found = BTreeMap::new();
    walk(folder, folder, &mut found);
    found
}

/// Every folder under `folder`.
fn folders(folder: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut left = vec![folder.to_path_buf()];
    while let Some(folder) = left.pop() {
        for entry in fs::read_dir(folder).unwrap().map(Result::unwrap) {
            if entry.file_type().unwrap().is_dir() {
                left.push(entry.path());
                found.push(entry.path());
            }
        }
    }
    found.sort();
    found
}

/// What a scan would ask for. Without a kept file, as if it had looked like `path`.
fn ask(path: &Path, kept: &Path) -> MoveRequest {
    let meta = fs::metadata(path).unwrap();
    let of_kept = fs::metadata(kept).unwrap_or_else(|_| meta.clone());
    let modified_ms = |meta: &fs::Metadata| meta.modified().ok().map(disk::to_ms);
    MoveRequest {
        path: path.to_path_buf(),
        size: meta.len(),
        modified_ms: modified_ms(&meta),
        kept: kept.to_path_buf(),
        kept_size: of_kept.len(),
        kept_modified_ms: modified_ms(&of_kept),
    }
}

fn rename(path: &Path, new_name: &str) -> RenameRequest {
    RenameRequest {
        path: path.to_path_buf(),
        new_name: new_name.into(),
    }
}

fn in_scanned() -> TrashPlace {
    TrashPlace::default()
}

fn beside() -> TrashPlace {
    TrashPlace::NextToFile {
        name: "!trash".into(),
    }
}

fn folder(path: &Path) -> TrashPlace {
    TrashPlace::Folder { path: path.into() }
}

fn trashed(batch: &Batch) -> Vec<PathBuf> {
    batch.entries.iter().map(|e| e.trashed.clone()).collect()
}

fn modified(path: &Path) -> SystemTime {
    fs::metadata(path).unwrap().modified().unwrap()
}

/// Whether an edited file is known again by when it was created. Not on Wine,
/// where that time changes with the content.
fn knows_edited_files() -> bool {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("file");
    let created = || fs::metadata(&file).unwrap().created().ok();
    put(&file, "one");
    let before = created();
    put(&file, "one and more");
    let known = created() == before;
    if !known {
        eprintln!("skipped: created times are not kept here");
    }
    known
}

/// A folder on another file system than the temporary one, if this machine has one.
fn other_drive() -> Option<TempDir> {
    let here = tempfile::tempdir().ok()?;
    let from = here.path().join("probe");
    fs::write(&from, "").ok()?;
    // The last is there on GitHub's Windows machines.
    ["/dev/shm", r"Z:\dev\shm", r"D:\"]
        .iter()
        .find_map(|folder| {
            let there = tempfile::tempdir_in(folder).ok()?;
            let error = sys::rename_new(&from, &there.path().join("probe"), false).err()?;
            (error.kind() == io::ErrorKind::CrossesDevices).then_some(there)
        })
}

/// Makes every move a copy, as if the trash folder were on another drive.
fn apart(name: &str) -> io::Result<()> {
    match name {
        "move" => Err(io::ErrorKind::CrossesDevices.into()),
        _ => Ok(()),
    }
}
