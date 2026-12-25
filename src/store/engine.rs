//! What the store asks of `dupe_core`, behind a trait so the demo
//! (`src/demo.rs`) can answer from sample data. Everything here may touch the
//! disk: the store calls it on background threads, except where noted.

use std::{
    collections::HashMap,
    fs, io,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard, OnceLock},
    thread,
    time::{Duration, UNIX_EPOCH},
};

use dupe_core::{
    Format, MediaFile, ScanReport,
    plan::{Picks, Plan, build_plan},
    probe::probe,
    rules::RuleSet,
    scan::ScanOptions,
    session::{Progress, ScanError, run_scan},
    settings::{FolderSettings, Settings},
    thumbs,
    trash::{
        self, Batch, Journal, MoveRequest, NameProblem, PlaceProblem, RenameRequest, Report,
        TrashPlace, Unlisted,
    },
    video::Ffmpeg,
};

use super::{
    cache,
    ready::{FolderProblem, look_at_folder},
};

pub trait Engine: Send + Sync {
    /// The folder used last. Quick: called on the UI's thread.
    fn last_folder(&self) -> Option<PathBuf>;
    /// What dupe remembers of `folder`. Quick: called on the UI's thread.
    fn settings_of(&self, folder: &Path) -> FolderSettings;
    fn remember(&self, folder: &Path, settings: &FolderSettings) -> io::Result<()>;

    /// Whether `folder` can be scanned.
    fn check_folder(&self, folder: &Path) -> Result<(), FolderProblem>;
    /// Whether files of `root` can go to `place`.
    fn check_place(&self, root: &Path, place: &TrashPlace) -> Result<(), PlaceProblem>;
    /// Whether re-saved videos can be compared here.
    fn has_ffmpeg(&self) -> bool;

    fn scan(&self, options: &ScanOptions, progress: &Progress) -> Result<ScanReport, ScanError>;
    fn plan(&self, report: &ScanReport, rules: &RuleSet, picks: &Picks) -> Plan;
    /// Files moved or changed: what [`plan`](Self::plan) knows of the disk is old.
    fn disk_changed(&self);

    /// Quick: called on the UI's thread.
    fn check_name(&self, name: &str) -> Result<(), NameProblem>;
    /// Quick: called on the UI's thread.
    fn destination(&self, root: &Path, place: &TrashPlace, rel: &Path) -> PathBuf;
    fn trash_folders(&self, root: &Path) -> Vec<PathBuf>;
    /// The folder with the person's own photos that scans of `root` leave out
    /// while duplicates go to `place`.
    fn hidden_photos(&self, root: &Path, place: &TrashPlace) -> Option<PathBuf>;
    fn execute(
        &self,
        root: &Path,
        place: &TrashPlace,
        moves: &[MoveRequest],
        renames: &[RenameRequest],
        on_file: &mut dyn FnMut(usize),
    ) -> io::Result<(Batch, Report)>;
    fn batches(&self) -> Vec<Batch>;
    /// What [`batches`](Self::batches) cannot show.
    fn unlisted(&self) -> Unlisted;
    /// Files in the trash folders whose kept copy is gone: each may be the last one.
    fn last_copies(&self) -> Vec<PathBuf>;
    fn restore(&self, batch: &str, trashed: &[PathBuf]) -> io::Result<Report>;
    fn forget(&self, batch: &str, trashed: &[PathBuf]) -> io::Result<()>;
    /// Drops the record of the files in `folder`, one of [`Unlisted::away`].
    fn forget_away(&self, folder: &Path) -> io::Result<()>;

    /// A preview file of the picture or video at `path`, at most `max_side`
    /// wide or tall; `None` when dupe cannot show it.
    fn preview(&self, path: &Path, max_side: u32) -> Option<PathBuf>;
    /// Removes previews that were not used for long, when there are many.
    fn tidy_previews(&self) {}
}

/// `dupe_core`, with its files in nsh's folders for the app.
pub struct CoreEngine {
    settings_file: Option<PathBuf>,
    remembered: Mutex<Remembered>,
    journal: Option<PathBuf>,
    previews: PathBuf,
    ffmpeg: OnceLock<Option<Ffmpeg>>,
    seen: Mutex<Seen>,
}

#[derive(Default)]
struct Remembered {
    settings: Settings,
    /// Changes that are not on disk yet: what could not be saved is tried
    /// again with the next change.
    unsaved: Vec<(PathBuf, FolderSettings)>,
    /// Another program had the file when it was read: `settings` are not what
    /// is in it.
    unread: bool,
}

/// Which paths exist, asked again for every change of a rule.
#[derive(Default)]
struct Seen {
    exists: HashMap<PathBuf, bool>,
    /// Counts the times the disk changed.
    round: u64,
}

impl CoreEngine {
    /// `data` and `cache` are nsh's folders for the app.
    pub fn new(data: Option<PathBuf>, cache: Option<PathBuf>) -> Self {
        let settings_file = data.as_ref().map(|dir| dir.join("settings.json"));
        let read = settings_file.as_deref().map(Settings::try_load);
        Self {
            settings_file,
            remembered: Mutex::new(Remembered {
                unread: matches!(read, Some(Err(_))),
                settings: read.and_then(Result::ok).unwrap_or_default(),
                unsaved: Vec::new(),
            }),
            journal: data.map(|dir| dir.join("moves")),
            previews: cache
                .unwrap_or_else(|| std::env::temp_dir().join("dupe"))
                .join("previews"),
            ffmpeg: OnceLock::new(),
            seen: Mutex::default(),
        }
    }

    fn journal(&self) -> io::Result<Journal> {
        match &self.journal {
            Some(dir) => Journal::open(dir),
            None => Err(io::Error::other("there is no folder for the app's data")),
        }
    }

    fn remembered(&self) -> MutexGuard<'_, Remembered> {
        self.remembered.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Reads the settings again when that did not work before. What this
    /// window saves was changed without having seen them, so a copy stays.
    fn read_again(&self) {
        let Some(file) = &self.settings_file else {
            return;
        };
        if !self.remembered().unread {
            return;
        }
        let Ok(mut settings) = Settings::try_load(file) else {
            return;
        };
        if settings != Settings::default() {
            Settings::keep_copy(file);
        }
        let mut remembered = self.remembered();
        (remembered.unsaved).retain(|(folder, changed)| !is_old_news(&settings, folder, changed));
        for (folder, changed) in &remembered.unsaved {
            settings.set(folder, changed.clone());
            settings.last_folder = Some(folder.clone());
        }
        remembered.settings = settings;
        remembered.unread = false;
    }

    fn seen(&self) -> MutexGuard<'_, Seen> {
        self.seen.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Whether something has the name `path`: a file, a folder or a broken
    /// link. What cannot be told counts as there, so no file gets that name.
    fn exists(&self, path: &Path) -> bool {
        let round = {
            let seen = self.seen();
            if let Some(exists) = seen.exists.get(path) {
                return *exists;
            }
            seen.round
        };
        // Not under the lock: a network drive can take its time, and the UI's
        // thread waits for the same lock in `disk_changed`.
        let asked = fs::symlink_metadata(path);
        let exists = !asked.is_err_and(|error| error.kind() == io::ErrorKind::NotFound);
        let mut seen = self.seen();
        if seen.round == round {
            seen.exists.insert(path.to_owned(), exists);
        }
        exists
    }
}

/// The defaults that stood in while `read` could not be read, and not a change.
fn is_old_news(read: &Settings, folder: &Path, changed: &FolderSettings) -> bool {
    read.knows(folder) && *changed == FolderSettings::default()
}

/// Waits for its turn among windows that write the same file. A drive that
/// cannot lock, or a window that hangs, is no reason not to save.
fn turn(lock: &Path) -> Option<fs::File> {
    let mut options = fs::File::options();
    let file = options.create(true).truncate(false).write(true).open(lock);
    let file = file.ok()?;
    for _ in 0..100 {
        match file.try_lock() {
            Err(fs::TryLockError::WouldBlock) => thread::sleep(Duration::from_millis(20)),
            _ => break,
        }
    }
    Some(file)
}

impl Engine for CoreEngine {
    fn last_folder(&self) -> Option<PathBuf> {
        self.remembered().settings.last_folder.clone()
    }

    fn settings_of(&self, folder: &Path) -> FolderSettings {
        self.read_again();
        self.remembered().settings.of(folder)
    }

    fn remember(&self, folder: &Path, settings: &FolderSettings) -> io::Result<()> {
        if self.remembered().unread {
            self.read_again();
            let remembered = self.remembered();
            if !remembered.unread && is_old_news(&remembered.settings, folder, settings) {
                return Ok(());
            }
        }
        let unsaved = {
            let mut remembered = self.remembered();
            remembered.settings.set(folder, settings.clone());
            remembered.settings.last_folder = Some(folder.to_owned());
            remembered.unsaved.retain(|(other, _)| other != folder);
            let change = (folder.to_owned(), settings.clone());
            remembered.unsaved.push(change);
            remembered.unsaved.clone()
        };
        let Some(file) = &self.settings_file else {
            return Ok(());
        };
        if let Some(dir) = file.parent() {
            fs::create_dir_all(dir)?;
        }
        // Only what changed here is written: another window may have saved
        // other folders since this one read the file.
        let _turn = turn(&file.with_extension("lock"));
        // Not over a file that another program holds: this window's changes
        // wait for the next time.
        let mut all = Settings::try_load(file)?;
        if all == Settings::default() {
            // Gone or damaged: this window still knows what it said.
            all = self.remembered().settings.clone();
        }
        for (folder, settings) in &unsaved {
            all.set(folder, settings.clone());
            all.last_folder = Some(folder.clone());
        }
        all.save(file)?;
        (self.remembered().unsaved).retain(|change| !unsaved.contains(change));
        Ok(())
    }

    fn check_folder(&self, folder: &Path) -> Result<(), FolderProblem> {
        look_at_folder(folder)
    }

    fn check_place(&self, root: &Path, place: &TrashPlace) -> Result<(), PlaceProblem> {
        trash::check_place(root, place)
    }

    fn has_ffmpeg(&self) -> bool {
        self.ffmpeg.get_or_init(Ffmpeg::find).is_some()
    }

    fn scan(&self, options: &ScanOptions, progress: &Progress) -> Result<ScanReport, ScanError> {
        run_scan(options, progress)
    }

    fn plan(&self, report: &ScanReport, rules: &RuleSet, picks: &Picks) -> Plan {
        build_plan(report, rules, picks, &|path| self.exists(path))
    }

    fn disk_changed(&self) {
        let mut seen = self.seen();
        seen.exists.clear();
        seen.round += 1;
    }

    fn check_name(&self, name: &str) -> Result<(), NameProblem> {
        trash::check_name(name)
    }

    fn destination(&self, root: &Path, place: &TrashPlace, rel: &Path) -> PathBuf {
        trash::destination(root, place, rel)
    }

    fn trash_folders(&self, root: &Path) -> Vec<PathBuf> {
        self.journal()
            .map(|journal| journal.trash_folders(root))
            .unwrap_or_default()
    }

    fn hidden_photos(&self, root: &Path, place: &TrashPlace) -> Option<PathBuf> {
        self.journal().ok()?.hidden_photos(root, place)
    }

    fn execute(
        &self,
        root: &Path,
        place: &TrashPlace,
        moves: &[MoveRequest],
        renames: &[RenameRequest],
        on_file: &mut dyn FnMut(usize),
    ) -> io::Result<(Batch, Report)> {
        self.journal()?
            .execute(root, place, moves, renames, on_file)
    }

    fn batches(&self) -> Vec<Batch> {
        match self.journal() {
            Ok(journal) => journal.batches(),
            Err(error) => {
                log::error!("the record of moved files cannot be read: {error}");
                Vec::new()
            }
        }
    }

    fn unlisted(&self) -> Unlisted {
        self.journal()
            .map(|journal| journal.unlisted())
            .unwrap_or_default()
    }

    fn last_copies(&self) -> Vec<PathBuf> {
        self.journal()
            .map(|journal| journal.last_copies())
            .unwrap_or_default()
    }

    fn restore(&self, batch: &str, trashed: &[PathBuf]) -> io::Result<Report> {
        self.journal()?.restore(batch, trashed)
    }

    fn forget(&self, batch: &str, trashed: &[PathBuf]) -> io::Result<()> {
        self.journal()?.forget(batch, trashed)
    }

    fn forget_away(&self, folder: &Path) -> io::Result<()> {
        self.journal()?.forget_away(folder)
    }

    fn preview(&self, path: &Path, max_side: u32) -> Option<PathBuf> {
        let format = Format::of(path)?;
        let metadata = fs::metadata(path).ok()?;
        let modified_ms = metadata
            .modified()
            .ok()
            .map(|at| match at.duration_since(UNIX_EPOCH) {
                Ok(after) => after.as_millis() as i64,
                Err(before) => -(before.duration().as_millis() as i64),
            });
        let file = MediaFile {
            path: path.to_owned(),
            rel: path.file_name().map(PathBuf::from).unwrap_or_default(),
            format,
            size: metadata.len(),
            modified_ms,
            // A video's picture is from a moment in it, so its length matters.
            // This also turns down a file that is only in the cloud by now.
            info: probe(path).ok()?,
        };
        fs::create_dir_all(&self.previews).ok()?;
        let ffmpeg = self.ffmpeg.get_or_init(Ffmpeg::find).as_ref();
        let preview = thumbs::preview(&file, max_side, &self.previews, ffmpeg)?;
        cache::used(&preview);
        Some(preview)
    }

    fn tidy_previews(&self) {
        cache::tidy(&self.previews, cache::LIMIT);
    }
}
