//! Ways a person could lose a file, or get the wrong one back.
//!
//! Written from the doc comments alone. Every clean-up and every restore goes
//! through [`World`], which afterwards looks for the contents of every file
//! there ever was, by hash. "Question" marks a place where the contract can be
//! read in more than one way; the test takes the safest reading.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[cfg(unix)]
use std::sync::atomic::AtomicBool;

use dupe_core::{
    MatchLevel,
    rules::{Rule, RuleSet},
    settings::{FolderSettings, Settings},
    trash::{
        Batch, EntryState, Journal, MoveRequest, NameProblem, RenameRequest, Report, TrashPlace,
        Trouble, check_name, destination,
    },
};
use tempfile::TempDir;

type Hash = [u8; 32];

fn hash(bytes: &[u8]) -> Hash {
    *blake3::hash(bytes).as_bytes()
}

/// Every file under `dir` by relative path, with its bytes. A link counts as a
/// file holding its target, so that one replaced by something else shows. The
/// journal's lock file is left out: Windows lets nobody read it while it is held.
fn tree(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut found = BTreeMap::new();
    let mut folders = vec![dir.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(&folder).expect("a folder of the test can be read") {
            let path = entry.expect("its entries can be read").path();
            let rel = path.strip_prefix(dir).expect("it is inside").to_path_buf();
            if rel == Path::new("lock") {
                continue;
            }
            let kind = fs::symlink_metadata(&path)
                .expect("an entry has metadata")
                .file_type();
            if kind.is_dir() {
                folders.push(path);
                continue;
            }
            let bytes = if kind.is_symlink() {
                fs::read_link(&path)
                    .expect("a link has a target")
                    .to_string_lossy()
                    .into_owned()
                    .into_bytes()
            } else {
                fs::read(&path).expect("a file of the test can be read")
            };
            found.insert(rel, bytes);
        }
    }
    found
}

fn folders(dir: &Path) -> BTreeSet<PathBuf> {
    let mut found = BTreeSet::new();
    let mut open = vec![dir.to_path_buf()];
    while let Some(folder) = open.pop() {
        for entry in fs::read_dir(&folder).expect("a folder of the test can be read") {
            let entry = entry.expect("its entries can be read");
            if entry.file_type().expect("an entry has a type").is_dir() {
                found.insert(entry.path());
                open.push(entry.path());
            }
        }
    }
    found
}

/// Compares two folders, and says which names differ rather than printing bytes.
#[track_caller]
fn assert_same(before: &BTreeMap<PathBuf, Vec<u8>>, after: &BTreeMap<PathBuf, Vec<u8>>) {
    let gone: Vec<_> = before.keys().filter(|p| !after.contains_key(*p)).collect();
    let new: Vec<_> = after.keys().filter(|p| !before.contains_key(*p)).collect();
    let other: Vec<_> = before
        .iter()
        .filter(|(path, bytes)| after.get(*path).is_some_and(|now| now != *bytes))
        .map(|(path, _)| path)
        .collect();
    assert!(
        gone.is_empty() && new.is_empty() && other.is_empty(),
        "the folder is not as it was: gone {gone:?}, new {new:?}, other contents {other:?}"
    );
}

fn modified_ms(path: &Path) -> Option<i64> {
    let time = fs::metadata(path).ok()?.modified().ok()?;
    i64::try_from(time.duration_since(UNIX_EPOCH).ok()?.as_millis()).ok()
}

fn set_modified(path: &Path, seconds: u64) {
    fs::File::options()
        .write(true)
        .open(path)
        .and_then(|file| file.set_modified(UNIX_EPOCH + Duration::from_secs(seconds)))
        .expect("the test can set a write time");
}

/// What a scan would have noted about `path` just now.
fn request(path: &Path, kept: &Path) -> MoveRequest {
    let size = fs::metadata(path).expect("the file is there").len();
    MoveRequest {
        path: path.to_path_buf(),
        size,
        modified_ms: modified_ms(path),
        kept: kept.to_path_buf(),
        // Where a test has no kept file, as if the scan had seen one.
        kept_size: fs::metadata(kept).map_or(size, |meta| meta.len()),
        kept_modified_ms: modified_ms(kept),
    }
}

fn rename(path: &Path, new_name: &str) -> RenameRequest {
    RenameRequest {
        path: path.to_path_buf(),
        new_name: new_name.into(),
    }
}

fn in_scanned(name: &str) -> TrashPlace {
    TrashPlace::InScanned { name: name.into() }
}

fn next_to_file(name: &str) -> TrashPlace {
    TrashPlace::NextToFile { name: name.into() }
}

/// The `trashed` paths of everything in `batch` that is in the trash.
fn in_trash(batch: &Batch) -> Vec<PathBuf> {
    batch
        .entries
        .iter()
        .filter(|entry| entry.state == EntryState::InTrash)
        .map(|entry| entry.trashed.clone())
        .collect()
}

/// Where the file that was at `original` is now.
#[track_caller]
fn trashed(batch: &Batch, original: &Path) -> PathBuf {
    let entry = batch
        .entries
        .iter()
        .find(|entry| entry.original == original)
        .unwrap_or_else(|| panic!("{} is not in the batch", original.display()));
    assert_eq!(entry.state, EntryState::InTrash);
    entry.trashed.clone()
}

/// A person's pictures, with everything dupe may touch in one place.
struct World {
    base: PathBuf,
    /// The scanned folder.
    root: PathBuf,
    journal: Journal,
    /// Folders on other file systems that count too.
    watched: Vec<PathBuf>,
    /// How many files hold each content.
    expected: HashMap<Hash, (usize, String)>,
    _temp: TempDir,
}

impl World {
    fn new() -> Self {
        let temp = tempfile::tempdir().expect("a temporary folder can be made");
        let base = temp.path().join("everything");
        let root = base.join("Pictures");
        fs::create_dir_all(&root).expect("the scanned folder can be made");
        let journal =
            Journal::open(temp.path().join("journal")).expect("the journal can be opened");
        Self {
            base,
            root,
            journal,
            watched: Vec::new(),
            expected: HashMap::new(),
            _temp: temp,
        }
    }

    /// A folder outside the scanned one, on the same file system.
    fn outside(&self, name: &str) -> PathBuf {
        self.base.join(name)
    }

    /// `rel` in the scanned folder, with the system's own separators.
    fn at(&self, rel: impl AsRef<Path>) -> PathBuf {
        self.root
            .join(rel.as_ref().components().collect::<PathBuf>())
    }

    /// A person saves a file, at a path relative to the scanned folder.
    fn put(&mut self, rel: impl AsRef<Path>, contents: &str) -> PathBuf {
        let path = self.at(rel);
        self.put_at(&path, contents.as_bytes());
        path
    }

    fn put_at(&mut self, path: &Path, contents: &[u8]) {
        assert!(
            fs::symlink_metadata(path).is_err(),
            "the test would overwrite {}",
            path.display()
        );
        fs::create_dir_all(path.parent().expect("it has a folder"))
            .expect("its folder can be made");
        fs::write(path, contents).expect("the test can write a file");
        self.expected
            .entry(hash(contents))
            .or_insert_with(|| (0, path.display().to_string()))
            .0 += 1;
    }

    /// The person deletes a file themselves: it is no longer dupe's to look after.
    fn delete_by_hand(&mut self, path: &Path) {
        let bytes = fs::read(path).expect("the file to delete is there");
        fs::remove_file(path).expect("the test can delete a file");
        self.expected
            .get_mut(&hash(&bytes))
            .expect("the test made it")
            .0 -= 1;
    }

    /// The person writes something else to a file themselves.
    fn edit_by_hand(&mut self, path: &Path, contents: &str) {
        self.delete_by_hand(path);
        self.put_at(path, contents.as_bytes());
    }

    fn move_by_hand(&self, from: &Path, to: &Path) {
        assert!(
            fs::symlink_metadata(to).is_err(),
            "the test would overwrite {}",
            to.display()
        );
        fs::create_dir_all(to.parent().expect("it has a folder")).expect("its folder can be made");
        fs::rename(from, to).expect("the test can move a file");
    }

    fn pictures(&self) -> BTreeMap<PathBuf, Vec<u8>> {
        tree(&self.root)
    }

    fn everything(&self) -> BTreeMap<PathBuf, Vec<u8>> {
        let mut all = BTreeMap::new();
        for dir in std::iter::once(&self.base).chain(&self.watched) {
            all.extend(
                tree(dir)
                    .into_iter()
                    .map(|(rel, bytes)| (dir.join(rel), bytes)),
            );
        }
        all
    }

    fn counts(&self) -> HashMap<Hash, usize> {
        let mut counts = HashMap::new();
        for bytes in self.everything().values() {
            *counts.entry(hash(bytes)).or_default() += 1;
        }
        counts
    }

    /// Nothing is lost, and nothing half-written or left over lies around.
    #[track_caller]
    fn check(&self) {
        let counts = self.counts();
        for (hash, (count, name)) in &self.expected {
            let now = counts.get(hash).copied().unwrap_or(0);
            assert!(
                now >= *count,
                "LOST: the contents of {name} were in {count} files, now in {now}"
            );
        }
        for (path, bytes) in self.everything() {
            assert!(
                self.expected.contains_key(&hash(&bytes)),
                "{} holds something nobody saved ({} bytes)",
                path.display(),
                bytes.len()
            );
        }
    }

    /// As [`check`](Self::check), and no file was left in two places.
    #[track_caller]
    fn check_no_extra_copies(&self) {
        self.check();
        let counts = self.counts();
        for (hash, (count, name)) in &self.expected {
            let now = counts.get(hash).copied().unwrap_or(0);
            assert_eq!(now, *count, "the contents of {name} are in too many files");
        }
    }

    #[track_caller]
    fn clean(
        &self,
        place: &TrashPlace,
        moves: &[MoveRequest],
        renames: &[RenameRequest],
    ) -> (Batch, Report) {
        self.clean_in(&self.root, place, moves, renames)
    }

    /// Runs a clean-up and checks everything that must hold after any of them.
    #[track_caller]
    fn clean_in(
        &self,
        root: &Path,
        place: &TrashPlace,
        moves: &[MoveRequest],
        renames: &[RenameRequest],
    ) -> (Batch, Report) {
        let before = self.everything();
        let (batch, report) = self
            .journal
            .execute(root, place, moves, renames, &mut |_| {})
            .expect("the journal can be written");
        self.check();
        // Question: the contract does not say which path `Report::done` holds.
        // Read here as the path that was asked for, as in `failed`.
        for MoveRequest { path, .. } in moves {
            let done = report.done.contains(path);
            let failed = report.failed.iter().any(|(failed, _)| failed == path);
            assert!(
                done != failed,
                "{} is reported as done: {done}, failed: {failed}",
                path.display()
            );
            if failed {
                assert_eq!(
                    fs::read(path).ok().as_ref(),
                    before.get(path),
                    "{} is reported as left alone but it is not as it was",
                    path.display()
                );
            }
        }
        let entries: Vec<_> = batch
            .entries
            .iter()
            .filter(|entry| entry.state == EntryState::InTrash)
            .collect();
        assert_eq!(
            entries.len(),
            moves
                .iter()
                .filter(|request| report.done.contains(&request.path))
                .count(),
            "the record does not hold exactly the files that moved"
        );
        for entry in entries {
            assert!(
                !before.contains_key(&entry.trashed),
                "{} was already there",
                entry.trashed.display()
            );
            assert_eq!(
                fs::read(&entry.trashed).ok().as_ref(),
                before.get(&entry.original),
                "the record says {} is now {}, which holds something else",
                entry.original.display(),
                entry.trashed.display()
            );
        }
        (batch, report)
    }

    #[track_caller]
    fn restore(&self, batch: &Batch, trashed: &[PathBuf]) -> Report {
        let report = self
            .journal
            .restore(&batch.id, trashed)
            .expect("the batch is known and the journal can be written");
        self.check();
        report
    }

    /// What "Restore all" does: every batch, newest first.
    #[track_caller]
    fn restore_everything(&self) {
        for batch in self.journal.batches() {
            let paths: Vec<_> = batch.entries.iter().map(|e| e.trashed.clone()).collect();
            self.restore(&batch, &paths);
        }
    }

    /// Every way to place the trash folder that a person could choose.
    fn places(&self) -> Vec<TrashPlace> {
        vec![
            TrashPlace::default(),
            next_to_file("!trash"),
            TrashPlace::Folder {
                path: self.outside("Dupe trash"),
            },
            TrashPlace::Folder {
                path: self.root.join("Dupes").join("here"),
            },
        ]
    }
}

/// A folder on another file system than the temporary folder, if there is one.
#[cfg(target_os = "linux")]
fn other_file_system() -> Option<TempDir> {
    use std::os::unix::fs::MetadataExt;
    let other = tempfile::tempdir_in("/dev/shm").ok()?;
    let device = |path: &Path| fs::metadata(path).map(|m| m.dev()).ok();
    if device(other.path()) == device(&std::env::temp_dir()) {
        return None;
    }
    Some(other)
}

#[cfg(target_os = "linux")]
macro_rules! other_file_system_or_return {
    () => {
        match other_file_system() {
            Some(dir) => dir,
            None => {
                eprintln!("not checked: /dev/shm is not another file system here");
                return;
            }
        }
    };
}

// ---------------------------------------------------------------- check_name

#[test]
fn ordinary_trash_names_are_accepted() {
    for name in [
        "!trash",
        ".trash",
        "Dupe trash",
        "a.b",
        "корзина",
        "ごみ箱",
        "🗑",
        "CONSOLE",
        "COM",
        "COM10",
        "LPT",
        "NULL",
        "my con",
        "(old)",
        "a  b",
        " leading",
    ] {
        assert_eq!(check_name(name), Ok(()), "{name:?}");
    }
}

#[test]
fn trash_names_windows_cannot_hold_are_refused() {
    assert_eq!(check_name(""), Err(NameProblem::Empty));
    for bad in [
        '\\', '/', ':', '*', '?', '"', '<', '>', '|', '\0', '\n', '\t', '\u{1f}',
    ] {
        assert_eq!(
            check_name(&format!("a{bad}b")),
            Err(NameProblem::Character(bad)),
            "{bad:?}"
        );
    }
    for name in ["trash.", "trash ", "trash..", "trash. "] {
        assert_eq!(check_name(name), Err(NameProblem::Ending), "{name:?}");
    }
    for name in [" ", "   ", "...", "/", "a/..", "../a", "C:"] {
        assert!(check_name(name).is_err(), "{name:?}");
    }
    for name in [
        ".",
        "..",
        "CON",
        "con",
        "Nul",
        "PRN",
        "AUX",
        "COM1",
        "com9",
        "LPT1",
        "lpt9",
        "nul.txt",
        "CON.trash",
    ] {
        assert_eq!(check_name(name), Err(NameProblem::Reserved), "{name:?}");
    }
}

/// Question: Windows also reserves `COM¹`, `COM²` and `COM³` (superscript
/// digits). The contract's "COM1…" does not say so.
#[test]
fn superscript_device_names_are_reserved_too() {
    for name in ["COM¹", "LPT³", "com².old"] {
        assert_eq!(check_name(name), Err(NameProblem::Reserved), "{name:?}");
    }
}

#[test]
fn name_length_is_counted_as_windows_counts() {
    assert_eq!(check_name(&"a".repeat(255)), Ok(()));
    assert_eq!(check_name(&"a".repeat(256)), Err(NameProblem::TooLong));
    // Two UTF-16 units each, four bytes each.
    assert_eq!(check_name(&"🗑".repeat(127)), Ok(()));
    assert_eq!(check_name(&"🗑".repeat(128)), Err(NameProblem::TooLong));
    // One unit each, three bytes each.
    assert_eq!(check_name(&"箱".repeat(255)), Ok(()));
}

// --------------------------------------------------------------- destination

#[test]
fn files_go_where_each_place_says() {
    let root = Path::new("root");
    let rel = Path::new("2023").join("May").join("x.jpg");
    assert_eq!(
        destination(root, &in_scanned("!trash"), &rel),
        root.join("!trash").join("2023").join("May").join("x.jpg")
    );
    assert_eq!(
        destination(root, &next_to_file("!trash"), &rel),
        root.join("2023").join("May").join("!trash").join("x.jpg")
    );
    let elsewhere = Path::new("elsewhere").join("bin");
    let folder = TrashPlace::Folder {
        path: elsewhere.clone(),
    };
    assert_eq!(
        destination(root, &folder, &rel),
        elsewhere.join("2023").join("May").join("x.jpg")
    );
    for (place, expected) in [
        (in_scanned("t"), root.join("t").join("x.jpg")),
        (next_to_file("t"), root.join("t").join("x.jpg")),
        (folder, elsewhere.join("x.jpg")),
    ] {
        assert_eq!(destination(root, &place, Path::new("x.jpg")), expected);
    }
}

// --------------------------------------------------- there and back, any place

#[test]
fn every_place_takes_the_files_and_gives_them_back() {
    for index in 0..4 {
        let mut world = World::new();
        let place = world.places()[index].clone();
        let mut moves = Vec::new();
        let mut originals = Vec::new();
        for folder in ["", "a", "b", "a/deep/er"] {
            let kept = world.put(
                Path::new(folder).join("keep.jpg"),
                &format!("kept {folder}"),
            );
            let copy = world.put(Path::new(folder).join("x.jpg"), &format!("x of {folder}"));
            moves.push(request(&copy, &kept));
            originals.push(copy);
        }
        world.put("notes.txt", "not a picture");
        fs::create_dir(world.at("empty")).expect("the test can make a folder");
        let before = world.pictures();
        let folders_before = folders(&world.root);

        let (batch, report) = world.clean(&place, &moves, &[]);
        assert_eq!(report.done.len(), 4, "{place:?}: {report:?}");
        assert_eq!(report.failed, [], "{place:?}");
        assert_eq!(batch.root, world.root);
        assert_eq!(batch.place, place);
        for original in &originals {
            let rel = original.strip_prefix(&world.root).expect("inside");
            assert_eq!(
                trashed(&batch, original),
                destination(&world.root, &place, rel),
                "{place:?}"
            );
            assert!(!original.exists());
        }
        world.check_no_extra_copies();

        let report = world.restore(&batch, &in_trash(&batch));
        assert_eq!(report.done.len(), 4, "{place:?}: {report:?}");
        assert_eq!(report.failed, [], "{place:?}");
        assert_same(&before, &world.pictures());
        // Question: whether an emptied trash folder is removed. Either is fine
        // here, as long as no folder of the person's own goes.
        assert!(folders(&world.root).is_superset(&folders_before));
        assert_eq!(world.journal.batches(), [], "{place:?}");
        world.check_no_extra_copies();
    }
}

#[test]
fn files_come_back_one_at_a_time() {
    let mut world = World::new();
    let kept = world.put("keep.jpg", "kept");
    let copies: Vec<_> = (0..5)
        .map(|n| world.put(format!("{n}.jpg"), &format!("copy {n}")))
        .collect();
    let before = world.pictures();
    let moves: Vec<_> = copies.iter().map(|copy| request(copy, &kept)).collect();
    let (batch, _) = world.clean(&TrashPlace::default(), &moves, &[]);
    for (index, copy) in copies.iter().enumerate() {
        world.restore(&batch, &[trashed(&batch, copy)]);
        assert!(copy.exists());
        let left: usize = world
            .journal
            .batches()
            .iter()
            .map(|b| b.entries.len())
            .sum();
        assert_eq!(left, copies.len() - index - 1);
    }
    assert_same(&before, &world.pictures());
}

/// A person who sorts by date, or keeps the older copy, relies on write times.
/// Question: the contract does not say that a move keeps them.
#[test]
fn write_times_survive_the_trip() {
    let mut world = World::new();
    let kept = world.put("keep.jpg", "kept");
    let copy = world.put("x.jpg", "copy");
    set_modified(&copy, 1_500_000_000);
    let (batch, _) = world.clean(&TrashPlace::default(), &[request(&copy, &kept)], &[]);
    assert_eq!(
        modified_ms(&trashed(&batch, &copy)),
        Some(1_500_000_000_000)
    );
    world.restore(&batch, &in_trash(&batch));
    assert_eq!(modified_ms(&copy), Some(1_500_000_000_000));
}

// ----------------------------------------------------- names taken in the trash

#[test]
fn a_name_taken_in_the_trash_gets_a_number() {
    let mut world = World::new();
    let kept = world.put("keep.jpg", "kept");
    let copy = world.put("x.tar.jpg", "the copy");
    let first = world.put("!trash/x.tar.jpg", "was in the trash");
    let second = world.put("!trash/x.tar (2).jpg", "was there too");
    let (batch, _) = world.clean(&TrashPlace::default(), &[request(&copy, &kept)], &[]);
    assert_eq!(trashed(&batch, &copy), world.at("!trash/x.tar (3).jpg"));

    world.restore(&batch, &in_trash(&batch));
    assert_eq!(fs::read(&copy).ok(), Some(b"the copy".to_vec()));
    assert!(first.exists() && second.exists());
}

#[test]
fn a_folder_with_the_files_name_in_the_trash_is_no_obstacle() {
    let mut world = World::new();
    let kept = world.put("keep.jpg", "kept");
    let copy = world.put("x.jpg", "the copy");
    world.put("!trash/x.jpg/inside.jpg", "a folder named like a file");
    let (batch, report) = world.clean(&TrashPlace::default(), &[request(&copy, &kept)], &[]);
    assert_eq!(report.failed, []);
    world.restore(&batch, &in_trash(&batch));
    assert_eq!(fs::read(&copy).ok(), Some(b"the copy".to_vec()));
}

#[test]
fn a_file_where_the_trash_folder_should_be_is_left_alone() {
    let mut world = World::new();
    let kept = world.put("a/keep.jpg", "kept");
    let copy = world.put("a/x.jpg", "the copy");
    let other = world.put("y.jpg", "at the top");
    world.put("!trash/a", "a file named like a folder");
    let (batch, _) = world.clean(
        &TrashPlace::default(),
        &[request(&copy, &kept), request(&other, &kept)],
        &[],
    );
    assert_eq!(
        trashed(&batch, &other),
        world.at("!trash/y.jpg"),
        "one blocked file must not hold up the others"
    );
    world.restore_everything();
    assert_eq!(fs::read(&copy).ok(), Some(b"the copy".to_vec()));

    let mut world = World::new();
    let kept = world.put("keep.jpg", "kept");
    let copy = world.put("x.jpg", "the copy");
    let blocker = world.put("!trash", "the trash's own name is a file");
    let before = world.pictures();
    // Reporting the file or refusing the whole clean-up are both safe.
    if let Ok((_, report)) = world.journal.execute(
        &world.root,
        &TrashPlace::default(),
        &[request(&copy, &kept)],
        &[],
        &mut |_| {},
    ) {
        assert_eq!(report.failed.len(), 1);
    }
    assert!(blocker.is_file());
    assert_same(&before, &world.pictures());
    world.check();
}

#[cfg(unix)]
#[test]
fn a_dangling_link_counts_as_a_taken_name() {
    let mut world = World::new();
    let kept = world.put("keep.jpg", "kept");
    let copy = world.put("x.jpg", "the copy");
    fs::create_dir(world.at("!trash")).expect("the test can make a folder");
    let link = |path: &Path| {
        std::os::unix::fs::symlink("nowhere", path).expect("the test can make a link");
    };
    link(&world.at("!trash/x.jpg"));
    world
        .expected
        .insert(hash(b"nowhere"), (1, "a link".into()));
    let (batch, _) = world.clean(&TrashPlace::default(), &[request(&copy, &kept)], &[]);
    // The same at the origin, on the way back.
    link(&copy);
    world.expected.insert(hash(b"nowhere"), (2, "links".into()));
    world.restore(&batch, &in_trash(&batch));
}

#[test]
fn two_scanned_folders_can_share_one_trash_folder() {
    let mut world = World::new();
    let place = TrashPlace::Folder {
        path: world.outside("Dupe trash"),
    };
    let roots = [world.outside("Camera"), world.outside("Phone")];
    let mut batches = Vec::new();
    for (root, contents) in roots.iter().zip(["from the camera", "from the phone"]) {
        let (copy, kept) = (root.join("2023/x.jpg"), root.join("keep.jpg"));
        world.put_at(&copy, contents.as_bytes());
        world.put_at(&kept, format!("kept {contents}").as_bytes());
        let (batch, _) = world.clean_in(root, &place, &[request(&copy, &kept)], &[]);
        batches.push(batch);
    }
    for (batch, contents) in batches.iter().zip(["from the camera", "from the phone"]) {
        world.restore(batch, &in_trash(batch));
        let back = batch.root.join("2023/x.jpg");
        assert_eq!(fs::read(back).ok(), Some(contents.into()));
    }
}

#[test]
fn names_that_differ_only_in_case_all_come_back() {
    let mut world = World::new();
    let kept = world.put("keep.jpg", "kept");
    let mut moves = Vec::new();
    for (folder, name) in [
        ("a", "Photo.JPG"),
        ("A", "photo.jpg"),
        ("b", "PHOTO.jpg"),
        ("c", "photo.JPG"),
    ] {
        // On Windows `a` and `A` are one folder, and the names there one file.
        let path = world.at(folder).join(name);
        if !path.exists() {
            world.put_at(&path, format!("{folder}/{name}").as_bytes());
            moves.push(request(&path, &kept));
        }
    }
    let before = world.pictures();
    let (batch, _) = world.clean(&TrashPlace::default(), &moves, &[]);
    assert_eq!(in_trash(&batch).len(), moves.len());
    world.restore_everything();
    assert_same(&before, &world.pictures());
}

// ------------------------------------------------- a second and later clean-up

#[test]
fn the_same_name_can_go_to_the_trash_again_and_again() {
    let mut world = World::new();
    let kept = world.put("keep.jpg", "kept");
    let mut batches = Vec::new();
    for round in 0..4 {
        let copy = world.put("x.jpg", &format!("round {round}"));
        let (batch, _) = world.clean(&TrashPlace::default(), &[request(&copy, &kept)], &[]);
        batches.push(batch);
    }
    let places: BTreeSet<_> = batches.iter().flat_map(in_trash).collect();
    assert_eq!(places.len(), 4);
    assert_eq!(world.journal.batches().len(), 4);

    // The third goes back to the free name, the first finds it taken.
    world.restore(&batches[2], &in_trash(&batches[2]));
    assert_eq!(fs::read(world.at("x.jpg")).ok(), Some(b"round 2".to_vec()));
    world.restore(&batches[0], &in_trash(&batches[0]));
    assert_eq!(fs::read(world.at("x.jpg")).ok(), Some(b"round 2".to_vec()));
    assert_eq!(
        fs::read(world.at("x (restored).jpg")).ok(),
        Some(b"round 0".to_vec())
    );
    world.restore_everything();
    assert_eq!(world.journal.batches(), []);
    world.check_no_extra_copies();
}

/// `!trash/x.jpg` is used by one clean-up, restored, and used by the next. The
/// first record must not lay claim to the second one's file.
#[test]
fn an_old_record_does_not_claim_a_new_file_at_the_same_place() {
    let mut world = World::new();
    let kept = world.put("keep.jpg", "kept");
    let copy = world.put("x.jpg", "contents 1");
    let (old, _) = world.clean(&TrashPlace::default(), &[request(&copy, &kept)], &[]);
    world.restore(&old, &in_trash(&old));
    world.delete_by_hand(&copy);
    world.put("x.jpg", "contents 2");
    let (new, _) = world.clean(&TrashPlace::default(), &[request(&copy, &kept)], &[]);

    let listed: Vec<_> = world.journal.batches().into_iter().map(|b| b.id).collect();
    assert_eq!(listed, [new.id.as_str()]);
    let after = world.everything();
    let _ = world.journal.restore(&old.id, &in_trash(&old));
    assert_same(&after, &world.everything());
    world.check();
}

#[test]
fn a_changed_trash_name_leaves_the_old_trash_reachable() {
    let mut world = World::new();
    let kept = world.put("a/keep.jpg", "kept");
    let mut before = world.pictures();
    let places = [
        in_scanned("!trash"),
        in_scanned("Dupes"),
        next_to_file("!trash"),
        next_to_file("old"),
        TrashPlace::Folder {
            path: world.outside("Dupe trash"),
        },
    ];
    for (index, place) in places.iter().enumerate() {
        let copy = world.put(format!("a/{index}.jpg"), &format!("copy {index}"));
        before.insert(
            PathBuf::from(format!("a/{index}.jpg")),
            fs::read(&copy).unwrap(),
        );
        world.clean(place, &[request(&copy, &kept)], &[]);
    }
    let known = world.journal.trash_folders(&world.root);
    for folder in ["!trash", "Dupes", "a/!trash", "a/old"] {
        assert!(
            known.contains(&world.at(folder)),
            "{folder} is not in {known:?}: a scan would take the files in it for copies"
        );
    }
    assert_eq!(world.journal.batches().len(), places.len());
    world.restore_everything();
    assert_same(&before, &world.pictures());
}

/// If a scan entered an old trash folder, the original could be called the copy
/// of its own trashed copy, and both would end up in the trash.
///
/// Question: "clean-ups under `root`" is read as every clean-up whose trash
/// folder a scan of `root` could reach: of `root` itself, of a folder inside it,
/// and of a folder around it.
#[test]
fn trash_folders_are_known_from_the_folders_above_and_below() {
    let mut world = World::new();
    let kept = world.put("a/b/keep.jpg", "kept");
    let one = world.put("a/b/one.jpg", "one");
    let two = world.put("a/b/two.jpg", "two");
    let inner = world.at("a");
    world.clean_in(&inner, &in_scanned("inner"), &[request(&one, &kept)], &[]);
    world.clean(&next_to_file("beside"), &[request(&two, &kept)], &[]);

    let from_above = world.journal.trash_folders(&world.root);
    assert!(from_above.contains(&world.at("a/inner")), "{from_above:?}");
    assert!(
        from_above.contains(&world.at("a/b/beside")),
        "{from_above:?}"
    );
    let from_below = world.journal.trash_folders(&inner);
    assert!(from_below.contains(&world.at("a/inner")), "{from_below:?}");
    assert!(
        from_below.contains(&world.at("a/b/beside")),
        "{from_below:?}"
    );
    // Nothing the person uses is ever called a trash folder.
    for folder in from_above.iter().chain(&from_below) {
        assert!(!kept.starts_with(folder), "{}", folder.display());
    }
}

/// Files stay in the trash after a restore of some, so the folder stays known.
#[test]
fn a_trash_folder_stays_known_while_anything_is_in_it() {
    let mut world = World::new();
    let kept = world.put("keep.jpg", "kept");
    let copies = [world.put("a.jpg", "a"), world.put("b.jpg", "b")];
    let moves: Vec<_> = copies.iter().map(|copy| request(copy, &kept)).collect();
    let (batch, _) = world.clean(&in_scanned("Dupes"), &moves, &[]);
    world.restore(&batch, &[trashed(&batch, &copies[0])]);
    let known = world.journal.trash_folders(&world.root);
    assert!(known.contains(&world.at("Dupes")), "{known:?}");
}

// ------------------------------------------- the kept file takes a trashed name

/// `x.jpg` and `x (2).jpg` go, `x (1).jpg` stays and becomes `x.jpg`.
fn tidied() -> (World, BTreeMap<PathBuf, Vec<u8>>, Batch) {
    let mut world = World::new();
    let plain = world.put("a/x.jpg", "had the plain name");
    let kept = world.put("a/x (1).jpg", "the best copy");
    let other = world.put("a/x (2).jpg", "another copy");
    let before = world.pictures();
    let (batch, report) = world.clean(
        &TrashPlace::default(),
        &[request(&plain, &kept), request(&other, &kept)],
        &[rename(&kept, "x.jpg")],
    );
    assert_eq!(report.failed, []);
    assert_eq!(fs::read(&plain).ok(), Some(b"the best copy".to_vec()));
    assert!(!kept.exists());
    assert_eq!(batch.renamed.len(), 1);
    assert_eq!(batch.renamed[0].from, kept);
    assert_eq!(batch.renamed[0].to, plain);
    (world, before, batch)
}

#[test]
fn the_kept_file_gives_the_name_back() {
    let (world, before, batch) = tidied();
    let report = world.restore(&batch, &in_trash(&batch));
    assert_eq!(report.done.len(), 2, "{report:?}");
    assert_same(&before, &world.pictures());

    // The same, one after the other and in either order.
    for order in [[0, 1], [1, 0]] {
        let (world, before, batch) = tidied();
        let paths = [
            trashed(&batch, &world.at("a/x.jpg")),
            trashed(&batch, &world.at("a/x (2).jpg")),
        ];
        for index in order {
            let report = world.restore(&batch, &paths[index..=index]);
            assert_eq!(report.done.len(), 1, "{report:?}");
        }
        assert_same(&before, &world.pictures());
    }
}

#[test]
fn a_kept_file_keeps_its_new_name_while_nobody_needs_it() {
    let (world, _, batch) = tidied();
    world.restore(&batch, &[trashed(&batch, &world.at("a/x (2).jpg"))]);
    assert_eq!(
        fs::read(world.at("a/x.jpg")).ok(),
        Some(b"the best copy".to_vec())
    );
    let left = world.journal.batches();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].renamed.len(), 1);
}

/// The name the kept file should return to was taken in the meantime.
#[test]
fn a_kept_file_that_cannot_go_back_is_not_forced_to() {
    let (mut world, _, batch) = tidied();
    let newer = world.put("a/x (1).jpg", "saved later under the old name");
    let copy = trashed(&batch, &world.at("a/x.jpg"));
    world.restore(&batch, &[copy]);
    assert_eq!(
        fs::read(newer).ok(),
        Some(b"saved later under the old name".to_vec())
    );
    let names = world.pictures();
    let back = names
        .iter()
        .find(|(_, bytes)| *bytes == b"had the plain name")
        .map(|(path, _)| path.clone())
        .expect("it is somewhere");
    assert_eq!(back, Path::new("a").join("x (restored).jpg"));
}

/// The person renamed the kept file themselves, and something else has the name.
///
/// Question: [`dupe_core::trash::Renamed`] holds no size or time, so a restore
/// cannot tell the kept file from a stranger that took its place, and may give
/// the stranger the kept file's old name. Nothing is lost, but it is a surprise.
#[test]
fn a_stranger_in_the_kept_files_place_is_not_overwritten() {
    let (mut world, _, batch) = tidied();
    world.move_by_hand(&world.at("a/x.jpg"), &world.at("a/best.jpg"));
    world.put("a/x.jpg", "a stranger");
    world.restore(&batch, &in_trash(&batch));
    world.check_no_extra_copies();
    assert_eq!(world.journal.batches(), []);
}

#[test]
fn a_kept_file_the_person_moved_or_deleted_does_not_stop_a_restore() {
    let (world, _, batch) = tidied();
    world.move_by_hand(&world.at("a/x.jpg"), &world.at("albums/best.jpg"));
    let report = world.restore(&batch, &in_trash(&batch));
    assert_eq!(report.done.len(), 2, "{report:?}");
    assert_eq!(
        fs::read(world.at("a/x.jpg")).ok(),
        Some(b"had the plain name".to_vec())
    );

    let (mut world, _, batch) = tidied();
    world.delete_by_hand(&world.at("a/x.jpg"));
    let report = world.restore(&batch, &in_trash(&batch));
    assert_eq!(report.done.len(), 2, "{report:?}");
    assert_eq!(
        fs::read(world.at("a/x.jpg")).ok(),
        Some(b"had the plain name".to_vec())
    );
}

/// The renamed file itself goes to the trash in the next clean-up.
#[test]
fn renamed_then_trashed_then_all_restored() {
    for newest_first in [true, false] {
        let (mut world, before, first) = tidied();
        let better = world.put("a/better.jpg", "found later");
        let renamed = world.at("a/x.jpg");
        let (second, _) = world.clean(&TrashPlace::default(), &[request(&renamed, &better)], &[]);
        assert_ne!(
            trashed(&second, &renamed),
            trashed(&first, &renamed),
            "two files in one place"
        );
        let mut order = [&second, &first];
        if !newest_first {
            order.reverse();
        }
        for batch in order {
            let report = world.restore(batch, &in_trash(batch));
            assert_eq!(report.failed, []);
        }
        world.check_no_extra_copies();
        assert_eq!(world.journal.batches(), []);
        if newest_first {
            let mut expected = before;
            expected.insert(PathBuf::from("a/better.jpg"), b"found later".to_vec());
            assert_same(&expected, &world.pictures());
        }
    }
}

/// The file that had the plain name changed since the scan, so it stays: the
/// kept one must not be renamed over it.
#[test]
fn a_rename_never_lands_on_a_file_that_did_not_move() {
    let mut world = World::new();
    let plain = world.put("x.jpg", "had the plain name");
    let kept = world.put("x (1).jpg", "the best copy");
    let mut stale = request(&plain, &kept);
    stale.size += 1;
    let before = world.pictures();
    let (batch, report) = world.clean(&TrashPlace::default(), &[stale], &[rename(&kept, "x.jpg")]);
    assert_same(&before, &world.pictures());
    assert_eq!(batch.renamed, []);
    // The line about the file that has the name says why; the kept one needs none.
    assert_eq!(report.failed, [(plain, Trouble::Changed)]);
}

#[test]
fn a_rename_never_lands_on_a_file_nobody_asked_about() {
    let mut world = World::new();
    let copy = world.put("b/x.jpg", "a copy");
    let kept = world.put("a/x (1).jpg", "the best copy");
    world.put("a/x.jpg", "appeared after the scan");
    let before = world.pictures();
    let (batch, _) = world.clean(
        &TrashPlace::default(),
        &[request(&copy, &kept)],
        &[rename(&kept, "x.jpg")],
    );
    assert_eq!(batch.renamed, []);
    assert!(kept.exists());
    world.restore_everything();
    assert_same(&before, &world.pictures());
}

#[test]
fn two_kept_files_cannot_take_one_name() {
    let mut world = World::new();
    let copy = world.put("x.jpg", "a copy");
    let one = world.put("x (1).jpg", "one");
    let two = world.put("x (2).jpg", "two");
    let before = world.pictures();
    let (batch, _) = world.clean(
        &TrashPlace::default(),
        &[request(&copy, &one)],
        &[rename(&one, "x.jpg"), rename(&two, "x.jpg")],
    );
    assert_eq!(batch.renamed.len(), 1);
    world.restore_everything();
    assert_same(&before, &world.pictures());
}

/// Question: nothing says `new_name` is only a name. A path in it must not move
/// the kept file to another folder.
#[test]
fn a_rename_stays_in_its_folder() {
    let mut world = World::new();
    let kept = world.put("a/x (1).jpg", "the best copy");
    let absolute = world.outside("x.jpg").display().to_string();
    for name in ["../x.jpg", "b/x.jpg", "", ".", "..", absolute.as_str()] {
        let _ = world.journal.execute(
            &world.root,
            &TrashPlace::default(),
            &[],
            &[rename(&kept, name)],
            &mut |_| {},
        );
        world.check();
        assert!(kept.is_file(), "{name:?} moved the kept file away");
    }
}

// -------------------------------------------- restores after things moved about

#[test]
fn restoring_twice_does_nothing_the_second_time() {
    let mut world = World::new();
    let kept = world.put("keep.jpg", "kept");
    let copy = world.put("x.jpg", "the copy");
    let (batch, _) = world.clean(&TrashPlace::default(), &[request(&copy, &kept)], &[]);
    let paths = in_trash(&batch);
    world.restore(&batch, &paths);
    let after = world.everything();
    for _ in 0..2 {
        let _ = world.journal.restore(&batch.id, &paths);
        assert_same(&after, &world.everything());
    }

    // The same path twice in one call.
    let (batch, _) = world.clean(&TrashPlace::default(), &[request(&copy, &kept)], &[]);
    let path = trashed(&batch, &copy);
    world.restore(&batch, &[path.clone(), path]);
    assert_same(&after, &world.everything());
}

#[test]
fn a_file_saved_under_the_old_name_stays() {
    let mut world = World::new();
    let kept = world.put("keep.jpg", "kept");
    let copy = world.put("x.jpg", "the copy");
    let (batch, _) = world.clean(&TrashPlace::default(), &[request(&copy, &kept)], &[]);
    world.put("x.jpg", "saved since");
    world.restore(&batch, &in_trash(&batch));
    assert_eq!(fs::read(&copy).ok(), Some(b"saved since".to_vec()));
    assert_eq!(
        fs::read(world.at("x (restored).jpg")).ok(),
        Some(b"the copy".to_vec())
    );
}

#[test]
fn the_restored_mark_can_be_taken_too() {
    let mut world = World::new();
    let kept = world.put("keep.jpg", "kept");
    let copy = world.put("x.jpg", "the copy");
    let (batch, _) = world.clean(&TrashPlace::default(), &[request(&copy, &kept)], &[]);
    world.put("x.jpg", "saved since");
    world.put("x (restored).jpg", "from an earlier restore");
    let report = world.restore(&batch, &in_trash(&batch));
    assert_eq!(report.done.len(), 1, "{report:?}");
    world.check_no_extra_copies();
    assert_eq!(world.pictures().len(), 4);
    assert!(!world.at("!trash/x.jpg").exists());
}

#[test]
fn a_folder_that_is_gone_is_made_again() {
    let mut world = World::new();
    let kept = world.put("keep.jpg", "kept");
    let copy = world.put("a/b/c/x.jpg", "the copy");
    let (batch, _) = world.clean(&TrashPlace::default(), &[request(&copy, &kept)], &[]);
    fs::remove_dir_all(world.at("a")).expect("the test can remove empty folders");
    let report = world.restore(&batch, &in_trash(&batch));
    assert_eq!(report.failed, []);
    assert_eq!(fs::read(&copy).ok(), Some(b"the copy".to_vec()));
}

#[test]
fn a_file_where_the_folder_was_is_left_alone() {
    let mut world = World::new();
    let kept = world.put("keep.jpg", "kept");
    let copy = world.put("a/x.jpg", "the copy");
    let other = world.put("y.jpg", "another");
    let (batch, _) = world.clean(
        &TrashPlace::default(),
        &[request(&copy, &kept), request(&other, &kept)],
        &[],
    );
    fs::remove_dir(world.at("a")).expect("the folder is empty now");
    world.put("a", "a file named like the folder");
    world.restore(&batch, &in_trash(&batch));
    assert!(
        other.exists(),
        "one blocked file must not hold up the others"
    );
    // It can still be found and restored once the way is free.
    if world.at("!trash/a/x.jpg").exists() {
        assert_eq!(world.journal.batches().len(), 1);
    }
}

#[test]
fn a_folder_with_the_files_name_at_the_origin_is_left_alone() {
    let mut world = World::new();
    let kept = world.put("keep.jpg", "kept");
    let copy = world.put("x.jpg", "the copy");
    let (batch, _) = world.clean(&TrashPlace::default(), &[request(&copy, &kept)], &[]);
    fs::create_dir(&copy).expect("the test can make a folder");
    world.restore(&batch, &in_trash(&batch));
    assert!(copy.is_dir());
}

#[test]
fn a_file_deleted_from_the_trash_is_reported_and_the_rest_come_back() {
    let mut world = World::new();
    let kept = world.put("keep.jpg", "kept");
    let copies = [world.put("a.jpg", "a"), world.put("b.jpg", "b")];
    let moves: Vec<_> = copies.iter().map(|copy| request(copy, &kept)).collect();
    let (batch, _) = world.clean(&TrashPlace::default(), &moves, &[]);
    world.delete_by_hand(&trashed(&batch, &copies[0]));

    let listed = world.journal.batches();
    assert_eq!(listed.len(), 1);
    let left: Vec<_> = listed[0].entries.iter().map(|e| &e.original).collect();
    assert_eq!(left, [&copies[1]]);

    let report = world.restore(&batch, &in_trash(&batch));
    assert_eq!(
        (report.done.len(), report.failed.len()),
        (1, 1),
        "{report:?}"
    );
    assert!(!copies[0].exists() && copies[1].exists());
    assert_eq!(world.journal.batches(), []);
}

/// The trash folder is on a drive that is not plugged in today. Its files are
/// left out of the list, but the record of them must outlive that.
#[test]
fn a_trash_folder_that_was_away_can_still_be_restored() {
    let mut world = World::new();
    let drive = world.outside("Drive");
    let place = TrashPlace::Folder {
        path: drive.join("Dupe trash"),
    };
    let kept = world.put("keep.jpg", "kept");
    let copy = world.put("x.jpg", "the copy");
    let before = world.pictures();
    let (batch, _) = world.clean(&place, &[request(&copy, &kept)], &[]);
    let unplugged = world.outside("Unplugged");
    fs::rename(&drive, &unplugged).expect("the test can rename a folder");
    assert_eq!(world.journal.batches(), []);
    if let Ok(report) = world.journal.restore(&batch.id, &in_trash(&batch)) {
        assert_eq!((report.done.len(), report.failed.len()), (0, 1));
    }
    assert_eq!(world.journal.batches(), []);

    fs::rename(&unplugged, &drive).expect("the test can rename a folder");
    assert_eq!(world.journal.batches().len(), 1);
    world.restore_everything();
    assert_same(&before, &world.pictures());
}

#[test]
fn a_file_the_person_put_back_themselves_stays_as_it_is() {
    let mut world = World::new();
    let kept = world.put("keep.jpg", "kept");
    let copy = world.put("x.jpg", "the copy");
    let before = world.pictures();
    let (batch, _) = world.clean(&TrashPlace::default(), &[request(&copy, &kept)], &[]);
    world.move_by_hand(&trashed(&batch, &copy), &copy);
    assert_eq!(world.journal.batches(), []);
    let report = world.restore(&batch, &in_trash(&batch));
    assert_eq!(report.done.len(), 0, "{report:?}");
    assert_same(&before, &world.pictures());
}

/// The person emptied the trash folder, and something else put a file of the
/// same name there. It is not the file this clean-up moved.
#[test]
fn another_file_at_the_trashed_path_is_not_restored() {
    let mut world = World::new();
    let kept = world.put("keep.jpg", "kept");
    let copy = world.put("x.jpg", "the copy");
    let (batch, _) = world.clean(&TrashPlace::default(), &[request(&copy, &kept)], &[]);
    let place = trashed(&batch, &copy);
    world.delete_by_hand(&place);
    world.put_at(&place, b"a stranger, of another size");
    let report = world.restore(&batch, &in_trash(&batch));
    assert!(
        !copy.exists(),
        "a stranger came back as {}: {report:?}",
        copy.display()
    );
    assert_eq!(report.failed, [(place, Trouble::Changed)]);
}

#[test]
fn a_scanned_folder_that_moved_is_not_made_again_from_nothing() {
    let mut world = World::new();
    let kept = world.put("keep.jpg", "kept");
    let copy = world.put("x.jpg", "the copy");
    let (batch, _) = world.clean(&TrashPlace::default(), &[request(&copy, &kept)], &[]);
    fs::rename(&world.root, world.outside("Photos")).expect("the test can rename a folder");
    assert_eq!(world.journal.batches(), []);
    let after = world.everything();
    let _ = world.journal.restore(&batch.id, &in_trash(&batch));
    assert_same(&after, &world.everything());
    world.check();
}

#[test]
fn only_files_of_the_batch_can_be_restored() {
    let mut world = World::new();
    let kept = world.put("keep.jpg", "kept");
    let copies = [world.put("a.jpg", "a"), world.put("b.jpg", "b")];
    let (first, _) = world.clean(&TrashPlace::default(), &[request(&copies[0], &kept)], &[]);
    let (second, _) = world.clean(&TrashPlace::default(), &[request(&copies[1], &kept)], &[]);
    let after = world.everything();
    let of_second = in_trash(&second);
    for (batch, paths) in [
        (first.id.as_str(), of_second.as_slice()),
        (first.id.as_str(), std::slice::from_ref(&kept)),
        ("no such batch", of_second.as_slice()),
        ("", of_second.as_slice()),
        ("../journal", of_second.as_slice()),
    ] {
        if let Ok(report) = world.journal.restore(batch, paths) {
            assert_eq!(report.done, Vec::<PathBuf>::new(), "{batch:?}");
        }
        assert_same(&after, &world.everything());
    }
    world.restore_everything();
    assert!(copies.iter().all(|copy| copy.exists()));
}

#[test]
fn forgetting_touches_no_file_and_no_other_entry() {
    let mut world = World::new();
    let kept = world.put("keep.jpg", "kept");
    let copies = [world.put("a.jpg", "a"), world.put("b.jpg", "b")];
    let moves: Vec<_> = copies.iter().map(|copy| request(copy, &kept)).collect();
    let (batch, _) = world.clean(&TrashPlace::default(), &moves, &[]);
    let sent = trashed(&batch, &copies[0]);
    let after = world.everything();
    world
        .journal
        .forget(&batch.id, std::slice::from_ref(&sent))
        .expect("the journal can be written");
    assert_same(&after, &world.everything());

    world.delete_by_hand(&sent);
    let listed = world.journal.batches();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].entries.len(), 1);
    assert_eq!(listed[0].entries[0].original, copies[1]);

    // A later clean-up reuses the path; the forgotten entry must not claim it.
    let again = world.put("a.jpg", "A");
    let (new, _) = world.clean(&TrashPlace::default(), &[request(&again, &kept)], &[]);
    let _ = world.journal.restore(&batch.id, &[sent]);
    assert!(!again.exists());
    world.restore(&new, &in_trash(&new));
    assert_eq!(fs::read(&again).ok(), Some(b"A".to_vec()));
}

// ------------------------------------------------ files that changed since the scan

#[test]
fn a_file_that_changed_since_the_scan_stays() {
    let mut world = World::new();
    let kept = world.put("keep.jpg", "kept");
    let longer = world.put("longer.jpg", "as scanned");
    let same_size = world.put("same size.jpg", "as scanned!");
    let touched = world.put("touched.jpg", "as scanned?");
    let gone = world.put("gone.jpg", "deleted since");
    let folder = world.put("folder.jpg", "now a folder");
    let fine = world.put("fine.jpg", "still the same");
    for path in [&longer, &same_size, &touched, &fine] {
        set_modified(path, 1_600_000_000);
    }
    let moves: Vec<_> = [&longer, &same_size, &touched, &gone, &folder, &fine]
        .into_iter()
        .map(|path| request(path, &kept))
        .collect();
    world.edit_by_hand(&longer, "edited, and longer");
    set_modified(&longer, 1_600_000_000);
    world.edit_by_hand(&same_size, "AS SCANNED!");
    set_modified(&touched, 1_600_000_005);
    world.delete_by_hand(&gone);
    world.delete_by_hand(&folder);
    fs::create_dir(&folder).expect("the test can make a folder");

    let (_, report) = world.clean(&TrashPlace::default(), &moves, &[]);
    assert_eq!(report.done, [fine]);
    for path in [&longer, &same_size, &touched, &gone] {
        assert!(
            report.failed.contains(&(path.clone(), Trouble::Changed)),
            "{}: {report:?}",
            path.display()
        );
    }
    assert!(folder.is_dir());
}

#[test]
fn an_unknown_write_time_does_not_count_as_changed() {
    let mut world = World::new();
    let kept = world.put("keep.jpg", "kept");
    let copy = world.put("x.jpg", "the copy");
    let mut unknown = request(&copy, &kept);
    unknown.modified_ms = None;
    let (_, report) = world.clean(&TrashPlace::default(), &[unknown], &[]);
    assert_eq!(report.done, [copy]);
}

#[test]
fn a_copy_stays_when_the_kept_file_is_gone() {
    let mut world = World::new();
    let gone = world.put("gone.jpg", "deleted since");
    let folder = world.put("folder.jpg", "now a folder");
    let kept = world.put("keep.jpg", "kept");
    let copies = [
        world.put("a.jpg", "a"),
        world.put("b.jpg", "b"),
        world.put("c.jpg", "c"),
    ];
    let moves = [
        request(&copies[0], &gone),
        request(&copies[1], &folder),
        request(&copies[2], &kept),
    ];
    world.delete_by_hand(&gone);
    world.delete_by_hand(&folder);
    fs::create_dir(&folder).expect("the test can make a folder");
    let (_, report) = world.clean(&TrashPlace::default(), &moves, &[]);
    assert_eq!(report.done, [copies[2].clone()]);
    for copy in &copies[..2] {
        assert!(
            report
                .failed
                .contains(&(copy.clone(), Trouble::KeptMissing)),
            "{report:?}"
        );
    }
}

/// One copy always stays, whatever the list says.
#[test]
fn a_group_never_goes_to_the_trash_whole() {
    let mut world = World::new();
    let one = world.put("one.jpg", "one");
    let two = world.put("two.jpg", "two");
    let three = world.put("three.jpg", "three");
    let alone = world.put("alone.jpg", "its own kept file");
    let (batch, _) = world.clean(
        &TrashPlace::default(),
        &[
            request(&one, &two),
            request(&two, &three),
            request(&three, &one),
            request(&alone, &alone),
        ],
        &[],
    );
    assert!(
        alone.exists(),
        "a file was moved with itself as the kept copy"
    );
    assert!(
        [&one, &two, &three].iter().any(|path| path.exists()),
        "all copies are in the trash"
    );
    for entry in &batch.entries {
        if entry.state == EntryState::InTrash {
            assert!(entry.kept.exists() || !in_trash(&batch).is_empty());
        }
    }
}

/// The kept file is the same file as the copy, spelled another way.
#[test]
fn another_spelling_of_the_same_path_is_not_a_kept_copy() {
    let mut world = World::new();
    let alone = world.put("a/x.jpg", "the only one");
    let spelled = [
        world.root.join("a/./x.jpg"),
        world.root.join("a/../a/x.jpg"),
        // On Windows and macOS this is the same file; elsewhere there is none.
        world.at("a/X.JPG"),
    ];
    for kept in spelled {
        let _ = world.journal.execute(
            &world.root,
            &TrashPlace::default(),
            &[request(&alone, &kept)],
            &[],
            &mut |_| {},
        );
        world.check();
        assert!(
            alone.exists(),
            "moved with {} as the kept copy",
            kept.display()
        );
    }
}

#[test]
fn the_same_file_listed_twice_moves_once() {
    let mut world = World::new();
    let kept = world.put("keep.jpg", "kept");
    let copy = world.put("x.jpg", "the copy");
    let before = world.pictures();
    let twice = [request(&copy, &kept), request(&copy, &kept)];
    world
        .journal
        .execute(
            &world.root,
            &TrashPlace::default(),
            &twice,
            &[],
            &mut |_| {},
        )
        .expect("the journal can be written");
    world.check_no_extra_copies();
    world.restore_everything();
    assert_same(&before, &world.pictures());
}

/// Question: a path that is not under `root` has no relative folder, so where it
/// should go is not said. It may stay or go to the trash folder, no third place.
#[test]
fn a_file_outside_the_scanned_folder_is_not_misplaced() {
    for index in 0..4 {
        let mut world = World::new();
        let place = world.places()[index].clone();
        let kept = world.put("keep.jpg", "kept");
        let stray = world.outside("Elsewhere").join("x.jpg");
        world.put_at(&stray, b"not in the scanned folder");
        let before = world.everything();
        let _ = world.journal.execute(
            &world.root,
            &place,
            &[request(&stray, &kept)],
            &[],
            &mut |_| {},
        );
        world.check();
        if !stray.exists() {
            let listed: usize = world
                .journal
                .batches()
                .iter()
                .map(|b| b.entries.len())
                .sum();
            assert_eq!(listed, 1, "moved, and no record says where");
        }
        world.restore_everything();
        assert_same(&before, &world.everything());
    }
}

/// A settings file edited by hand can hold any name. `..` would put the files
/// outside the scanned folder, an empty name back among the photos.
///
/// Question: the contract does not say that `execute` checks the name.
#[test]
fn a_trash_name_that_is_not_a_name_moves_nothing() {
    for name in ["", ".", "..", "../out", "a/../..", "/"] {
        for place in [in_scanned(name), next_to_file(name)] {
            let mut world = World::new();
            let kept = world.put("a/keep.jpg", "kept");
            let copy = world.put("a/x.jpg", "the copy");
            let before = world.everything();
            if let Ok((_, report)) = world.journal.execute(
                &world.root,
                &place,
                &[request(&copy, &kept)],
                &[],
                &mut |_| {},
            ) {
                assert_eq!(report.done, Vec::<PathBuf>::new(), "{place:?}");
                assert_eq!(report.failed.len(), 1, "{place:?}");
            }
            assert_same(&before, &world.everything());
        }
    }
}

/// The folder picker lets a person choose the scanned folder itself, or one of
/// their photo folders, as the trash folder.
///
/// Question: should this be refused? Here it must only lose nothing and be undone
/// exactly.
#[test]
fn a_trash_folder_among_the_photos_can_be_undone() {
    for inside in ["", "2023"] {
        let mut world = World::new();
        let kept = world.put("keep.jpg", "kept");
        let copy = world.put("x.jpg", "the copy");
        world.put("2023/x.jpg", "another picture");
        let before = world.pictures();
        let place = TrashPlace::Folder {
            path: if inside.is_empty() {
                world.root.clone()
            } else {
                world.at(inside)
            },
        };
        let _ = world.journal.execute(
            &world.root,
            &place,
            &[request(&copy, &kept)],
            &[],
            &mut |_| {},
        );
        world.check_no_extra_copies();
        world.restore_everything();
        assert_same(&before, &world.pictures());
    }
}

// ------------------------------------------------------------------- read-only

#[test]
fn read_only_files_go_and_come_back_read_only() {
    let mut world = World::new();
    let kept = world.put("keep.jpg", "kept");
    let copy = world.put("x.jpg", "the copy");
    let read_only = |path: &Path, on: bool| {
        let mut permissions = fs::metadata(path).expect("it is there").permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        permissions.set_readonly(on);
        fs::set_permissions(path, permissions).expect("the test can change permissions");
    };
    read_only(&copy, true);
    let (batch, report) = world.clean(&TrashPlace::default(), &[request(&copy, &kept)], &[]);
    assert_eq!(report.failed, []);
    let report = world.restore(&batch, &in_trash(&batch));
    assert_eq!(report.failed, []);
    assert!(
        fs::metadata(&copy)
            .expect("it is back")
            .permissions()
            .readonly()
    );
    // Windows cannot delete a read-only file with the temporary folder.
    read_only(&copy, false);
}

/// Whether this user may write into read-only folders (root may).
#[cfg(unix)]
fn ignores_permissions(folder: &Path) -> bool {
    let probe = folder.join("probe");
    let written = fs::write(&probe, "").is_ok();
    let _ = fs::remove_file(probe);
    written
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
        .expect("the test can change permissions");
}

/// Meaningful only for a user who is not root; root moves the files anyway.
#[cfg(unix)]
#[test]
fn a_read_only_folder_keeps_its_files_and_the_rest_go_on() {
    let mut world = World::new();
    let kept = world.put("keep.jpg", "kept");
    let locked = world.put("locked/x.jpg", "in a read-only folder");
    let free = world.put("free/y.jpg", "in an ordinary folder");
    let before = world.pictures();
    set_mode(&world.at("locked"), 0o555);
    let root = ignores_permissions(&world.at("locked"));
    let (batch, report) = world.clean(
        &TrashPlace::default(),
        &[request(&locked, &kept), request(&free, &kept)],
        &[],
    );
    if root {
        eprintln!("not checked: this user may write into read-only folders");
    } else {
        assert_eq!(report.failed, [(locked.clone(), Trouble::NoPermission)]);
        assert!(
            !world.at("!trash/locked/x.jpg").exists(),
            "left in two places"
        );
    }
    assert!(report.done.contains(&free), "{report:?}");

    // On the way back the folder of the other file is read-only.
    set_mode(&world.at("free"), 0o555);
    let report = world.restore(&batch, &in_trash(&batch));
    if !root {
        assert_eq!(report.done.len(), 0, "{report:?}");
        assert_eq!(
            world.journal.batches().len(),
            1,
            "it did not come back, so it must still be listed"
        );
    }
    set_mode(&world.at("locked"), 0o755);
    set_mode(&world.at("free"), 0o755);
    world.restore_everything();
    assert_same(&before, &world.pictures());
    world.check_no_extra_copies();
}

/// Meaningful only for a user who is not root.
#[cfg(unix)]
#[test]
fn a_read_only_trash_folder_moves_nothing() {
    let mut world = World::new();
    let kept = world.put("keep.jpg", "kept");
    let copy = world.put("x.jpg", "the copy");
    world.put("!trash/old.jpg", "from before");
    let before = world.pictures();
    set_mode(&world.at("!trash"), 0o555);
    let root = ignores_permissions(&world.at("!trash"));
    let (_, report) = world.clean(&TrashPlace::default(), &[request(&copy, &kept)], &[]);
    set_mode(&world.at("!trash"), 0o755);
    if !root {
        assert_eq!(report.failed, [(copy, Trouble::NoPermission)]);
        assert_same(&before, &world.pictures());
    }
}

// ---------------------------------------------------------- another file system

#[cfg(target_os = "linux")]
#[test]
fn another_file_system_takes_the_files_and_gives_them_back() {
    let other = other_file_system_or_return!();
    let mut world = World::new();
    world.watched.push(other.path().to_path_buf());
    let place = TrashPlace::Folder {
        path: other.path().join("Dupe trash"),
    };
    let kept = world.put("keep.jpg", "kept");
    let mut moves = Vec::new();
    // Larger than any buffer, so a copy in pieces is really in pieces.
    let big: Vec<u8> = (0..3_000_017u32).map(|n| (n * 7 % 251) as u8).collect();
    let big_path = world.at("big.jpg");
    world.put_at(&big_path, &big);
    moves.push(request(&big_path, &kept));
    for rel in ["x.jpg", "a/x.jpg", "a/b/x.jpg", "empty.jpg"] {
        let contents = if rel == "empty.jpg" { "" } else { rel };
        let path = world.put(rel, contents);
        set_modified(&path, 1_500_000_000);
        moves.push(request(&path, &kept));
    }
    let read_only = world.put("read only.jpg", "read only");
    set_mode(&read_only, 0o444);
    moves.push(request(&read_only, &kept));
    let before = world.pictures();

    for round in 0..2 {
        let (batch, report) = world.clean(&place, &moves, &[]);
        assert_eq!(report.failed, []);
        assert_eq!(world.pictures().len(), 1, "round {round}");
        world.check_no_extra_copies();
        assert_eq!(
            tree(other.path()).len(),
            moves.len(),
            "something besides the moved files is in the trash"
        );
        // Question: as for a move on one file system, write times are read as kept.
        assert_eq!(
            modified_ms(&trashed(&batch, &world.at("a/x.jpg"))),
            Some(1_500_000_000_000)
        );
        let report = world.restore(&batch, &in_trash(&batch));
        assert_eq!(report.failed, []);
        assert_same(&before, &world.pictures());
        world.check_no_extra_copies();
        assert_eq!(modified_ms(&world.at("a/x.jpg")), Some(1_500_000_000_000));
        assert!(
            fs::metadata(&read_only)
                .expect("it is back")
                .permissions()
                .readonly(),
            "it was read-only before"
        );
    }
}

#[cfg(target_os = "linux")]
#[test]
fn names_taken_on_another_file_system_are_safe_both_ways() {
    let other = other_file_system_or_return!();
    let mut world = World::new();
    world.watched.push(other.path().to_path_buf());
    let place = TrashPlace::Folder {
        path: other.path().to_path_buf(),
    };
    let plain = world.put("x.jpg", "had the plain name");
    let kept = world.put("x (1).jpg", "the best copy");
    let before = world.pictures();
    world.put_at(&other.path().join("x.jpg"), b"already in the trash");
    let (batch, _) = world.clean(&place, &[request(&plain, &kept)], &[rename(&kept, "x.jpg")]);
    assert_eq!(trashed(&batch, &plain), other.path().join("x (2).jpg"));
    world.restore(&batch, &in_trash(&batch));
    assert_same(&before, &world.pictures());

    let (batch, _) = world.clean(&place, &[request(&plain, &kept)], &[]);
    world.put("x.jpg", "saved since");
    world.restore(&batch, &in_trash(&batch));
    assert_eq!(
        fs::read(world.at("x (restored).jpg")).ok(),
        Some(b"had the plain name".to_vec())
    );
    world.check_no_extra_copies();
}

/// Set `DUPE_TEST_SMALL_DISK` to an empty folder on a file system of 1 to 8 MB
/// (`mount -t tmpfs -o size=2m tmpfs /mnt/small`) to run this one.
#[test]
fn a_full_disk_leaves_the_original_and_no_half_copy() {
    let Some(small) = std::env::var_os("DUPE_TEST_SMALL_DISK").map(PathBuf::from) else {
        eprintln!("not checked: DUPE_TEST_SMALL_DISK is not set");
        return;
    };
    let mut world = World::new();
    world.watched.push(small.clone());
    let kept = world.put("keep.jpg", "kept");
    let big = world.at("big.jpg");
    world.put_at(&big, &vec![7; 9_000_000]);
    let little = world.put("little.jpg", "fits");
    let before = world.pictures();
    let place = TrashPlace::Folder {
        path: small.clone(),
    };
    let (_, report) = world.clean(
        &place,
        &[request(&big, &kept), request(&little, &kept)],
        &[],
    );
    assert_eq!(report.failed, [(big, Trouble::DiskFull)]);
    assert_eq!(report.done, [little]);
    assert_eq!(tree(&small).len(), 1);
    world.restore_everything();
    assert_same(&before, &world.pictures());
    world.check_no_extra_copies();
}

// ------------------------------------------------------------------- odd names

fn odd_names() -> Vec<String> {
    let mut names: Vec<String> = [
        " leading space.jpg",
        "two  spaces.jpg",
        "space before the dot .jpg",
        ".hidden.jpg",
        "a..b...c.jpg",
        "no extension",
        "🎉 party 🎂 👨‍👩‍👧.jpg",
        "e\u{301}te\u{301}.jpg",
        "\u{e9}t\u{e9}.jpg",
        "写真.jpg",
        "العربية.jpg",
        "x (1) (2) (restored).jpg",
        "100% & 'quotes' $HOME `x` #1;.jpg",
        "-rf.jpg",
        "%2e%2e%2f.jpg",
        "UPPER.JPG",
    ]
    .map(String::from)
    .to_vec();
    #[cfg(unix)]
    names.extend(
        [
            "trailing dot.",
            "trailing space.jpg ",
            "line\nbreak.jpg",
            "back\\slash.jpg",
            "quote\".jpg",
            "colon: really?.jpg",
            "CON.jpg",
        ]
        .map(String::from),
    );
    // As long as a name can be, in ASCII and in two-byte letters.
    names.push(format!("{}.jpg", "l".repeat(251)));
    #[cfg(unix)]
    names.push(format!("{}.jpg", "é".repeat(125)));
    names
}

#[test]
fn odd_names_come_back_exactly() {
    for index in 0..4 {
        let mut world = World::new();
        let place = world.places()[index].clone();
        odd_names_round_trip(&mut world, &place);
    }
}

#[cfg(target_os = "linux")]
#[test]
fn odd_names_come_back_exactly_from_another_file_system() {
    let other = other_file_system_or_return!();
    let mut world = World::new();
    world.watched.push(other.path().to_path_buf());
    let place = TrashPlace::Folder {
        path: other.path().to_path_buf(),
    };
    odd_names_round_trip(&mut world, &place);
}

fn odd_names_round_trip(world: &mut World, place: &TrashPlace) {
    let kept = world.put("keep.jpg", "kept");
    let mut moves = Vec::new();
    for name in odd_names() {
        for folder in ["", "a folder, with 'odd' 名前"] {
            let rel = Path::new(folder).join(&name);
            // Some file systems treat the two spellings of é as one name.
            if world.at(&rel).exists() {
                continue;
            }
            let path = world.put(&rel, &format!("{folder}/{name}"));
            moves.push(request(&path, &kept));
        }
    }
    let before = world.pictures();
    let (batch, report) = world.clean(place, &moves, &[]);
    assert_eq!(report.failed, [], "{place:?}");
    let report = world.restore(&batch, &in_trash(&batch));
    assert_eq!(report.failed, [], "{place:?}");
    assert_same(&before, &world.pictures());
    world.check_no_extra_copies();
}

/// There is no room for ` (2)` or ` (restored)` in a name as long as names get.
#[test]
fn the_longest_names_survive_being_taken() {
    let mut world = World::new();
    let name = format!("{}.jpg", "l".repeat(251));
    let kept = world.put("keep.jpg", "kept");
    let copy = world.put(&name, "the copy");
    let fine = world.put("fine.jpg", "another");
    world.put(Path::new("!trash").join(&name), "already in the trash");
    let before = world.pictures();
    let moves = [request(&copy, &kept), request(&fine, &kept)];
    let (batch, report) = world.clean(&TrashPlace::default(), &moves, &[]);
    assert!(report.done.contains(&fine), "{report:?}");
    world.restore(&batch, &in_trash(&batch));
    assert_same(&before, &world.pictures());

    let (batch, _) = world.clean(&TrashPlace::default(), &moves, &[]);
    if !copy.exists() {
        world.put(&name, "saved since");
        world.restore(&batch, &in_trash(&batch));
        assert_eq!(fs::read(&copy).ok(), Some(b"saved since".to_vec()));
    }
}

/// Past 260 characters, where Windows needs its long form of a path.
#[test]
fn deep_folders_are_no_obstacle() {
    let mut world = World::new();
    let kept = world.put("keep.jpg", "kept");
    let deep: PathBuf = (0..8).map(|n| format!("{n}{}", "d".repeat(50))).collect();
    let copy = world.put(deep.join("x.jpg"), "the copy");
    let before = world.pictures();
    for place in world.places() {
        let (batch, report) = world.clean(&place, &[request(&copy, &kept)], &[]);
        assert_eq!(report.failed, [], "{place:?}");
        let report = world.restore(&batch, &in_trash(&batch));
        assert_eq!(report.failed, [], "{place:?}");
        assert_same(&before, &world.pictures());
    }
}

/// Names that are not Unicode exist on Windows too. The record is JSON, which
/// cannot hold them as they are.
///
/// Question: moving such a file and leaving it alone are both allowed here.
/// Losing it, a wrong name after a restore, and one such name stopping the whole
/// clean-up are not.
#[cfg(target_os = "linux")]
#[test]
fn a_name_that_is_not_unicode_is_safe_and_holds_nothing_up() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
    let mut world = World::new();
    let kept = world.put("keep.jpg", "kept");
    let odd = world.put(OsStr::from_bytes(b"caf\xe9.jpg"), "latin-1 name");
    let folder = world.put(
        Path::new(OsStr::from_bytes(b"\xff\xfe")).join("x.jpg"),
        "in a latin-1 folder",
    );
    let fine = world.put("fine.jpg", "an ordinary name");
    let kept_odd = world.put(OsStr::from_bytes(b"kept \xe9.jpg"), "kept, latin-1 name");
    let of_odd = world.put("copy.jpg", "copy of the latin-1 one");
    let before = world.pictures();
    let (_, report) = world.clean(
        &TrashPlace::default(),
        &[
            request(&odd, &kept),
            request(&folder, &kept),
            request(&fine, &kept),
            request(&of_odd, &kept_odd),
        ],
        &[],
    );
    assert!(report.done.contains(&fine), "{report:?}");
    world.restore_everything();
    assert_same(&before, &world.pictures());
}

// ------------------------------------------------------------------ the journal

#[test]
fn nothing_moves_when_the_journal_cannot_be_written() {
    let mut world = World::new();
    let kept = world.put("x (1).jpg", "kept");
    let copy = world.put("x.jpg", "the copy");
    let before = world.pictures();
    // A file where the journal's folder was stops even root.
    let dir = world.journal.dir().to_path_buf();
    fs::remove_dir_all(&dir).expect("the test can remove the journal");
    fs::write(&dir, "in the way").expect("the test can write a file");
    let result = world.journal.execute(
        &world.root,
        &TrashPlace::default(),
        &[request(&copy, &kept)],
        &[rename(&kept, "x.jpg")],
        &mut |_| {},
    );
    assert!(result.is_err());
    assert_same(&before, &world.pictures());
}

fn copy_folder(from: &Path, to: &Path) {
    for (rel, bytes) in tree(from) {
        let path = to.join(rel);
        fs::create_dir_all(path.parent().expect("it has a folder")).expect("folders can be made");
        fs::write(path, bytes).expect("files can be written");
    }
}

/// The power fails after each move in turn: what is on the disk at that moment
/// must be enough to find every file already in the trash.
#[test]
fn the_record_is_on_disk_before_each_file_moves() {
    let mut world = World::new();
    let kept = world.put("keep.jpg", "kept");
    let copies: Vec<_> = (0..4)
        .map(|n| world.put(format!("{n}.jpg"), &format!("copy {n}")))
        .collect();
    // One name is taken, so the place in the trash is not the obvious one.
    world.put("!trash/2.jpg", "already in the trash");
    let moves: Vec<_> = copies.iter().map(|copy| request(copy, &kept)).collect();
    let snapshots = tempfile::tempdir().expect("a temporary folder can be made");
    let mut steps = Vec::new();
    world
        .journal
        .execute(
            &world.root,
            &TrashPlace::default(),
            &moves,
            &[],
            &mut |step| {
                steps.push(step);
                let snapshot = snapshots.path().join(steps.len().to_string());
                copy_folder(world.journal.dir(), &snapshot);
                let listed: HashMap<_, _> = Journal::open(&snapshot)
                    .expect("the copy can be opened")
                    .batches()
                    .into_iter()
                    .flat_map(|batch| batch.entries)
                    .map(|entry| (entry.original, entry.trashed))
                    .collect();
                for (n, copy) in copies.iter().enumerate() {
                    if copy.exists() {
                        continue;
                    }
                    let place = listed.get(copy).unwrap_or_else(|| {
                        panic!("{n}.jpg has moved and no record says where: {listed:?}")
                    });
                    assert_eq!(
                        fs::read(place).ok(),
                        Some(format!("copy {n}").into_bytes()),
                        "the record points at another file"
                    );
                }
            },
        )
        .expect("the journal can be written");
    // Question: the number `on_file` gets is not described. Read as something
    // that goes up by one with each file.
    assert_eq!(steps.len(), 4);
    assert!(
        steps.windows(2).all(|pair| pair[1] == pair[0] + 1),
        "{steps:?}"
    );
    world.check_no_extra_copies();
}

#[test]
fn a_crash_in_the_middle_loses_nothing() {
    for crash_after in 1..=3 {
        let mut world = World::new();
        let plain = world.put("x.jpg", "had the plain name");
        let kept = world.put("x (1).jpg", "the best copy");
        let more = [
            world.put("x (2).jpg", "another"),
            world.put("a/x.jpg", "and another"),
        ];
        let before = world.pictures();
        let moves = [
            request(&plain, &kept),
            request(&more[0], &kept),
            request(&more[1], &kept),
        ];
        let mut calls = 0;
        let crash = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            world.journal.execute(
                &world.root,
                &TrashPlace::default(),
                &moves,
                &[rename(&kept, "x.jpg")],
                &mut |_| {
                    calls += 1;
                    if calls == crash_after {
                        std::panic::resume_unwind(Box::new("the crash of this test"));
                    }
                },
            )
        }));
        assert!(crash.is_err());
        world.check_no_extra_copies();

        // The next start of the program.
        world.journal = Journal::open(world.journal.dir()).expect("the journal can be opened");
        let listed: usize = world
            .journal
            .batches()
            .iter()
            .map(|b| b.entries.len())
            .sum();
        assert_eq!(listed, crash_after);
        // What did not move before the crash is cleaned up now.
        let rest: Vec<_> = moves
            .iter()
            .filter(|request| request.path.exists())
            .cloned()
            .collect();
        world.clean(&TrashPlace::default(), &rest, &[]);
        world.restore_everything();
        assert_same(&before, &world.pictures());
        assert_eq!(world.journal.batches(), []);
    }
}

/// Sets the only entry of the only clean-up back to "planned", as a crash
/// between the move and the last write of the record would have left it. There is
/// one JSON file for each clean-up; this knows no more of it than that.
fn as_if_cut_short(journal: &Journal) {
    let records: Vec<_> = tree(journal.dir())
        .into_iter()
        .filter(|(rel, _)| rel.extension().is_some_and(|e| e == "json"))
        .collect();
    let [(rel, bytes)] = &records[..] else {
        panic!("one clean-up, one JSON file: {records:?}");
    };
    let text = String::from_utf8(bytes.clone()).expect("the record is JSON");
    let state = |state| serde_json::to_string(&state).expect("a state is JSON");
    let (now, before) = (state(EntryState::InTrash), state(EntryState::Planned));
    assert_eq!(text.matches(&now).count(), 1, "{text}");
    fs::write(journal.dir().join(rel), text.replace(&now, &before))
        .expect("the test can write the journal");
}

#[test]
fn a_planned_entry_is_found_when_its_file_did_move() {
    let mut world = World::new();
    let kept = world.put("keep.jpg", "kept");
    let copy = world.put("x.jpg", "the copy");
    let before = world.pictures();
    world.clean(&TrashPlace::default(), &[request(&copy, &kept)], &[]);
    as_if_cut_short(&world.journal);
    let listed = world.journal.batches();
    assert_eq!(listed.len(), 1);
    let paths: Vec<_> = listed[0]
        .entries
        .iter()
        .map(|e| e.trashed.clone())
        .collect();
    let report = world.restore(&listed[0], &paths);
    assert_eq!(report.done.len(), 1, "{report:?}");
    assert_same(&before, &world.pictures());
}

/// A crash halfway through a copy to another drive: the original is whole, and
/// what is in the trash is not.
#[test]
fn half_a_copy_never_replaces_the_original() {
    let mut world = World::new();
    let kept = world.put("keep.jpg", "kept");
    let copy = world.put("x.jpg", "the whole picture");
    let (batch, _) = world.clean(&TrashPlace::default(), &[request(&copy, &kept)], &[]);
    let place = trashed(&batch, &copy);
    world.move_by_hand(&place, &copy);
    world.put_at(&place, b"the whole");
    as_if_cut_short(&world.journal);
    world.restore_everything();
    let _ = world.journal.restore(&batch.id, &[place]);
    world.check_no_extra_copies();
    // Question: nothing says so, but half a picture should not come back at all.
    assert!(!world.at("x (restored).jpg").exists());
    assert_eq!(fs::read(&copy).ok(), Some(b"the whole picture".to_vec()));
}

#[test]
fn a_damaged_record_does_not_hide_the_others() {
    let mut world = World::new();
    let kept = world.put("keep.jpg", "kept");
    let copy = world.put("x.jpg", "the copy");
    let (batch, _) = world.clean(&TrashPlace::default(), &[request(&copy, &kept)], &[]);
    for (name, contents) in [
        ("0.json", ""),
        ("zz.json", "{\"id\":"),
        ("other.json", "[1, 2]"),
        ("note.txt", "a stray file"),
    ] {
        fs::write(world.journal.dir().join(name), contents).expect("the test can write a file");
    }
    fs::create_dir(world.journal.dir().join("folder.json")).expect("the test can make a folder");
    let listed: Vec<_> = world.journal.batches().into_iter().map(|b| b.id).collect();
    assert_eq!(listed, [batch.id.as_str()]);
    assert!(!world.journal.trash_folders(&world.root).is_empty());
    world.restore(&batch, &in_trash(&batch));
    assert!(copy.exists());
}

/// Two clean-ups in the same millisecond must not share a record: the second
/// would erase the first one's.
#[test]
fn quick_clean_ups_each_keep_their_record() {
    let mut world = World::new();
    let kept = world.put("keep.jpg", "kept");
    let copies: Vec<_> = (0..24)
        .map(|n| world.put(format!("{n}.jpg"), &format!("copy {n}")))
        .collect();
    let before = world.pictures();
    let ids: Vec<_> = copies
        .iter()
        .map(|copy| {
            let moves = [request(copy, &kept)];
            world
                .journal
                .execute(
                    &world.root,
                    &TrashPlace::default(),
                    &moves,
                    &[],
                    &mut |_| {},
                )
                .expect("the journal can be written")
                .0
                .id
        })
        .collect();
    assert_eq!(ids.iter().collect::<BTreeSet<_>>().len(), ids.len());
    assert_eq!(world.journal.batches().len(), ids.len());
    world.restore_everything();
    assert_same(&before, &world.pictures());
}

#[test]
fn clean_ups_are_listed_newest_first_and_survive_a_restart() {
    let mut world = World::new();
    let kept = world.put("keep.jpg", "kept");
    let mut made = Vec::new();
    let start = SystemTime::now();
    for n in 0..3 {
        let copy = world.put(format!("{n}.jpg"), &format!("copy {n}"));
        made.push(
            world
                .clean(&TrashPlace::default(), &[request(&copy, &kept)], &[])
                .0,
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    made.reverse();
    let reopened = Journal::open(world.journal.dir()).expect("the journal can be opened");
    assert_eq!(reopened.batches(), made);
    let since = |time: SystemTime| time.duration_since(UNIX_EPOCH).unwrap().as_millis() as i64;
    for batch in &made {
        assert!(batch.when_ms >= since(start) && batch.when_ms <= since(SystemTime::now()));
    }
}

#[test]
fn a_clean_up_that_moved_nothing_is_not_listed() {
    let mut world = World::new();
    let kept = world.put("keep.jpg", "kept");
    let copy = world.put("x.jpg", "the copy");
    let mut stale = request(&copy, &kept);
    stale.size = 1;
    world.clean(&TrashPlace::default(), &[stale], &[]);
    world.clean(&TrashPlace::default(), &[], &[]);
    assert_eq!(world.journal.batches(), []);
}

// ------------------------------------------------------------- two at one time

/// Two windows of dupe clean up two folders into one trash folder. Looking for a
/// free name and then renaming leaves a moment in which the other one takes it,
/// and a plain rename overwrites.
#[test]
fn two_clean_ups_at_once_do_not_overwrite_each_other() {
    const FILES: usize = 150;
    let mut world = World::new();
    let place = TrashPlace::Folder {
        path: world.outside("Dupe trash"),
    };
    let roots = [world.outside("Camera"), world.outside("Phone")];
    let mut lists = Vec::new();
    for root in &roots {
        let kept = root.join("keep.jpg");
        world.put_at(&kept, format!("kept {}", root.display()).as_bytes());
        let mut moves = Vec::new();
        for n in 0..FILES {
            let path = root.join(format!("{n}.jpg"));
            world.put_at(&path, format!("{n} of {}", root.display()).as_bytes());
            moves.push(request(&path, &kept));
        }
        lists.push(moves);
    }
    let before = world.everything();
    // Both start each move together: after a move, each waits for the other to
    // finish its own, but not for ever.
    let moved = [AtomicUsize::new(0), AtomicUsize::new(0)];
    std::thread::scope(|scope| {
        for (own, (root, moves)) in roots.iter().zip(&lists).enumerate() {
            let (moved, place) = (&moved, &place);
            let journal = Journal::open(world.journal.dir()).expect("the journal can be opened");
            scope.spawn(move || {
                let mut wait = |_| {
                    let done = moved[own].fetch_add(1, Ordering::SeqCst) + 1;
                    let since = Instant::now();
                    while moved[1 - own].load(Ordering::SeqCst) < done
                        && since.elapsed() < Duration::from_millis(20)
                    {
                        std::hint::spin_loop();
                    }
                };
                wait(0);
                loop {
                    match journal.execute(root, place, moves, &[], &mut wait) {
                        // One at a time is a right answer too, as long as the
                        // one that is sent away has moved nothing yet.
                        Err(error) if error.kind() == ErrorKind::WouldBlock => {
                            assert!(moves.iter().all(|request| request.path.exists()));
                        }
                        result => {
                            result.expect("the journal can be written");
                            break;
                        }
                    }
                }
            });
        }
    });
    world.check_no_extra_copies();
    world.restore_everything();
    assert_same(&before, &world.everything());
}

// --------------------------------------------------------------- Windows alone

#[cfg(windows)]
#[test]
fn a_file_open_in_another_program_stays_and_the_rest_go_on() {
    use std::os::windows::fs::OpenOptionsExt;
    let mut world = World::new();
    let kept = world.put("keep.jpg", "kept");
    let open = world.put("open.jpg", "open in an editor");
    let fine = world.put("fine.jpg", "closed");
    let moves = [request(&open, &kept), request(&fine, &kept)];
    let held = fs::File::options()
        .read(true)
        .share_mode(1) // FILE_SHARE_READ: others may read, not move or delete.
        .open(&open)
        .expect("the test can open a file");
    let (batch, report) = world.clean(&TrashPlace::default(), &moves, &[]);
    assert_eq!(report.failed, [(open.clone(), Trouble::InUse)]);
    assert_eq!(report.done, [fine]);
    drop(held);

    let place = in_trash(&batch).remove(0);
    let held = fs::File::options()
        .read(true)
        .share_mode(1)
        .open(&place)
        .expect("the test can open a file");
    let report = world.restore(&batch, std::slice::from_ref(&place));
    assert_eq!(report.failed.len(), 1, "{report:?}");
    assert_eq!(world.journal.batches().len(), 1);
    drop(held);
    let report = world.restore(&batch, &[place]);
    assert_eq!(report.done.len(), 1, "{report:?}");
}

/// Explorer and antivirus hold a file for a moment after it appears.
#[cfg(windows)]
#[test]
fn a_file_held_for_a_moment_still_goes() {
    use std::os::windows::fs::OpenOptionsExt;
    let mut world = World::new();
    let kept = world.put("keep.jpg", "kept");
    let copy = world.put("x.jpg", "the copy");
    let held = fs::File::options()
        .read(true)
        .share_mode(1)
        .open(&copy)
        .expect("the test can open a file");
    let moves = [request(&copy, &kept)];
    std::thread::scope(|scope| {
        scope.spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            drop(held);
        });
        let (_, report) = world.clean(&TrashPlace::default(), &moves, &[]);
        assert_eq!(report.done, std::slice::from_ref(&copy));
    });
}

#[cfg(windows)]
#[test]
fn a_rename_that_only_changes_case_finds_the_name_taken() {
    let mut world = World::new();
    let copy = world.put("b/x.jpg", "a copy");
    let kept = world.put("a/x (1).jpg", "the best copy");
    world.put("a/X.JPG", "the same name to Windows");
    let before = world.pictures();
    world.clean(
        &TrashPlace::default(),
        &[request(&copy, &kept)],
        &[rename(&kept, "x.jpg")],
    );
    assert!(kept.exists());
    world.restore_everything();
    assert_same(&before, &world.pictures());
}

// -------------------------------------------------------------------- settings

fn chosen(name: &str) -> FolderSettings {
    FolderSettings {
        trash: in_scanned(name),
        level: MatchLevel::Identical,
        photos: true,
        videos: false,
        subfolders: false,
        skip_live_clips: false,
        rules: RuleSet {
            order: vec![Rule::Older, Rule::PreferredFolder],
            preferred_folders: vec![PathBuf::from("Best"), PathBuf::from("2023/May")],
            tidy_names: false,
        },
    }
}

#[test]
fn settings_come_back_as_they_were_saved() {
    let dir = tempfile::tempdir().expect("a temporary folder can be made");
    let file = dir.path().join("settings.json");
    let folder = dir.path().join("Pictures");
    let other = dir.path().join("Videos 🎥");
    assert_eq!(Settings::load(&file), Settings::default());
    assert_eq!(Settings::default().of(&folder), FolderSettings::default());

    let mut settings = Settings::default();
    settings.set(&folder, chosen("!trash"));
    settings.set(&other, chosen("other"));
    settings.set(
        &other,
        FolderSettings {
            trash: TrashPlace::Folder {
                path: dir.path().join("Dupe trash"),
            },
            ..chosen("replaced")
        },
    );
    settings.last_folder = Some(folder.clone());
    for _ in 0..2 {
        settings.save(&file).expect("the settings can be saved");
        let loaded = Settings::load(&file);
        assert_eq!(loaded, settings);
        assert_eq!(loaded.of(&folder), chosen("!trash"));
        assert_eq!(
            loaded.of(&other).trash,
            TrashPlace::Folder {
                path: dir.path().join("Dupe trash")
            }
        );
        // A folder never seen starts from the one used last. The preferred
        // folders are in that one, so they do not go along.
        let mut start = chosen("!trash");
        start.rules.preferred_folders.clear();
        assert_eq!(loaded.of(&dir.path().join("New")), start);
    }
    let names: Vec<_> = tree(dir.path()).into_keys().collect();
    assert_eq!(
        names,
        [PathBuf::from("settings.json")],
        "something is left over"
    );
}

#[test]
fn one_folder_spelled_two_ways_has_one_setting() {
    let mut settings = Settings::default();
    let folder = std::env::temp_dir().join("Pictures");
    settings.set(&folder, chosen("mine"));
    let with_slash = folder.join("");
    assert_eq!(settings.of(&with_slash), chosen("mine"));
    #[cfg(windows)]
    {
        let upper = folder.to_string_lossy().to_uppercase();
        assert_eq!(settings.of(Path::new(&upper)), chosen("mine"));
    }
}

#[test]
fn damaged_settings_are_kept_and_the_defaults_used() {
    for damaged in ["", "{", "null", "[]", "{\"folders\": 3}", "\0\0\0\0"] {
        let dir = tempfile::tempdir().expect("a temporary folder can be made");
        let file = dir.path().join("settings.json");
        fs::write(&file, damaged).expect("the test can write a file");
        assert_eq!(Settings::load(&file), Settings::default(), "{damaged:?}");
        // Question: `settings.json.bad` or `settings.bad`; both are accepted.
        let find_kept = || {
            tree(dir.path()).into_iter().any(|(path, bytes)| {
                path.extension().is_some_and(|e| e == "bad") && bytes == damaged.as_bytes()
            })
        };
        assert!(find_kept(), "{damaged:?} is not kept beside it");
        let mut settings = Settings::default();
        settings.set(dir.path(), chosen("new"));
        settings.save(&file).expect("the settings can be saved");
        assert_eq!(Settings::load(&file), settings);
        assert!(find_kept(), "{damaged:?} is gone after the next save");
    }
}

#[test]
fn settings_from_an_older_version_still_load() {
    let dir = tempfile::tempdir().expect("a temporary folder can be made");
    let file = dir.path().join("settings.json");
    fs::write(
        &file,
        r#"{"last_folder": "somewhere", "from the future": 1}"#,
    )
    .expect("the test can write a file");
    let settings = Settings::load(&file);
    assert_eq!(settings.last_folder, Some(PathBuf::from("somewhere")));
}

#[test]
fn a_failed_save_says_so_and_harms_nothing() {
    let dir = tempfile::tempdir().expect("a temporary folder can be made");
    let mut settings = Settings::default();
    settings.set(dir.path(), chosen("x"));
    let blocker = dir.path().join("a file");
    fs::write(&blocker, "in the way").expect("the test can write a file");
    assert!(settings.save(&blocker.join("settings.json")).is_err());
    let folder = dir.path().join("settings.json");
    fs::create_dir(&folder).expect("the test can make a folder");
    fs::write(folder.join("inside"), "a file").expect("the test can write a file");
    assert!(settings.save(&folder).is_err());
    assert_eq!(tree(dir.path()).len(), 2);
}

/// Question: on the first start the folder may not exist. Making it and saying
/// that it failed are both allowed; saving nothing without a word is not.
#[test]
fn saving_into_a_missing_folder_is_not_silent() {
    let dir = tempfile::tempdir().expect("a temporary folder can be made");
    let file = dir.path().join("dupe").join("settings.json");
    let mut settings = Settings::default();
    settings.set(dir.path(), chosen("x"));
    if settings.save(&file).is_ok() {
        assert_eq!(Settings::load(&file), settings);
    }
}

/// Tells a watching thread to stop, also when the test fails before it is done:
/// otherwise the scope would wait for that thread for ever.
#[cfg(unix)]
struct StopWhenDropped<'a>(&'a AtomicBool);

#[cfg(unix)]
impl Drop for StopWhenDropped<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// Whoever reads the file while it is being saved sees the old one or the new
/// one, never a part: that is also what a power cut would leave.
#[cfg(unix)]
#[test]
fn settings_are_written_whole_or_not_at_all() {
    let dir = tempfile::tempdir().expect("a temporary folder can be made");
    let file = dir.path().join("settings.json");
    let mut settings = Settings::default();
    for n in 0..500 {
        settings.set(&dir.path().join(n.to_string()), chosen("!trash"));
    }
    settings.save(&file).expect("the settings can be saved");
    let done = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let reader = scope.spawn(|| {
            let mut reads = 0;
            while !done.load(Ordering::Relaxed) {
                let bytes = fs::read(&file).expect("the file is always there");
                if serde_json::from_slice::<serde_json::Value>(&bytes).is_err() {
                    return Err(bytes.len());
                }
                reads += 1;
            }
            Ok(reads)
        });
        let stop = StopWhenDropped(&done);
        for _ in 0..60 {
            settings.save(&file).expect("the settings can be saved");
        }
        drop(stop);
        let reads = reader.join().expect("the reader does not panic");
        assert!(
            reads.is_ok(),
            "a reader saw a file of {reads:?} bytes, cut short"
        );
    });
}
