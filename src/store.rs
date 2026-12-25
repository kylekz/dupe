//! The app's state. Pages read it with these functions (tracked: a binding
//! that reads one follows it) and change it with these functions; nothing
//! else writes it. Get it with [`store`] in a component's body.
//!
//! Everything that touches the disk runs on background threads. No original
//! is ever held open here: on Windows it could not be moved.

mod engine;
mod planned;
mod ready;
mod recycle;
mod returned;
mod thumbs;

use std::{
    collections::{HashMap, HashSet},
    io,
    ops::Deref,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use dupe_core::{
    FileId, GroupId, MatchLevel, MediaFile, MediaKind, ScanReport, Skipped,
    plan::Picks,
    rules::{DecidedBy, Outcome, Rule},
    scan::ScanOptions,
    session::{Progress, ScanError, Snapshot, Stage},
    settings::FolderSettings,
    trash::{
        Batch, Entry, EntryState, MoveRequest, NameProblem, RenameRequest, Report, TrashPlace,
        Trouble,
    },
};
use nsh_core::{
    element::desktop::{WindowRef, current_window},
    prelude::*,
    time::Instant,
};

pub use self::{
    engine::{CoreEngine, Engine},
    planned::{Done, Planned},
    ready::{FolderProblem, FolderState, look_at_folder},
    returned::{Returned, Stayed},
    thumbs::Preview,
};
use crate::format;

/// The screens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    /// Choosing a folder and what to look for.
    Start,
    Scanning,
    /// The groups found and the keep rules.
    Review,
    /// One group's copies side by side.
    Compare(GroupId),
    /// What was moved.
    Trash,
    /// Every control of `ui` in every state (`DUPE_DEMO=gallery`).
    Gallery,
}

/// Which groups the review shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Filter {
    All,
    NeedsPick,
    Identical,
    /// Resized or re-saved, and similar shots.
    Resaved,
    Videos,
}

impl Filter {
    pub const ALL: [Self; 5] = [
        Self::All,
        Self::NeedsPick,
        Self::Identical,
        Self::Resaved,
        Self::Videos,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::NeedsPick => "Needs your pick",
            Self::Identical => "Identical",
            Self::Resaved => "Resized or re-saved",
            Self::Videos => "Videos",
        }
    }
}

/// What happens to one file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fate {
    /// It stays; under a new name when its copy mark goes.
    Keep { rename: Option<String> },
    /// It goes to the trash folder.
    Trash,
    /// It is in the trash folder already.
    Gone,
    /// Nothing decides its group.
    Undecided,
}

/// A group as the rules and picks leave it now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupState {
    /// What decided; `None` while the group needs a pick.
    pub by: Option<DecidedBy>,
    /// Its files with their fates, in the group's order.
    pub files: Vec<(FileId, Fate)>,
    /// Files of it moved already: its decision is final until they are put back.
    pub settled: bool,
}

/// Something under way with a known end: files moving, or going back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Work {
    pub done: usize,
    pub total: usize,
}

/// The clean-up done last, until it is undone or a new scan starts.
#[derive(Debug, Clone, PartialEq)]
pub struct Moved {
    pub batch: Batch,
    pub files: usize,
    pub bytes: u64,
    /// The files that stayed where they were, and why.
    pub failed: Vec<(PathBuf, Trouble)>,
}

/// Shared data compared by identity, so setting a signal to it never walks it.
#[derive(Debug, Default)]
pub struct Shared<T>(Arc<T>);

impl<T> Shared<T> {
    pub(crate) fn new(value: T) -> Self {
        Self(Arc::new(value))
    }
}

impl<T> Clone for Shared<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<T> PartialEq for Shared<T> {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl<T> Deref for Shared<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.0
    }
}

/// The running scan: dropped from the store when it ends or is stopped.
#[derive(Clone)]
struct Scan {
    progress: Progress,
    /// When files started to be read, and how many were done then.
    pace: Option<(Instant, usize)>,
}

/// Settings on their way to the disk: one write at a time, the newest of each folder.
#[derive(Default)]
struct Saving {
    running: bool,
    waiting: Vec<(PathBuf, FolderSettings)>,
}

/// The app's state: a `Copy` handle, held in context ([`store`]).
#[derive(Clone, Copy)]
pub struct Store {
    engine: Stored<Arc<dyn Engine>>,
    previews: thumbs::Previews,
    owner: Owner,

    page: Signal<Page>,
    back: Signal<Page>,
    notice: Signal<Option<SharedString>>,

    folder: Signal<PathBuf>,
    settings: Signal<FolderSettings>,
    saving: Stored<Saving>,
    ready: ready::Ready,

    scan: Stored<Option<Scan>>,
    scanning: Signal<bool>,
    snapshot: Signal<Snapshot>,
    seconds_left: Signal<Option<u64>>,

    report: Signal<Option<Shared<ScanReport>>>,
    /// The last scan when it found no duplicates: there is nothing to review.
    nothing: Signal<Option<Shared<ScanReport>>>,
    /// The folder `report` is of, as the user chose it.
    scanned: Stored<PathBuf>,
    picks: Signal<Shared<Picks>>,
    done: Signal<Shared<Done>>,
    planned: Signal<Shared<Planned>>,
    /// Counts the changes a plan depends on; `planned` is of `planned_for`.
    plan_asked: Signal<u64>,
    planned_for: Signal<u64>,
    filter: Signal<Filter>,

    moving: Signal<Option<Work>>,
    moved: Signal<Option<Shared<Moved>>>,
    batches: Signal<Shared<Vec<Batch>>>,
    restoring: Signal<Option<Work>>,
    returned: Signal<Shared<Vec<Returned>>>,
    asking: Signal<bool>,

    window: Stored<Option<WindowRef>>,
    closing: Stored<bool>,
}

/// The app's state. In a component's body, not in a handler.
pub fn store() -> Store {
    use_context::<Store>().expect("the app provides its store")
}

/// The folder a first start proposes.
fn pictures() -> PathBuf {
    let home = dirs::home_dir();
    let in_home = home.as_ref().map(|home| home.join("Pictures"));
    dirs::picture_dir()
        .or_else(|| in_home.filter(|dir| dir.is_dir()))
        .or(home)
        .unwrap_or_else(|| PathBuf::from(std::path::MAIN_SEPARATOR_STR))
}

impl Store {
    /// The state over `engine`. Its signals live as long as the owner it is made under.
    pub fn new(engine: Arc<dyn Engine>) -> Self {
        let folder = engine.last_folder().unwrap_or_else(pictures);
        let settings = engine.settings_of(&folder);
        let engine = stored(engine);
        let this = Self {
            engine,
            previews: thumbs::Previews::new(engine),
            owner: Owner::current(),
            page: signal(Page::Start),
            back: signal(Page::Start),
            notice: signal(None),
            folder: signal(folder),
            settings: signal(settings),
            saving: stored(Saving::default()),
            ready: ready::Ready::new(),
            scan: stored(None),
            scanning: signal(false),
            snapshot: signal(Snapshot::default()),
            seconds_left: signal(None),
            report: signal(None),
            nothing: signal(None),
            scanned: stored(PathBuf::new()),
            picks: signal(Shared::default()),
            done: signal(Shared::default()),
            planned: signal(Shared::default()),
            plan_asked: signal(0),
            planned_for: signal(0),
            filter: signal(Filter::All),
            moving: signal(None),
            moved: signal(None),
            batches: signal(Shared::default()),
            restoring: signal(None),
            returned: signal(Shared::default()),
            asking: signal(false),
            window: stored(None),
            closing: stored(false),
        };
        this.reload_batches();
        this
    }

    fn engine(&self) -> Arc<dyn Engine> {
        self.engine.get()
    }

    // --- Pages -------------------------------------------------------------

    pub fn page(&self) -> Page {
        self.page.get()
    }

    /// Shows `page`. Leaving for the trash folder or a comparison remembers
    /// where [`go_back`](Self::go_back) returns to.
    pub fn go(&self, page: Page) {
        let now = self.page.get_untracked();
        if now == page {
            return;
        }
        batch(|| {
            if !matches!(now, Page::Trash | Page::Compare(_)) {
                self.back.set(now);
            }
            if page == Page::Trash {
                self.reload_batches();
            }
            self.page.set(page);
        });
    }

    /// The setup of a new scan, or the scan that is running.
    pub fn new_scan(&self) {
        self.go(if self.scanning.get_untracked() {
            Page::Scanning
        } else {
            Page::Start
        });
    }

    /// Back to where the user was: from the trash folder, a comparison, or
    /// the setup of another scan. False where there is nothing to go back to.
    pub fn go_back(&self) -> bool {
        match self.page.get_untracked() {
            Page::Compare(_) => self.page.set(Page::Review),
            Page::Trash => self.page.set(self.back.get_untracked()),
            Page::Scanning if !self.scanning.get_untracked() => self.page.set(Page::Start),
            Page::Start if self.report.with_untracked(Option::is_some) => {
                // The review is of the folder it scanned, with that folder's settings.
                let scanned = self.scanned.get();
                batch(|| {
                    if self.folder.with_untracked(|f| *f != scanned) {
                        self.settings.set(self.settings_of(&scanned));
                        self.folder.set(scanned);
                        self.replan();
                    }
                    self.page.set(Page::Review);
                });
            }
            _ => return false,
        }
        true
    }

    /// Where [`go_back`](Self::go_back) returns to from the trash folder.
    pub fn back_page(&self) -> Page {
        self.back.get()
    }

    /// Something went wrong outside any one control: said in a bar under the header.
    pub fn notice(&self) -> Option<SharedString> {
        self.notice.get()
    }

    pub fn say(&self, text: impl Into<SharedString>) {
        self.notice.set(Some(text.into()));
    }

    pub fn clear_notice(&self) {
        self.notice.set(None);
    }

    // --- The folder and its settings ---------------------------------------

    pub fn folder(&self) -> PathBuf {
        self.folder.get()
    }

    /// The folder as a person writes it.
    pub fn folder_label(&self) -> SharedString {
        self.folder.with(|f| format::path(f)).into()
    }

    /// Sets up a scan of `folder` with what dupe remembers of it. A running scan stops.
    pub fn choose(&self, folder: PathBuf) {
        if self.is_moving_untracked() {
            self.say("Wait until the files have moved, then choose the folder again.");
            return;
        }
        self.stop_scan();
        batch(|| {
            self.settings.set(self.settings_of(&folder));
            self.folder.set(folder);
            self.nothing.set(None);
            self.notice.set(None);
            self.page.set(Page::Start);
        });
    }

    fn settings_of(&self, folder: &Path) -> FolderSettings {
        let waiting = self.saving.with(|s| {
            let mut waiting = s.waiting.iter();
            waiting.find(|(f, _)| f == folder).map(|(_, s)| s.clone())
        });
        waiting.unwrap_or_else(|| self.engine().settings_of(folder))
    }

    /// Asks for a folder in the system's dialog, then [`choose`](Self::choose)s it.
    pub fn browse(&self) {
        let this = *self;
        let dialog = file_dialog()
            .title("Choose a folder to scan")
            .directory(self.folder.get_untracked())
            .open_folder();
        self.task(async move {
            match dialog.await {
                Ok(Some(folder)) => this.choose(folder),
                Ok(None) => {}
                Err(error) => {
                    log::error!("no folder dialog: {error}");
                    this.say(
                        "The folder dialog did not open. Drop a folder on this window instead.",
                    );
                }
            }
        });
    }

    /// What was dropped on the window: a folder, or a file in one.
    pub fn dropped(&self, uris: &[String]) {
        let Some(path) = uris.iter().find_map(|u| nsh_core::access::file_url_path(u)) else {
            return;
        };
        let this = *self;
        self.task(async move {
            let folder = blocking(move || {
                if path.is_dir() {
                    Some(path)
                } else {
                    path.parent().map(Path::to_owned)
                }
            })
            .await;
            if let Ok(Some(folder)) = folder {
                this.choose(folder);
            }
        });
    }

    /// One value of the folder's settings (tracked).
    pub fn setting<T>(&self, read: impl FnOnce(&FolderSettings) -> T) -> T {
        self.settings.with(read)
    }

    /// Changes the folder's settings and remembers them.
    pub fn change(&self, change: impl FnOnce(&mut FolderSettings)) {
        let before = self.settings.get_untracked();
        let mut settings = before.clone();
        change(&mut settings);
        if settings == before {
            return;
        }
        let rules = settings.rules != before.rules;
        batch(|| {
            self.settings.set(settings);
            if rules {
                self.replan();
            }
        });
        self.save();
    }

    /// Writes the folder's settings in the background.
    fn save(&self) {
        let folder = self.folder.get_untracked();
        let settings = self.settings.get_untracked();
        let running = self.saving.with(|s| {
            s.waiting.retain(|(f, _)| *f != folder);
            s.waiting.push((folder, settings));
            std::mem::replace(&mut s.running, true)
        });
        if running {
            return;
        }
        let this = *self;
        self.task(async move {
            loop {
                let next = this.saving.with(|s| {
                    s.running = !s.waiting.is_empty();
                    s.running.then(|| s.waiting.remove(0))
                });
                let Some((folder, settings)) = next else {
                    return;
                };
                let engine = this.engine();
                let written = blocking(move || engine.remember(&folder, &settings)).await;
                if let Ok(Err(error)) = written {
                    log::error!("settings: {error}");
                    this.say(
                        "Your settings could not be saved. They still apply until you close Dupe.",
                    );
                }
            }
        });
    }

    /// Asks for the folder [`TrashPlace::Folder`] moves to.
    pub fn browse_trash(&self) {
        let this = *self;
        let dialog = file_dialog().title("Choose a trash folder").open_folder();
        self.task(async move {
            match dialog.await {
                Ok(Some(path)) => this.change(|s| s.trash = TrashPlace::Folder { path }),
                Ok(None) => {}
                Err(error) => {
                    log::error!("no folder dialog: {error}");
                    this.say("The folder dialog did not open.");
                }
            }
        });
    }

    /// Why `name` cannot be a trash folder's name, for the field it is typed in.
    pub fn name_problem(&self, name: &str) -> Option<SharedString> {
        let problem = self.engine().check_name(name).err()?;
        Some(match problem {
            NameProblem::Empty => "Type a folder name.".into(),
            NameProblem::Character(c) if c.is_control() => {
                "A folder name can’t hold that character.".into()
            }
            NameProblem::Character(c) => format!("A folder name can’t hold {c}").into(),
            NameProblem::Ending => "A folder name can’t end in a dot or a space.".into(),
            NameProblem::Reserved => "Windows keeps that name for itself. Pick another.".into(),
            NameProblem::TooLong => "That name is too long.".into(),
        })
    }

    /// Where `rel`, a file relative to the scanned folder, would go.
    pub fn destination(&self, rel: &Path) -> PathBuf {
        let folder = self.folder.get();
        self.settings
            .with(|s| self.engine().destination(&folder, &s.trash, rel))
    }

    /// The trash place in a few words: `~/Pictures/!trash`, `!trash next to each file`.
    pub fn trash_label(&self) -> SharedString {
        let folder = self.folder.get();
        self.settings.with(|s| place_label(&folder, &s.trash))
    }

    // --- Rules -------------------------------------------------------------

    /// Puts `rule` in use, last, or out of use.
    pub fn use_rule(&self, rule: Rule, on: bool) {
        self.change(|s| {
            s.rules.order.retain(|r| *r != rule);
            if on {
                s.rules.order.push(rule);
            }
        });
    }

    /// Moves `rule` to place `to` (0 is asked first).
    pub fn move_rule(&self, rule: Rule, to: usize) {
        self.change(|s| {
            let order = &mut s.rules.order;
            if let Some(from) = order.iter().position(|r| *r == rule) {
                order.remove(from);
                order.insert(to.min(order.len()), rule);
            }
        });
    }

    /// How many groups `rule` decides now.
    pub fn decided_by(&self, rule: Rule) -> usize {
        self.planned
            .with(|p| p.decided.get(&rule).copied().unwrap_or(0))
    }

    // --- Scanning ----------------------------------------------------------

    /// Scans the folder with its settings, and shows how it goes.
    pub fn start_scan(&self) {
        if self.is_moving_untracked() || !untracked(|| self.may_scan()) {
            return;
        }
        self.stop_scan();
        let engine = self.engine();
        let root = self.folder.get_untracked();
        let settings = self.settings.get_untracked();
        let progress = Progress::new();
        self.scan.replace(Some(Scan {
            progress: progress.clone(),
            pace: None,
        }));
        batch(|| {
            self.snapshot.set(Snapshot::default());
            self.seconds_left.set(None);
            self.scanning.set(true);
            self.nothing.set(None);
            self.notice.set(None);
            self.page.set(Page::Scanning);
        });
        self.save();
        let this = *self;
        let watch = self
            .owner
            .run(|| set_interval(Duration::from_millis(200), move || this.poll()));
        self.task(async move {
            let watched = progress.clone();
            let result = blocking(move || {
                let options = scan_options(&*engine, root, &settings);
                let report = engine.scan(&options, &watched)?;
                // A drive that was pulled out leaves files that cannot be read and
                // no duplicates, which would look like a clean folder.
                if !report.skipped.is_empty() && engine.check_folder(&options.root).is_err() {
                    return Err(ScanError::Root(io::Error::other("it went away")));
                }
                Ok(report)
            })
            .await;
            watch.cancel();
            // Stopped, or another scan started: this one no longer counts.
            if progress.is_cancelled() {
                return;
            }
            this.poll();
            this.scan.replace(None);
            batch(|| {
                this.scanning.set(false);
                match result {
                    Ok(Ok(report)) => this.show(report),
                    Ok(Err(ScanError::Cancelled)) => this.page.set(Page::Start),
                    Ok(Err(ScanError::Root(error))) => {
                        log::error!("scan: {error}");
                        this.page.set(Page::Start);
                        this.say(format!(
                            "The scan stopped: {} can’t be read any more.",
                            this.folder_label()
                        ));
                    }
                    Err(error) => {
                        log::error!("scan: {error}");
                        this.page.set(Page::Start);
                        this.say("The scan stopped because of a fault in Dupe. Nothing was moved.");
                    }
                }
            });
        });
    }

    /// Stops a running scan and forgets what it found.
    pub fn stop_scan(&self) {
        if let Some(scan) = self.scan.replace(None) {
            scan.progress.cancel();
            self.scanning.set(false);
            if self.page.get_untracked() == Page::Scanning {
                self.page.set(Page::Start);
            }
        }
    }

    fn poll(&self) {
        let snapshot = self.scan.with(|scan| {
            let scan = scan.as_mut()?;
            let snapshot = scan.progress.snapshot();
            if snapshot.total > 0 && scan.pace.is_none() {
                scan.pace = Some((Instant::now(), snapshot.done));
            }
            Some((snapshot, scan.pace))
        });
        let Some((snapshot, pace)) = snapshot else {
            return;
        };
        let left = pace.and_then(|(since, done)| {
            let seconds = since.elapsed().as_secs_f64();
            let read = snapshot.done.checked_sub(done).filter(|n| *n > 0)?;
            // The first seconds say little about the rest.
            (seconds > 3.0).then(|| {
                (seconds / read as f64 * snapshot.total.saturating_sub(snapshot.done) as f64) as u64
            })
        });
        batch(|| {
            self.seconds_left.set(left);
            self.snapshot.set(snapshot);
        });
    }

    /// Shows a scan that is not running, for a photograph of its page.
    #[cfg(debug_assertions)]
    pub(crate) fn pose_scan(&self, progress: Progress, seconds_left: u64) {
        let snapshot = progress.snapshot();
        self.scan.replace(Some(Scan {
            progress,
            pace: None,
        }));
        batch(|| {
            self.snapshot.set(snapshot);
            self.seconds_left.set(Some(seconds_left));
            self.scanning.set(true);
            self.page.set(Page::Scanning);
        });
    }

    pub fn is_scanning(&self) -> bool {
        self.scanning.get()
    }

    /// One value of the running scan (tracked; the scan is looked at five times a second).
    pub fn snapshot<T>(&self, read: impl FnOnce(&Snapshot) -> T) -> T {
        self.snapshot.with(read)
    }

    /// Reads the files left out by the running scan, or by the one that found
    /// nothing. Not tracked: their number is in the [`snapshot`](Self::snapshot).
    pub fn left_out<T>(&self, read: impl FnOnce(&[Skipped]) -> T) -> T {
        let running = self.scan.with(|s| s.as_ref().map(|s| s.progress.clone()));
        match running {
            Some(progress) => progress.left_out(read),
            None => self
                .nothing
                .with_untracked(|r| read(r.as_ref().map_or(&[], |r| &r.skipped))),
        }
    }

    /// One value of the last scan when it found no duplicates (tracked).
    pub fn found_nothing<T>(&self, read: impl FnOnce(&ScanReport) -> T) -> Option<T> {
        self.nothing.with(|r| r.as_deref().map(read))
    }

    /// `About 2 minutes left`, once that can be told.
    pub fn time_left(&self) -> Option<SharedString> {
        let seconds = self.seconds_left.get()?;
        Some(match seconds.div_ceil(60) {
            0 | 1 => "Less than a minute left".into(),
            m if m < 60 => format!("About {m} minutes left").into(),
            m => {
                let hours = (m + 30) / 60;
                format!("About {} left", format::plural(hours as usize, "hour")).into()
            }
        })
    }

    /// Takes in a finished scan and shows its review, or that it found nothing.
    pub fn show(&self, report: ScanReport) {
        self.engine().disk_changed();
        // A file may have changed since its preview was made.
        self.previews.clear();
        let watching = matches!(self.page.get_untracked(), Page::Scanning | Page::Start);
        let next = if report.groups.is_empty() {
            Page::Scanning
        } else {
            Page::Review
        };
        let report = Some(Shared::new(report));
        let (report, nothing) = match next {
            Page::Review => (report, None),
            _ => (None, report),
        };
        batch(|| {
            self.scanned.replace(self.folder.get_untracked());
            self.report.set(report);
            self.nothing.set(nothing);
            self.picks.set(Shared::default());
            self.done.set(Shared::default());
            self.planned.set(Shared::default());
            self.moved.set(None);
            self.filter.set(Filter::All);
            if watching {
                self.page.set(next);
            } else {
                self.back.set(next);
            }
            self.replan();
        });
    }

    // --- What was found ----------------------------------------------------

    pub fn has_report(&self) -> bool {
        self.report.with(Option::is_some)
    }

    /// One value of the scan's report (tracked); `None` before a scan ends.
    pub fn report<T>(&self, read: impl FnOnce(&ScanReport) -> T) -> Option<T> {
        self.report.with(|r| r.as_deref().map(read))
    }

    /// One value of a file (tracked). Its `path` is where the scan found
    /// it: [`path_of`](Self::path_of) knows of a new name.
    pub fn file<T>(&self, file: FileId, read: impl FnOnce(&MediaFile) -> T) -> Option<T> {
        self.report(|r| r.files.get(file).map(read)).flatten()
    }

    /// Where a file is now, a kept one under its new name.
    pub fn path_of(&self, file: FileId) -> Option<PathBuf> {
        self.done
            .with(|d| d.renamed.get(&file).cloned())
            .or_else(|| self.file(file, |f| f.path.clone()))
    }

    /// A preview at most `max_side` wide or tall (tracked: it comes when it is made).
    pub fn preview(&self, file: FileId, max_side: u32) -> Preview {
        // By the path at scan time, so a new name does not make it again.
        match self.file(file, |f| f.path.clone()) {
            Some(path) => self.previews.get(&path, max_side),
            None => Preview::Failed,
        }
    }

    /// A preview of any picture or video: one a running scan names, or one
    /// in a trash folder. A path not absolute is one in the scanned folder.
    pub fn preview_of(&self, path: &Path, max_side: u32) -> Preview {
        let path = self.folder.with_untracked(|root| root.join(path));
        self.previews.get(&path, max_side)
    }

    // --- Deciding ----------------------------------------------------------

    /// Makes the plan again, in the background: the engine may look at the disk.
    fn replan(&self) {
        let Some(report) = self.report.get_untracked() else {
            return;
        };
        let asked = self.plan_asked.get_untracked() + 1;
        self.plan_asked.set(asked);
        let engine = self.engine();
        let rules = self.settings.with_untracked(|s| s.rules.clone());
        let picks = self.picks.get_untracked();
        let done = self.done.get_untracked();
        let this = *self;
        self.task(async move {
            let planned = blocking(move || {
                Planned::new(engine.plan(&report, &rules, &picks), &report, &done)
            })
            .await;
            // A newer change has its own plan coming.
            if this.plan_asked.get_untracked() != asked {
                return;
            }
            match planned {
                Ok(planned) => batch(|| {
                    this.planned.set(Shared::new(planned));
                    this.planned_for.set(asked);
                }),
                Err(error) => {
                    log::error!("plan: {error}");
                    this.say("The rules could not be applied because of a fault in Dupe. Nothing was moved.");
                }
            }
        });
    }

    /// One value of the plan (tracked).
    pub fn plan<T>(&self, read: impl FnOnce(&Planned) -> T) -> T {
        self.planned.with(|p| read(p))
    }

    /// The plan is of the rules and picks as they are now: only then may files move.
    pub fn is_planned(&self) -> bool {
        self.plan_asked.get() == self.planned_for.get()
    }

    /// A group as it is decided now. Read it in a `computed`, so a card
    /// changes only when its own group does.
    pub fn group(&self, group: GroupId) -> Option<GroupState> {
        let files = self.report(|r| r.groups.get(group).map(|g| g.files.clone()))??;
        let done = self.done.get();
        let settled = done.settled.contains_key(&group);
        self.planned.with(|p| {
            let (by, kept) = match p.plan.outcomes.get(group) {
                Some(Outcome::Keep { files, by }) => (Some(*by), files.as_slice()),
                _ => (None, &[][..]),
            };
            let files = files
                .into_iter()
                .map(|file| {
                    let fate = if done.gone.contains(&file) {
                        Fate::Gone
                    } else if by.is_none() {
                        Fate::Undecided
                    } else if kept.contains(&file) {
                        Fate::Keep {
                            rename: p.renames.get(&file).cloned(),
                        }
                    } else {
                        Fate::Trash
                    };
                    (file, fate)
                })
                .collect();
            Some(GroupState { by, files, settled })
        })
    }

    /// Keeps `files` of `group`, whatever the rules say. A settled group stays as it is.
    pub fn pick(&self, group: GroupId, files: Vec<FileId>) {
        self.set_pick(group, Some(files));
    }

    /// Gives `group` back to the rules.
    pub fn unpick(&self, group: GroupId) {
        self.set_pick(group, None);
    }

    fn set_pick(&self, group: GroupId, files: Option<Vec<FileId>>) {
        if self.is_moving_untracked()
            || self.done.with_untracked(|d| d.settled.contains_key(&group))
        {
            return;
        }
        let mut picks = self.picks.with_untracked(|p| (**p).clone());
        let changed = match &files {
            Some(files) => picks.insert(group, files.clone()).as_ref() != Some(files),
            None => picks.remove(&group).is_some(),
        };
        if changed {
            batch(|| {
                self.picks.set(Shared::new(picks));
                self.replan();
            });
        }
    }

    // --- Filters -----------------------------------------------------------

    pub fn filter(&self) -> Filter {
        self.filter.get()
    }

    pub fn set_filter(&self, filter: Filter) {
        self.filter.set(filter);
    }

    /// The groups `filter` lets through, in the report's order. Read it in a `computed`.
    pub fn groups(&self, filter: Filter) -> Vec<GroupId> {
        self.report(|report| {
            let kind = |group: GroupId| {
                let first = report.groups[group].files.first();
                first.map(|f| report.files[*f].kind())
            };
            (0..report.groups.len())
                .filter(|&id| match filter {
                    Filter::All => true,
                    Filter::NeedsPick => self.planned.with(|p| {
                        // No plan yet is not a tie.
                        p.plan.outcomes.get(id) == Some(&Outcome::Undecided)
                    }),
                    Filter::Identical => report.groups[id].level == MatchLevel::Identical,
                    Filter::Resaved => report.groups[id].level > MatchLevel::Identical,
                    Filter::Videos => kind(id) == Some(MediaKind::Video),
                })
                .collect()
        })
        .unwrap_or_default()
    }

    // --- Moving ------------------------------------------------------------

    /// Files moving now.
    pub fn moving(&self) -> Option<Work> {
        self.moving.get()
    }

    fn is_moving_untracked(&self) -> bool {
        self.moving.with_untracked(Option::is_some)
            || self.restoring.with_untracked(Option::is_some)
    }

    /// The last clean-up, to say what it did and to undo it.
    pub fn moved(&self) -> Option<Shared<Moved>> {
        self.moved.get()
    }

    /// Moves what the plan says, in the background. Nothing while the plan
    /// on screen is not the one of the current rules.
    pub fn move_files(&self) {
        let Some(report) = self.report.get_untracked() else {
            return;
        };
        let planned = self.planned.get_untracked();
        if self.is_moving_untracked()
            || !untracked(|| self.is_planned())
            || planned.plan.moves.is_empty()
        {
            return;
        }
        let path = |id: FileId| {
            untracked(|| self.path_of(id)).unwrap_or_else(|| report.files[id].path.clone())
        };
        let moves: Vec<_> = planned
            .plan
            .moves
            .iter()
            .map(|m| MoveRequest {
                path: path(m.file),
                size: report.files[m.file].size,
                modified_ms: report.files[m.file].modified_ms,
                kept: path(m.kept),
            })
            .collect();
        let renames: Vec<_> = planned
            .plan
            .renames
            .iter()
            .map(|r| RenameRequest {
                path: path(r.file),
                new_name: r.new_name.clone(),
            })
            .collect();
        let engine = self.engine();
        let root = report.root.clone();
        let place = self.settings.with_untracked(|s| s.trash.clone());
        let work = Counter::start(self, self.moving, moves.len());
        let this = *self;
        self.notice.set(None);
        self.task(async move {
            let counted = work.count.clone();
            let result = blocking(move || {
                let mut on_file = |done: usize| counted.store(done, Ordering::Relaxed);
                let result = engine.execute(&root, &place, &moves, &renames, &mut on_file);
                engine.disk_changed();
                (result, engine.batches())
            })
            .await;
            work.stop();
            batch(|| {
                this.moving.set(None);
                match result {
                    Ok((Ok((moved, outcome)), batches)) => {
                        this.batches.set(Shared::new(batches));
                        this.after_move(&report, &planned, moved, outcome);
                    }
                    Ok((Err(error), batches)) => {
                        log::error!("moving: {error}");
                        this.batches.set(Shared::new(batches));
                        this.say("Nothing was moved: Dupe could not write its own record of the move first.");
                    }
                    Err(error) => {
                        log::error!("moving: {error}");
                        this.reload_batches();
                        this.say("The move stopped because of a fault in Dupe. The trash folder shows what moved.");
                    }
                }
            });
            this.close_if_asked();
        });
    }

    fn after_move(&self, report: &ScanReport, planned: &Planned, moved: Batch, outcome: Report) {
        let mut done = self.done.with_untracked(|d| (**d).clone());
        done.add(report, &planned.plan, &moved);
        self.done.set(Shared::new(done));
        let in_trash = || {
            moved
                .entries
                .iter()
                .filter(|e| e.state == EntryState::InTrash)
        };
        let (files, bytes) = (in_trash().count(), in_trash().map(|e| e.size).sum());
        self.moved.set(Some(Shared::new(Moved {
            files,
            bytes,
            failed: outcome.failed,
            batch: moved,
        })));
        self.replan();
    }

    /// Puts back every file of the last clean-up.
    pub fn undo(&self) {
        if let Some(moved) = self.moved.get_untracked() {
            self.restore(vec![(moved.batch.id.clone(), in_trash(&moved.batch))]);
        }
    }

    // --- The trash folder --------------------------------------------------

    /// Every clean-up with files still in a trash folder, newest first.
    pub fn batches(&self) -> Shared<Vec<Batch>> {
        self.batches.get()
    }

    fn reload_batches(&self) {
        let engine = self.engine();
        let this = *self;
        self.task(async move {
            if let Ok(batches) = blocking(move || engine.batches()).await {
                // Read again only when it says something new, so the page keeps its rows.
                if this.batches.with_untracked(|now| **now != batches) {
                    this.batches.set(Shared::new(batches));
                }
            }
        });
    }

    /// Files going back now, or being sent to the system's trash.
    pub fn restoring(&self) -> Option<Work> {
        self.restoring.get()
    }

    /// Puts one file back where it came from.
    pub fn restore_file(&self, batch: &str, entry: &Entry) {
        self.restore(vec![(batch.to_owned(), vec![entry.trashed.clone()])]);
    }

    /// Puts back every file of one clean-up.
    pub fn restore_batch(&self, batch: &Batch) {
        self.restore(vec![(batch.id.clone(), in_trash(batch))]);
    }

    /// Puts back every file in the trash folders.
    pub fn restore_all(&self) {
        let all = self
            .batches
            .with_untracked(|b| b.iter().map(|b| (b.id.clone(), in_trash(b))).collect());
        self.restore(all);
    }

    fn restore(&self, asked: Vec<(String, Vec<PathBuf>)>) {
        let total = asked.iter().map(|(_, files)| files.len()).sum();
        if total == 0 || self.is_moving_untracked() {
            return;
        }
        let engine = self.engine();
        let before = self.batches.get_untracked();
        let moved = self.moved.get_untracked();
        let work = Counter::start(self, self.restoring, total);
        let this = *self;
        self.notice.set(None);
        self.task(async move {
            let counted = work.count.clone();
            let ids: Vec<_> = asked.iter().map(|(id, _)| id.clone()).collect();
            let recorded = before.clone();
            let result = blocking(move || {
                let mut returned = Vec::new();
                for (id, files) in &asked {
                    let report = restore_in_steps(&*engine, id, files, &counted);
                    if let Some(batch) = recorded.iter().find(|b| b.id == *id) {
                        returned.push(Returned::restored(batch, report));
                    }
                }
                engine.disk_changed();
                (returned, engine.batches())
            })
            .await;
            work.stop();
            batch(|| {
                this.restoring.set(None);
                let Ok((returned, batches)) = result else {
                    this.reload_batches();
                    this.say("Putting files back stopped because of a fault in Dupe. The trash folder shows what is left.");
                    return;
                };
                if let Some(report) = this.report.get_untracked() {
                    let mut done = this.done.with_untracked(|d| (**d).clone());
                    for id in &ids {
                        let old = before
                            .iter()
                            .find(|b| b.id == *id)
                            .or_else(|| moved.as_deref().map(|m| &m.batch).filter(|b| b.id == *id));
                        if let Some(old) = old {
                            done.take_back(&report, old, batches.iter().find(|b| b.id == *id));
                        }
                    }
                    this.done.set(Shared::new(done));
                    this.replan();
                }
                if moved.is_some_and(|m| !batches.iter().any(|b| b.id == m.batch.id)) {
                    this.moved.set(None);
                }
                this.batches.set(Shared::new(batches));
                // The trash folder's page says it beside each file.
                if this.page.get_untracked() != Page::Trash
                    && let Some(summary) = returned::summary(&returned)
                {
                    this.say(summary);
                }
                this.returned.set(Shared::new(returned));
            });
            this.close_if_asked();
        });
    }

    /// What the last restore or emptying left to explain, by clean-up.
    pub fn returned(&self) -> Shared<Vec<Returned>> {
        self.returned.get()
    }

    /// A question is open over the page: Escape is its answer.
    pub fn is_asking(&self) -> bool {
        self.asking.get()
    }

    /// Asks, then sends every file in the trash folders to the system's own trash.
    pub fn empty_trash(&self) {
        let batches = self.batches.get_untracked();
        let files: Vec<_> = batches.iter().flat_map(in_trash).collect();
        let total = files.len();
        if total == 0 || self.is_moving_untracked() || self.asking.get_untracked() {
            return;
        }
        let this = *self;
        self.task(async move {
            this.asking.set(true);
            let sure = crate::ui::confirm(
                format!("Send {} to {}?", format::plural(total, "file"), crate::format::SYSTEM_TRASH),
                if cfg!(windows) {
                    "Dupe can’t put them back after this, only the Recycle Bin can. Windows asks you first about any file it would have to delete instead."
                } else {
                    "Dupe can’t put them back after this, only the system trash can."
                },
                "Empty trash folder",
            )
            .await;
            this.asking.set(false);
            if !sure || this.is_moving_untracked() {
                return;
            }
            this.notice.set(None);
            this.restoring.set(Some(Work { done: 0, total }));
            let sent = recycle::send(files, move |done| {
                this.restoring.set(Some(Work { done, total }));
            })
            .await;
            let returned = batches.iter().filter_map(|b| Returned::not_sent(b, &sent));
            let returned: Vec<_> = returned.collect();
            let engine = this.engine();
            let forgotten = blocking(move || {
                let sent: HashSet<_> = sent.gone.into_iter().collect();
                for batch in batches.iter() {
                    let mut gone = in_trash(batch);
                    gone.retain(|path| sent.contains(path));
                    if let Err(error) = engine.forget(&batch.id, &gone) {
                        log::error!("the record of moved files: {error}");
                    }
                }
                engine.batches()
            })
            .await;
            batch(|| {
                this.restoring.set(None);
                this.returned.set(Shared::new(returned));
                match forgotten {
                    Ok(batches) => this.batches.set(Shared::new(batches)),
                    Err(_) => this.reload_batches(),
                }
            });
            this.close_if_asked();
        });
    }

    /// Shows a path in Explorer, Finder or the file manager.
    pub fn reveal(&self, path: PathBuf) {
        let this = *self;
        let label = format::path(&path);
        let shown = reveal_path(path);
        self.task(async move {
            if let Err(error) = shown.await {
                log::error!("{label}: {error}");
                this.say(format!(
                    "{label} could not be shown. It may have been moved."
                ));
            }
        });
    }

    /// Opens a picture or a video in the program the system has for it, or a folder in Explorer.
    pub fn open(&self, path: PathBuf) {
        let this = *self;
        let label = format::name(&path);
        let opened = open_path(path);
        self.task(async move {
            if let Err(error) = opened.await {
                log::error!("{label}: {error}");
                this.say(format!(
                    "{label} could not be opened. It may have been moved, or no program is set to open it."
                ));
            }
        });
    }

    // --- Closing -----------------------------------------------------------

    /// Whether the window may close at once: not in the middle of a move.
    pub fn may_close(&self) -> bool {
        self.moving.with(Option::is_none) && self.restoring.with(Option::is_none)
    }

    /// The user closed the window during a move: it closes when the move ends.
    pub fn close_when_done(&self) {
        self.closing.replace(true);
        self.say("Dupe closes as soon as the files have moved.");
    }

    fn close_if_asked(&self) {
        if self.closing.replace(false)
            && let Some(window) = self.window.get()
        {
            window.close();
        }
    }

    /// Tells the store its window, from a component in it.
    pub fn in_this_window(&self) {
        self.window.replace(Some(current_window()));
    }

    /// Runs `future` for the life of the app, not of the component that asked.
    fn task(&self, future: impl Future<Output = ()> + 'static) {
        self.owner.run(|| {
            spawn(future);
        });
    }
}

/// Shows how many files a background thread is through, ten times a second.
struct Counter {
    count: Arc<AtomicUsize>,
    watch: Spawned<()>,
}

impl Counter {
    fn start(store: &Store, shown: Signal<Option<Work>>, total: usize) -> Self {
        let count = Arc::new(AtomicUsize::new(0));
        shown.set(Some(Work { done: 0, total }));
        let watched = count.clone();
        let watch = store.owner.run(|| {
            set_interval(Duration::from_millis(100), move || {
                shown.set(Some(Work {
                    done: watched.load(Ordering::Relaxed).min(total),
                    total,
                }));
            })
        });
        Self { count, watch }
    }

    fn stop(self) {
        self.watch.cancel();
    }
}

/// Restores `files` of one clean-up and counts them. The engine tells how far
/// it is only by returning, and goes over its whole record each time: so few
/// files at once while they are slow, and more and more while they are quick.
fn restore_in_steps(
    engine: &dyn Engine,
    batch: &str,
    mut files: &[PathBuf],
    counted: &AtomicUsize,
) -> Report {
    let mut report = Report::default();
    let mut step = 4;
    while !files.is_empty() {
        let (now, later) = files.split_at(step.min(files.len()));
        let started = std::time::Instant::now();
        match engine.restore(batch, now) {
            Ok(part) => {
                report.done.extend(part.done);
                report.failed.extend(part.failed);
                report.elsewhere.extend(part.elsewhere);
            }
            Err(error) => {
                let why = Trouble::Other(error.to_string());
                let failed = now.iter().map(|file| (file.clone(), why.clone()));
                report.failed.extend(failed);
            }
        }
        counted.fetch_add(now.len(), Ordering::Relaxed);
        files = later;
        if started.elapsed() < Duration::from_millis(500) {
            step *= 4;
        }
    }
    report
}

fn in_trash(batch: &Batch) -> Vec<PathBuf> {
    batch
        .entries
        .iter()
        .filter(|e| e.state == EntryState::InTrash)
        .map(|e| e.trashed.clone())
        .collect()
}

fn scan_options(engine: &dyn Engine, root: PathBuf, settings: &FolderSettings) -> ScanOptions {
    let mut exclude = engine.trash_folders(&root);
    let mut exclude_names = Vec::new();
    match &settings.trash {
        TrashPlace::InScanned { name } => exclude.push(root.join(name)),
        TrashPlace::NextToFile { name } => exclude_names.push(name.clone()),
        TrashPlace::Folder { path } => exclude.push(path.clone()),
    }
    ScanOptions {
        root,
        level: settings.level,
        photos: settings.photos,
        videos: settings.videos,
        subfolders: settings.subfolders,
        skip_live_clips: settings.skip_live_clips,
        exclude,
        exclude_names,
    }
}

/// A trash place in a few words.
pub fn place_label(root: &Path, place: &TrashPlace) -> SharedString {
    match place {
        TrashPlace::InScanned { name } => format::path(&root.join(name)).into(),
        TrashPlace::NextToFile { name } => format!("{name} next to each file").into(),
        TrashPlace::Folder { path } => format::path(path).into(),
    }
}

/// Why a file did not move, and what to do.
pub fn reason(trouble: &Trouble) -> SharedString {
    match trouble {
        Trouble::InUse => "Another program has it open. Close it there and try again.".into(),
        Trouble::Changed => "It changed since the scan. Scan again to include it.".into(),
        Trouble::KeptMissing => "The copy to keep is no longer there, so this one stayed.".into(),
        Trouble::NoPermission => "You don’t have permission to move it.".into(),
        Trouble::DiskFull => "The drive of the trash folder is full.".into(),
        Trouble::Other(what) => what.clone().into(),
    }
}

/// What a scan is doing, in the order it does it.
pub const STAGES: [(Stage, &str); 4] = [
    (Stage::Listing, "List the files"),
    (Stage::Identical, "Match identical files"),
    (Stage::Photos, "Match pictures by how they look"),
    (Stage::Videos, "Match videos by sampled frames"),
];

/// How many groups each filter lets through.
pub fn filter_counts(store: Store) -> Memo<HashMap<Filter, usize>> {
    computed(move || {
        Filter::ALL
            .map(|filter| (filter, store.groups(filter).len()))
            .into()
    })
}
