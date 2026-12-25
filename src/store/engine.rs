//! What the store asks of `dupe_core`, behind a trait so the demo
//! (`src/demo.rs`) can answer from sample data. Everything here may touch the
//! disk: the store calls it on background threads, except where noted.

use std::{
    collections::HashMap,
    io,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard, OnceLock},
    time::UNIX_EPOCH,
};

use dupe_core::{
    Format, MediaFile, MediaInfo, ScanReport,
    plan::{Picks, Plan, build_plan},
    rules::RuleSet,
    scan::ScanOptions,
    session::{Progress, ScanError, run_scan},
    settings::{FolderSettings, Settings},
    thumbs,
    trash::{
        self, Batch, Journal, MoveRequest, NameProblem, PlaceProblem, RenameRequest, Report,
        TrashPlace,
    },
    video::Ffmpeg,
};

use super::ready::{FolderProblem, look_at_folder};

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
    fn execute(
        &self,
        root: &Path,
        place: &TrashPlace,
        moves: &[MoveRequest],
        renames: &[RenameRequest],
        on_file: &mut dyn FnMut(usize),
    ) -> io::Result<(Batch, Report)>;
    fn batches(&self) -> Vec<Batch>;
    fn restore(&self, batch: &str, trashed: &[PathBuf]) -> io::Result<Report>;
    fn forget(&self, batch: &str, trashed: &[PathBuf]) -> io::Result<()>;

    /// A preview file of the picture or video at `path`, at most `max_side`
    /// wide or tall; `None` when dupe cannot show it.
    fn preview(&self, path: &Path, max_side: u32) -> Option<PathBuf>;
}

/// `dupe_core`, with its files in nsh's folders for the app.
pub struct CoreEngine {
    settings_file: Option<PathBuf>,
    settings: Mutex<Settings>,
    journal: Option<PathBuf>,
    previews: PathBuf,
    ffmpeg: OnceLock<Option<Ffmpeg>>,
    /// Whether a path exists, asked again for every change of a rule.
    exists: Mutex<HashMap<PathBuf, bool>>,
}

impl CoreEngine {
    /// `data` and `cache` are nsh's folders for the app.
    pub fn new(data: Option<PathBuf>, cache: Option<PathBuf>) -> Self {
        let settings_file = data.as_ref().map(|dir| dir.join("settings.json"));
        let settings = settings_file
            .as_deref()
            .map(Settings::load)
            .unwrap_or_default();
        Self {
            settings_file,
            settings: Mutex::new(settings),
            journal: data.map(|dir| dir.join("moves")),
            previews: cache
                .unwrap_or_else(|| std::env::temp_dir().join("dupe"))
                .join("previews"),
            ffmpeg: OnceLock::new(),
            exists: Mutex::default(),
        }
    }

    fn journal(&self) -> io::Result<Journal> {
        match &self.journal {
            Some(dir) => Journal::open(dir),
            None => Err(io::Error::other("there is no folder for the app's data")),
        }
    }

    fn settings(&self) -> MutexGuard<'_, Settings> {
        self.settings.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Engine for CoreEngine {
    fn last_folder(&self) -> Option<PathBuf> {
        self.settings().last_folder.clone()
    }

    fn settings_of(&self, folder: &Path) -> FolderSettings {
        self.settings().of(folder)
    }

    fn remember(&self, folder: &Path, settings: &FolderSettings) -> io::Result<()> {
        let all = {
            let mut all = self.settings();
            all.set(folder, settings.clone());
            all.last_folder = Some(folder.to_owned());
            all.clone()
        };
        let Some(file) = &self.settings_file else {
            return Ok(());
        };
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        all.save(file)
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
        build_plan(report, rules, picks, &|path| {
            let mut known = self.exists.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(exists) = known.get(path) {
                return *exists;
            }
            // Anything there takes the name, a broken link too.
            let exists = std::fs::symlink_metadata(path).is_ok();
            known.insert(path.to_owned(), exists);
            exists
        })
    }

    fn disk_changed(&self) {
        self.exists
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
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

    fn restore(&self, batch: &str, trashed: &[PathBuf]) -> io::Result<Report> {
        self.journal()?.restore(batch, trashed)
    }

    fn forget(&self, batch: &str, trashed: &[PathBuf]) -> io::Result<()> {
        self.journal()?.forget(batch, trashed)
    }

    fn preview(&self, path: &Path, max_side: u32) -> Option<PathBuf> {
        let format = Format::of(path)?;
        let metadata = std::fs::metadata(path).ok()?;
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
            info: MediaInfo::default(),
        };
        std::fs::create_dir_all(&self.previews).ok()?;
        let ffmpeg = self.ffmpeg.get_or_init(Ffmpeg::find).as_ref();
        thumbs::preview(&file, max_side, &self.previews, ffmpeg)
    }
}
