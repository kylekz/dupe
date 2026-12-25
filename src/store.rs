//! The app's state. Pages read it with these functions (tracked: a binding
//! that reads one follows it) and change it with these functions; nothing
//! else writes it. Get it with [`store`] in a component's body.
//!
//! What it holds is here, with the pages and the notice. What it does is in
//! the modules below, in the order a user goes: `setup`, `scanning`,
//! `deciding`, `moving`, `trash`, `closing`.
//!
//! Everything that touches the disk runs on background threads. No original
//! is ever held open here: on Windows it could not be moved.

mod cache;
mod closing;
mod deciding;
mod engine;
mod moving;
mod planned;
mod ready;
mod recycle;
mod returned;
mod scanning;
mod setup;
mod thumbs;
mod trash;

use std::{
    collections::HashMap,
    ops::Deref,
    path::{Path, PathBuf},
    sync::Arc,
};

use dupe_core::{
    FileId, GroupId, ScanReport,
    plan::Picks,
    rules::DecidedBy,
    session::Snapshot,
    settings::FolderSettings,
    trash::{Batch, TrashPlace, Trouble},
};
use nsh_core::{element::desktop::WindowRef, prelude::*, time::Instant};

use self::{closing::Closing, scanning::Scan, setup::Saving};
pub use self::{
    deciding::filter_counts,
    engine::{CoreEngine, Engine},
    planned::{Done, Planned},
    ready::{FolderProblem, FolderState, look_at_folder},
    returned::{Returned, Stayed},
    scanning::STAGES,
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
    /// With a file the last clean-up could not move. Offered only when there are any.
    NotMoved,
}

impl Filter {
    /// The ones always offered.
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
            Self::NotMoved => "Not moved",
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
    /// The files in `failed` that should have moved.
    pub stayed: HashMap<FileId, Trouble>,
    /// The kept files in `failed`: they stayed under their old name.
    pub unnamed: HashMap<FileId, Trouble>,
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
    /// When the last scan was asked for.
    scan_pressed: Stored<Option<Instant>>,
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
    closing: Stored<Option<Closing>>,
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
            scan_pressed: stored(None),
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
            closing: stored(None),
        };
        this.reload_batches();
        this.tidy_previews();
        this
    }

    fn engine(&self) -> Arc<dyn Engine> {
        self.engine.get()
    }

    /// Clears old previews from the drive, in the background.
    fn tidy_previews(&self) {
        let engine = self.engine();
        self.task(async move {
            if let Err(error) = blocking(move || engine.tidy_previews()).await {
                log::error!("old previews: {error}");
            }
        });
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
        if page == Page::Review {
            self.go_to_review();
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
            Page::Start if self.report.with_untracked(Option::is_some) => self.go_to_review(),
            _ => return false,
        }
        true
    }

    /// The review is of the folder it scanned, with that folder's settings.
    fn go_to_review(&self) {
        let scanned = self.scanned.get();
        let other = self.folder.with_untracked(|f| *f != scanned);
        if other && self.scanning.get_untracked() {
            // The folder and the settings are the running scan's until it ends.
            return;
        }
        batch(|| {
            if other {
                self.settings.set(self.settings_of(&scanned));
                self.folder.set(scanned);
                self.replan();
            }
            self.page.set(Page::Review);
        });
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

    /// Runs `future` for the life of the app, not of the component that asked.
    fn task(&self, future: impl Future<Output = ()> + 'static) {
        self.owner.run(|| {
            spawn(future);
        });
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
        Trouble::KeptChanged => {
            "The copy to keep has changed since the scan, so this one stayed. Scan again.".into()
        }
        Trouble::NoPermission => "You don’t have permission to move it.".into(),
        Trouble::DiskFull => "The drive of the trash folder is full.".into(),
        Trouble::Other(what) => what.clone().into(),
    }
}
