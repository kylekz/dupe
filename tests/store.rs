//! The store over real files, a real record of moves and real settings,
//! headless. Only the scan and the previews are made up: they answer at once,
//! or when a test lets them.

use std::{
    fs,
    future::Future,
    io,
    path::{Path, PathBuf},
    pin::Pin,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    time::{Duration, Instant, UNIX_EPOCH},
};

use dupe::store::{CoreEngine, Engine, Fate, FolderProblem, Page, Preview, Store};
use dupe_core::{
    FileId, Format, Group, MatchLevel, MediaFile, MediaInfo, ScanReport,
    plan::{Picks, Plan},
    rules::{Rule, RuleSet},
    scan::ScanOptions,
    session::{Progress, ScanError},
    settings::FolderSettings,
    trash::{
        Batch, MoveRequest, NameProblem, PlaceProblem, RenameRequest, Report, TrashPlace, Unlisted,
    },
};
use nsh_core::{
    element::{
        Root,
        desktop::{on_app_quit, on_quit_request},
        engine_context,
    },
    platform::{Idiom, Os},
    prelude::*,
};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

/// Holds background work where a test wants it.
#[derive(Default)]
struct Gate {
    shut: Mutex<bool>,
    opened: Condvar,
    waiting: AtomicUsize,
}

impl Gate {
    fn shut(&self) {
        *self.shut.lock().unwrap() = true;
    }

    fn open(&self) {
        *self.shut.lock().unwrap() = false;
        self.opened.notify_all();
    }

    /// Work is held here now.
    fn holds(&self) -> bool {
        self.waiting.load(Ordering::SeqCst) > 0
    }

    fn pass(&self) {
        let shut = self.shut.lock().unwrap();
        self.waiting.fetch_add(1, Ordering::SeqCst);
        let (_shut, late) = self
            .opened
            .wait_timeout_while(shut, Duration::from_secs(20), |shut| *shut)
            .unwrap();
        self.waiting.fetch_sub(1, Ordering::SeqCst);
        assert!(!late.timed_out(), "nobody opened the gate");
    }
}

struct TestEngine {
    core: CoreEngine,
    scans: Gate,
    moves: Gate,
    previews: Gate,
    /// Panics in the call named here.
    fault: Mutex<&'static str>,
    /// Previews being made, and the most there were while files moved.
    reading: AtomicUsize,
    read_while_moving: AtomicUsize,
}

impl TestEngine {
    fn new(data: &Path) -> Self {
        Self {
            core: CoreEngine::new(Some(data.join("data")), Some(data.join("cache"))),
            scans: Gate::default(),
            moves: Gate::default(),
            previews: Gate::default(),
            fault: Mutex::new(""),
            reading: AtomicUsize::new(0),
            read_while_moving: AtomicUsize::new(0),
        }
    }

    fn may_fail(&self, call: &str) {
        let fault = *self.fault.lock().unwrap();
        assert!(fault != call, "the fault this test asked for");
    }
}

/// Files with the same bytes are copies.
fn scan(options: &ScanOptions) -> io::Result<ScanReport> {
    let mut found: Vec<PathBuf> = Vec::new();
    let mut folders = vec![options.root.clone()];
    while let Some(folder) = folders.pop() {
        if options.exclude.contains(&folder) {
            continue;
        }
        for entry in fs::read_dir(folder)? {
            let path = entry?.path();
            if path.is_dir() {
                folders.push(path);
            } else {
                found.push(path);
            }
        }
    }
    found.sort();
    let mut same: Vec<(Vec<u8>, Vec<PathBuf>)> = Vec::new();
    for path in found {
        let bytes = fs::read(&path)?;
        match same.iter_mut().find(|(other, _)| *other == bytes) {
            Some((_, paths)) => paths.push(path),
            None => same.push((bytes, vec![path])),
        }
    }
    let mut report = ScanReport {
        root: options.root.clone(),
        ..ScanReport::default()
    };
    for (_, paths) in same {
        report.scanned += paths.len();
        if paths.len() < 2 {
            continue;
        }
        let first = report.files.len();
        for path in paths {
            let meta = fs::metadata(&path)?;
            let modified = meta.modified()?.duration_since(UNIX_EPOCH).unwrap();
            report.files.push(MediaFile {
                rel: path.strip_prefix(&options.root).unwrap().to_owned(),
                format: Format::Jpeg,
                size: meta.len(),
                modified_ms: Some(modified.as_millis() as i64),
                info: MediaInfo::default(),
                path,
            });
        }
        report.groups.push(Group {
            level: MatchLevel::Identical,
            files: (first..report.files.len()).collect(),
        });
    }
    Ok(report)
}

impl Engine for TestEngine {
    fn last_folder(&self) -> Option<PathBuf> {
        self.core.last_folder()
    }

    fn settings_of(&self, folder: &Path) -> FolderSettings {
        self.core.settings_of(folder)
    }

    fn remember(&self, folder: &Path, settings: &FolderSettings) -> io::Result<()> {
        self.core.remember(folder, settings)
    }

    fn check_folder(&self, folder: &Path) -> Result<(), FolderProblem> {
        self.core.check_folder(folder)
    }

    fn check_place(&self, root: &Path, place: &TrashPlace) -> Result<(), PlaceProblem> {
        self.core.check_place(root, place)
    }

    fn has_ffmpeg(&self) -> bool {
        false
    }

    fn scan(&self, options: &ScanOptions, progress: &Progress) -> Result<ScanReport, ScanError> {
        self.may_fail("scan");
        // The engine turns a trash folder down.
        dupe_core::scan::list_media(options, progress).map_err(ScanError::Root)?;
        let report = scan(options).map_err(ScanError::Root);
        self.scans.pass();
        report
    }

    fn plan(&self, report: &ScanReport, rules: &RuleSet, picks: &Picks) -> Plan {
        self.may_fail("plan");
        self.core.plan(report, rules, picks)
    }

    fn disk_changed(&self) {
        self.core.disk_changed();
    }

    fn check_name(&self, name: &str) -> Result<(), NameProblem> {
        self.core.check_name(name)
    }

    fn destination(&self, root: &Path, place: &TrashPlace, rel: &Path) -> PathBuf {
        self.core.destination(root, place, rel)
    }

    fn trash_folders(&self, root: &Path) -> Vec<PathBuf> {
        self.core.trash_folders(root)
    }

    fn hidden_photos(&self, root: &Path, place: &TrashPlace) -> Option<PathBuf> {
        self.core.hidden_photos(root, place)
    }

    fn unlisted(&self) -> Unlisted {
        self.core.unlisted()
    }

    fn last_copies(&self) -> Vec<PathBuf> {
        self.core.last_copies()
    }

    fn execute(
        &self,
        root: &Path,
        place: &TrashPlace,
        moves: &[MoveRequest],
        renames: &[RenameRequest],
        on_file: &mut dyn FnMut(usize),
    ) -> io::Result<(Batch, Report)> {
        self.read_while_moving
            .fetch_max(self.reading.load(Ordering::SeqCst), Ordering::SeqCst);
        self.moves.pass();
        let result = self.core.execute(root, place, moves, renames, on_file);
        self.may_fail("execute");
        result
    }

    fn batches(&self) -> Vec<Batch> {
        self.core.batches()
    }

    fn restore(&self, batch: &str, trashed: &[PathBuf]) -> io::Result<Report> {
        self.core.restore(batch, trashed)
    }

    fn forget(&self, batch: &str, trashed: &[PathBuf]) -> io::Result<()> {
        self.core.forget(batch, trashed)
    }

    fn forget_away(&self, folder: &Path) -> io::Result<()> {
        self.core.forget_away(folder)
    }

    /// The file itself, as long as it is there.
    fn preview(&self, path: &Path, _: u32) -> Option<PathBuf> {
        self.reading.fetch_add(1, Ordering::SeqCst);
        self.previews.pass();
        self.reading.fetch_sub(1, Ordering::SeqCst);
        path.is_file().then(|| path.to_owned())
    }
}

type Script = Box<dyn FnOnce(Store) -> Pin<Box<dyn Future<Output = ()>>> + Send>;

/// What a test hands to the app's thread.
struct Play {
    engine: Arc<TestEngine>,
    script: Mutex<Option<Script>>,
    ended: mpsc::Sender<bool>,
}

/// Says how the script ended, also when a check in it failed.
struct Ending {
    told: mpsc::Sender<bool>,
    well: bool,
}

impl Drop for Ending {
    fn drop(&mut self) {
        let _ = self.told.send(self.well);
    }
}

#[component]
fn Stage() -> impl IntoElement {
    let play = engine_context::<Play>().expect("the test gives a script");
    let store = Store::new(play.engine.clone());
    let script = play.script.lock().unwrap().take().expect("one run");
    // As the page of a new scan does: no scan starts before the folder was looked at.
    store.keep_checking();
    let ending = Ending {
        told: play.ended.clone(),
        well: false,
    };
    on_quit_request(move || store.quit_when_done());
    on_app_quit(move || store.before_quit());
    spawn(async move {
        // Whole, or it would be dropped before the script runs.
        let mut ending = ending;
        script(store).await;
        ending.well = true;
    });
    view()
}

/// The app over `engine`, with `script` running as its own code.
fn start<F>(
    engine: &Arc<TestEngine>,
    script: impl FnOnce(Store) -> F + Send + 'static,
) -> (Headless, mpsc::Receiver<bool>)
where
    F: Future<Output = ()> + 'static,
{
    let (ended, ending) = mpsc::channel();
    let mut config = EngineConfig::new(Root::of::<Stage>());
    config.environment.os = Os::Windows;
    config.environment.idiom = Idiom::Desktop;
    config.environment.file_requests = true;
    config.context = config.context.with(Play {
        engine: engine.clone(),
        script: Mutex::new(Some(Box::new(|store| Box::pin(script(store))))),
        ended,
    });
    (Headless::start(config).expect("the app starts"), ending)
}

/// Runs `script` to its end.
fn play<F>(engine: &Arc<TestEngine>, script: impl FnOnce(Store) -> F + Send + 'static)
where
    F: Future<Output = ()> + 'static,
{
    play_and_confirm(engine, || {}, script);
}

/// [`play`], and says yes to every question after `meanwhile`.
fn play_and_confirm<F>(
    engine: &Arc<TestEngine>,
    meanwhile: impl Fn(),
    script: impl FnOnce(Store) -> F + Send + 'static,
) -> Headless
where
    F: Future<Output = ()> + 'static,
{
    let (mut app, ending) = start(engine, script);
    app.answer_dialogs_myself();
    let started = Instant::now();
    loop {
        if let Some(asked) = app.pending_dialog() {
            let yes = asked.buttons.last().expect("it can be answered");
            let yes = nsh_testing::DialogAnswer::Press(yes.text.to_string());
            meanwhile();
            app.answer_dialog(yes).unwrap();
        }
        if let Ok(well) = ending.try_recv() {
            assert!(well, "a check in the script failed: see above");
            return app;
        }
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "the script did not end"
        );
        app.wait(Duration::from_millis(20))
            .expect("the script runs");
    }
}

/// Waits until `holds`, in the app's own time.
async fn until(what: &str, holds: impl Fn() -> bool) {
    for _ in 0..1000 {
        if untracked(&holds) {
            return;
        }
        timer(Duration::from_millis(10)).await;
    }
    panic!("waited too long: {what}");
}

/// A folder of files, each `(name, content)`.
struct Photos {
    folder: tempfile::TempDir,
    engine: Arc<TestEngine>,
}

impl Photos {
    fn new(files: &[(&str, &str)]) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let photos = Self {
            engine: Arc::new(TestEngine::new(folder.path())),
            folder,
        };
        photos.add("A", files);
        photos
    }

    /// Another folder to scan, or more files in one.
    fn add(&self, root: &str, files: &[(&str, &str)]) {
        for (name, content) in files {
            let path = self.root(root).join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, content).unwrap();
        }
    }

    fn root(&self, root: &str) -> PathBuf {
        self.folder.path().join(root)
    }

    /// Every file under `root` with its content.
    fn on_disk(&self, root: &str) -> Vec<(String, String)> {
        let root = self.root(root);
        let mut files = Vec::new();
        let mut folders = vec![root.clone()];
        while let Some(folder) = folders.pop() {
            for entry in fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    folders.push(path);
                } else {
                    let rel = path.strip_prefix(&root).unwrap();
                    files.push((
                        rel.to_string_lossy().replace('\\', "/"),
                        fs::read_to_string(&path).unwrap(),
                    ));
                }
            }
        }
        files.sort();
        files
    }

    fn names(&self, root: &str) -> Vec<String> {
        self.on_disk(root)
            .into_iter()
            .map(|(name, _)| name)
            .collect()
    }
}

/// Scans `root` and waits until its plan is ready.
async fn reviewed(store: Store, root: PathBuf) {
    store.choose(root);
    scanning(store).await;
    planned(store).await;
}

async fn scanning(store: Store) {
    until("the folder", || store.may_scan()).await;
    store.start_scan();
    assert!(untracked(|| store.is_scanning()));
}

async fn planned(store: Store) {
    until("the plan", || {
        store.page() == Page::Review && store.is_planned()
    })
    .await;
    // Longer than a double press.
    timer(Duration::from_millis(1100)).await;
}

async fn moved(store: Store) {
    store.move_files();
    assert!(
        untracked(|| store.moving().is_some()),
        "nothing began to move"
    );
    until("the move", || {
        store.moving().is_none() && store.is_planned()
    })
    .await;
}

async fn restored(store: Store) {
    assert!(
        untracked(|| store.restoring().is_some()),
        "nothing began to go back"
    );
    until("the restore", || {
        store.restoring().is_none() && store.is_planned()
    })
    .await;
}

fn file(store: Store, name: &str) -> FileId {
    untracked(|| store.report(|r| r.files.iter().position(|f| f.rel == Path::new(name))))
        .flatten()
        .unwrap_or_else(|| panic!("no {name} in the report"))
}

fn fate(store: Store, name: &str) -> Fate {
    let id = file(store, name);
    let groups = untracked(|| store.report(|r| r.groups.len())).unwrap();
    (0..groups)
        .filter_map(|g| untracked(|| store.group(g)))
        .flat_map(|g| g.files)
        .find(|(file, _)| *file == id)
        .unwrap()
        .1
}

fn notice(store: Store) -> String {
    untracked(|| store.notice()).map_or_else(String::new, |n| n.to_string())
}

/// Rules that keep the file with the clean name, and tidy a kept name.
fn by_name(store: Store) {
    store.change(|s| s.rules.order = vec![Rule::CleanName]);
}

// --- What moves -----------------------------------------------------------

#[test]
fn a_review_never_moves_with_another_folders_settings() {
    let photos = Photos::new(&[("a.jpg", "one"), ("a (1).jpg", "one")]);
    photos.add("B", &[("b.jpg", "two")]);
    let (a, b) = (photos.root("A"), photos.root("B"));
    play(&photos.engine, move |store| async move {
        reviewed(store, a.clone()).await;
        store.choose(b);
        store.change(|s| {
            s.trash = TrashPlace::InScanned {
                name: "other".into(),
            }
        });
        // Straight back to the review, not through the back button.
        store.go(Page::Review);
        until("the plan", || store.is_planned()).await;
        assert_eq!(untracked(|| store.folder()), a);
        moved(store).await;
    });
    assert_eq!(photos.names("A"), ["!trash/a (1).jpg", "a.jpg"]);
}

#[test]
fn the_second_press_on_scan_does_not_move_what_a_quick_scan_found() {
    let photos = Photos::new(&[("a.jpg", "one"), ("a (1).jpg", "one")]);
    let root = photos.root("A");
    play(&photos.engine, move |store| async move {
        store.choose(root);
        scanning(store).await;
        until("the plan", || {
            store.page() == Page::Review && store.is_planned()
        })
        .await;
        // The move's button is where the scan's was, and has the same keys.
        store.move_files();
        assert!(untracked(|| store.moving().is_none()));
        timer(Duration::from_millis(1100)).await;
        moved(store).await;
    });
    assert_eq!(photos.names("A"), ["!trash/a (1).jpg", "a.jpg"]);
}

#[test]
fn a_move_runs_once_and_picks_wait_for_it() {
    let photos = Photos::new(&[("a.jpg", "one"), ("a (1).jpg", "one")]);
    let root = photos.root("A");
    let engine = photos.engine.clone();
    play(&photos.engine, move |store| async move {
        reviewed(store, root).await;
        engine.moves.shut();
        store.move_files();
        until("the move", || engine.moves.holds()).await;
        store.move_files();
        store.pick(0, vec![file(store, "a (1).jpg")]);
        store.change(|s| s.rules.order.clear());
        store.start_scan();
        assert_eq!(untracked(|| store.page()), Page::Review);
        engine.moves.open();
        until("the end", || store.moving().is_none() && store.is_planned()).await;
        assert_eq!(fate(store, "a (1).jpg"), Fate::Gone);
        assert_eq!(fate(store, "a.jpg"), Fate::Keep { rename: None });
        assert_eq!(untracked(|| store.batches().len()), 1);
    });
    assert_eq!(photos.names("A"), ["!trash/a (1).jpg", "a.jpg"]);
}

#[test]
fn a_report_that_comes_during_a_move_is_not_mixed_with_it() {
    let photos = Photos::new(&[("a.jpg", "one"), ("a (1).jpg", "one")]);
    photos.add("B", &[("b.jpg", "two"), ("b (1).jpg", "two")]);
    let (a, b) = (photos.root("A"), photos.root("B"));
    let engine = photos.engine.clone();
    play(&photos.engine, move |store| async move {
        reviewed(store, a).await;
        engine.moves.shut();
        store.move_files();
        until("the move", || engine.moves.holds()).await;
        store.show(
            scan(&ScanOptions {
                root: b,
                level: MatchLevel::Identical,
                photos: true,
                videos: true,
                subfolders: true,
                skip_live_clips: true,
                exclude: Vec::new(),
                exclude_names: Vec::new(),
            })
            .unwrap(),
        );
        engine.moves.open();
        until("the end", || store.moving().is_none() && store.is_planned()).await;
        for name in ["b.jpg", "b (1).jpg"] {
            assert_ne!(fate(store, name), Fate::Gone, "{name}");
        }
    });
    assert_eq!(photos.names("B"), ["b (1).jpg", "b.jpg"]);
}

#[test]
fn an_old_scan_that_ends_late_says_nothing() {
    let photos = Photos::new(&[("a.jpg", "one"), ("a (1).jpg", "one")]);
    photos.add("B", &[("b.jpg", "two"), ("b (1).jpg", "two")]);
    let (a, b) = (photos.root("A"), photos.root("B"));
    let engine = photos.engine.clone();
    play(&photos.engine, move |store| async move {
        engine.scans.shut();
        store.choose(a);
        scanning(store).await;
        until("the first scan", || engine.scans.holds()).await;
        store.choose(b.clone());
        scanning(store).await;
        until("the second scan", || {
            engine.scans.waiting.load(Ordering::SeqCst) == 2
        })
        .await;
        engine.scans.open();
        planned(store).await;
        timer(Duration::from_millis(300)).await;
        assert_eq!(untracked(|| store.report(|r| r.root.clone())), Some(b));
    });
}

// --- Undo -------------------------------------------------------------------

#[test]
fn undo_follows_a_kept_file_back_to_its_own_name() {
    let photos = Photos::new(&[("a (1).jpg", "one"), ("x/a.jpg", "one"), ("y/a.jpg", "one")]);
    let root = photos.root("A");
    play(&photos.engine, move |store| async move {
        reviewed(store, root.clone()).await;
        let kept = file(store, "a (1).jpg");
        let place = || untracked(|| store.path_of(kept)).unwrap();
        store.pick(0, vec![kept]);
        until("the plan", || store.is_planned()).await;
        // Twice, as a file looked for under the wrong name would not move again.
        for _ in 0..2 {
            moved(store).await;
            let clean_up = untracked(|| store.moved()).unwrap();
            assert_eq!((clean_up.files, &*clean_up.failed), (2, &[][..]));
            assert_eq!(place(), root.join("a.jpg"));
            assert!(place().is_file());
            store.undo();
            restored(store).await;
            assert_eq!(place(), root.join("a (1).jpg"));
            assert!(place().is_file());
            let tidied = Some("a.jpg".into());
            assert_eq!(fate(store, "a (1).jpg"), Fate::Keep { rename: tidied });
        }
    });
}

#[test]
fn a_file_that_came_back_beside_its_old_name_is_found_there() {
    let photos = Photos::new(&[("a.jpg", "one"), ("a (1).jpg", "one"), ("c.jpg", "one")]);
    let root = photos.root("A");
    play(&photos.engine, move |store| async move {
        by_name(store);
        reviewed(store, root.clone()).await;
        let (a, c) = (file(store, "a.jpg"), file(store, "c.jpg"));
        store.pick(0, vec![c]);
        until("the plan", || store.is_planned()).await;
        moved(store).await;
        fs::write(root.join("a.jpg"), "something else").unwrap();
        store.undo();
        restored(store).await;
        let path = untracked(|| store.path_of(a)).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "one");
        assert!(
            notice(store).contains("a (restored).jpg"),
            "{}",
            notice(store)
        );
        // It can go again, from where it is; what took its name stays.
        moved(store).await;
        assert_eq!(fate(store, "a.jpg"), Fate::Gone);
    });
    assert_eq!(
        photos.on_disk("A"),
        [
            ("!trash/a (1).jpg", "one"),
            ("!trash/a (restored).jpg", "one"),
            ("a.jpg", "something else"),
            ("c.jpg", "one"),
        ]
        .map(|(name, content)| (name.to_owned(), content.to_owned()))
    );
}

#[test]
fn a_try_that_moves_nothing_leaves_the_undo_of_the_last_clean_up() {
    let photos = Photos::new(&[
        ("a.jpg", "one"),
        ("a (1).jpg", "one"),
        ("b.jpg", "two"),
        ("b (1).jpg", "two"),
    ]);
    let root = photos.root("A");
    play(&photos.engine, move |store| async move {
        reviewed(store, root.clone()).await;
        fs::write(root.join("b (1).jpg"), "edited since").unwrap();
        moved(store).await;
        let first = untracked(|| store.moved()).unwrap();
        assert_eq!((first.files, first.failed.len()), (1, 1));
        moved(store).await;
        let second = untracked(|| store.moved()).unwrap();
        assert_eq!((second.files, second.failed.len()), (1, 1));
        store.undo();
        restored(store).await;
        assert!(untracked(|| store.moved()).is_none());
    });
    assert_eq!(
        photos.names("A"),
        ["a (1).jpg", "a.jpg", "b (1).jpg", "b.jpg"]
    );
}

#[test]
fn a_clean_up_undone_in_part_counts_what_is_left() {
    let photos = Photos::new(&[("a.jpg", "one"), ("a (1).jpg", "one"), ("a (2).jpg", "one")]);
    let root = photos.root("A");
    play(&photos.engine, move |store| async move {
        by_name(store);
        reviewed(store, root).await;
        moved(store).await;
        let batch = untracked(|| store.batches())[0].clone();
        assert_eq!(batch.entries.len(), 2);
        store.restore_file(&batch.id, &batch.entries[0]);
        restored(store).await;
        let left = untracked(|| store.moved()).unwrap();
        assert_eq!((left.files, left.bytes), (1, 3));
    });
}

#[test]
fn a_file_asked_back_by_itself_is_kept_from_then_on() {
    let photos = Photos::new(&[("a.jpg", "one"), ("a (1).jpg", "one")]);
    let root = photos.root("A");
    play(&photos.engine, move |store| async move {
        reviewed(store, root).await;
        moved(store).await;
        let batch = untracked(|| store.batches())[0].clone();
        store.restore_file(&batch.id, &batch.entries[0]);
        restored(store).await;
        assert_eq!(fate(store, "a (1).jpg"), Fate::Keep { rename: None });
        assert!(untracked(|| store.plan(|p| p.plan.moves.is_empty())));
        // The rules decide again when the user says so.
        store.unpick(0);
        until("the plan", || store.is_planned()).await;
        assert_eq!(fate(store, "a (1).jpg"), Fate::Trash);
    });
}

// --- The trash folder -------------------------------------------------------

/// The files that the system was asked to put in its own trash.
#[cfg(not(windows))]
fn sent(app: &Headless) -> Vec<String> {
    use nsh_core::file_dialog::FileRequest;
    let requests = app.screen().file_requests().iter();
    let sent = requests.filter_map(|request| match request {
        FileRequest::MoveToTrash(path) => Some(dupe::format::name(Path::new(path))),
        _ => None,
    });
    sent.collect()
}

#[test]
#[cfg(not(windows))]
fn emptying_leaves_what_may_be_the_last_copy() {
    let photos = Photos::new(&[
        ("a.jpg", "one"),
        ("a (1).jpg", "one"),
        ("b.jpg", "two"),
        ("b (1).jpg", "two"),
    ]);
    let root = photos.root("A");
    let app = play_and_confirm(
        &photos.engine,
        || {},
        move |store| async move {
            reviewed(store, root.clone()).await;
            by_name(store);
            until("the plan", || store.is_planned()).await;
            moved(store).await;
            // The user threw the kept one away since.
            fs::remove_file(root.join("a.jpg")).unwrap();
            until("the record", || store.batches().len() == 1).await;
            store.empty_trash();
            until("the end", || !store.returned().is_empty()).await;
            let returned = untracked(|| store.returned());
            let [stayed] = &returned[0].stayed[..] else {
                panic!("{returned:?}");
            };
            assert_eq!(stayed.original, root.join("a (1).jpg"));
            assert!(stayed.why.contains("may be the last one"));
        },
    );
    assert_eq!(sent(&app), ["b (1).jpg"]);
}

#[test]
#[cfg(not(windows))]
fn emptying_sends_nothing_when_the_folder_is_not_what_was_shown() {
    let photos = Photos::new(&[("a.jpg", "one"), ("a (1).jpg", "one")]);
    let root = photos.root("A");
    let trashed = root.join("!trash/a (1).jpg");
    // Another picture under that name, while the question is open.
    let meanwhile = || {
        fs::remove_file(&trashed).unwrap();
        fs::write(&trashed, "another picture").unwrap();
    };
    let app = play_and_confirm(&photos.engine, meanwhile, move |store| async move {
        reviewed(store, root).await;
        by_name(store);
        until("the plan", || store.is_planned()).await;
        moved(store).await;
        until("the record", || store.batches().len() == 1).await;
        store.empty_trash();
        until("the end", || store.notice().is_some()).await;
        assert!(notice(store).contains("nothing was sent"));
        assert!(untracked(|| store.restoring().is_none()));
        assert_eq!(untracked(|| store.batches().len()), 0);
    });
    assert_eq!(sent(&app), Vec::<String>::new());
}

#[test]
fn a_folder_that_is_gone_is_forgotten_and_its_files_are_not_touched() {
    let photos = Photos::new(&[("a.jpg", "one"), ("a (1).jpg", "one")]);
    let (root, elsewhere) = (photos.root("A"), photos.root("B"));
    let app = play_and_confirm(
        &photos.engine,
        || {},
        move |store| async move {
            reviewed(store, root.clone()).await;
            by_name(store);
            until("the plan", || store.is_planned()).await;
            moved(store).await;
            fs::rename(&root, &elsewhere).unwrap();
            store.go(Page::Trash);
            until("the missing folder", || !store.unlisted().away.is_empty()).await;
            let away = untracked(|| store.unlisted()).away[0].clone();
            assert_eq!((&away.folder, away.files), (&root, 1));
            store.forget_away(away);
            until("the end", || store.unlisted().away.is_empty()).await;
        },
    );
    drop(app);
    assert_eq!(photos.names("B"), ["!trash/a (1).jpg", "a.jpg"]);
}

#[test]
fn an_album_that_the_trash_folder_would_hide_is_told() {
    let photos = Photos::new(&[("a.jpg", "one"), ("2019/b.jpg", "two")]);
    let root = photos.root("A");
    play(&photos.engine, move |store| async move {
        store.choose(root);
        until("the folder", || store.may_scan()).await;
        store.name_trash("2019");
        until("the warning", || store.hidden_photos().is_some()).await;
        let said = untracked(|| store.hidden_photos()).unwrap();
        assert!(said.contains("2019 already has photos"), "{said}");
        // It is a warning: the user may want just that.
        assert!(untracked(|| store.may_scan()));
        store.name_trash("2020");
        assert_eq!(untracked(|| store.hidden_photos()), None);
    });
}

// --- What is said -----------------------------------------------------------

#[test]
fn a_trash_folder_is_not_scanned_and_the_app_says_why() {
    let photos = Photos::new(&[("a.jpg", "one"), ("a (1).jpg", "one")]);
    let root = photos.root("A");
    play(&photos.engine, move |store| async move {
        store.choose(root.clone());
        store.change(|s| {
            s.trash = TrashPlace::NextToFile {
                name: "!trash".into(),
            }
        });
        reviewed(store, root.clone()).await;
        moved(store).await;
        store.choose(root.join("!trash"));
        scanning(store).await;
        until("the scan's end", || !store.is_scanning()).await;
        assert_eq!(
            notice(store),
            "This is a trash folder of Dupe. Its files are copies already, so they are not scanned."
        );
    });
}

#[test]
fn a_move_another_window_holds_up_says_so() {
    let photos = Photos::new(&[("a.jpg", "one"), ("a (1).jpg", "one")]);
    let root = photos.root("A");
    let record = photos.folder.path().join("data/moves");
    play(&photos.engine, move |store| async move {
        reviewed(store, root).await;
        let lock = fs::File::create(record.join("lock")).unwrap();
        lock.lock().unwrap();
        moved(store).await;
        assert!(
            notice(store).contains("another window"),
            "{}",
            notice(store)
        );
    });
    assert_eq!(photos.names("A"), ["a (1).jpg", "a.jpg"]);
}

#[test]
fn a_trash_folder_that_holds_the_photos_is_turned_down_in_words() {
    let photos = Photos::new(&[("a.jpg", "one"), ("a (1).jpg", "one")]);
    let root = photos.root("A");
    let above = photos.folder.path().to_owned();
    play(&photos.engine, move |store| async move {
        reviewed(store, root).await;
        store.change(|s| s.trash = TrashPlace::Folder { path: above });
        moved(store).await;
        assert!(
            notice(store).contains("holds the folder"),
            "{}",
            notice(store)
        );
    });
    assert_eq!(photos.names("A"), ["a (1).jpg", "a.jpg"]);
}

#[test]
fn a_fault_in_the_background_never_leaves_the_app_waiting() {
    let photos = Photos::new(&[("a.jpg", "one"), ("a (1).jpg", "one")]);
    let root = photos.root("A");
    let engine = photos.engine.clone();
    play(&photos.engine, move |store| async move {
        *engine.fault.lock().unwrap() = "scan";
        store.choose(root.clone());
        scanning(store).await;
        until("the scan's end", || !store.is_scanning()).await;
        assert_eq!(untracked(|| store.page()), Page::Start);
        assert!(notice(store).contains("fault"));

        *engine.fault.lock().unwrap() = "execute";
        reviewed(store, root.clone()).await;
        store.move_files();
        until("the move's end", || store.moving().is_none()).await;
        assert!(notice(store).contains("fault"));
        // It moved before the fault: the review knows, and nothing goes twice.
        *engine.fault.lock().unwrap() = "";
        until("the plan", || store.is_planned()).await;
        until("the record", || store.batches().len() == 1).await;
        assert_eq!(fate(store, "a (1).jpg"), Fate::Gone);
    });
    assert_eq!(photos.names("A"), ["!trash/a (1).jpg", "a.jpg"]);
}

// --- Previews ---------------------------------------------------------------

#[test]
fn a_file_that_moved_still_has_a_preview() {
    let photos = Photos::new(&[("a.jpg", "one"), ("a (1).jpg", "one")]);
    let root = photos.root("A");
    play(&photos.engine, move |store| async move {
        reviewed(store, root).await;
        moved(store).await;
        let gone = file(store, "a (1).jpg");
        until("the preview", || {
            store.preview(gone, 400) != Preview::Pending
        })
        .await;
        assert!(matches!(
            untracked(|| store.preview(gone, 400)),
            Preview::Ready(_)
        ));
    });
}

#[test]
fn files_move_only_when_no_preview_reads_them() {
    let photos = Photos::new(&[("a.jpg", "one"), ("a (1).jpg", "one")]);
    let root = photos.root("A");
    let engine = photos.engine.clone();
    play(&photos.engine, move |store| async move {
        reviewed(store, root).await;
        engine.previews.shut();
        let going = file(store, "a (1).jpg");
        let _ = untracked(|| store.preview(going, 400));
        until("the preview", || engine.previews.holds()).await;
        store.move_files();
        timer(Duration::from_millis(300)).await;
        engine.previews.open();
        until("the move", || store.moving().is_none()).await;
        assert_eq!(engine.read_while_moving.load(Ordering::SeqCst), 0);
        // And they go on afterwards.
        until("the next preview", || {
            store.preview(going, 1600) != Preview::Pending
        })
        .await;
    });
}

// --- Settings ----------------------------------------------------------------

// --- The end ------------------------------------------------------------------

#[test]
fn quitting_waits_for_the_files() {
    let photos = Photos::new(&[("a.jpg", "one"), ("a (1).jpg", "one")]);
    let root = photos.root("A");
    let engine = photos.engine.clone();
    let (mut app, ending) = start(&photos.engine, move |store| async move {
        reviewed(store, root).await;
        engine.moves.shut();
        store.move_files();
        until("the move", || engine.moves.holds()).await;
    });
    let started = Instant::now();
    while !ending.try_recv().is_ok_and(|well| well) {
        assert!(started.elapsed() < Duration::from_secs(30), "no move");
        app.wait(Duration::from_millis(20)).unwrap();
    }
    app.quit_request().unwrap();
    app.wait(Duration::from_millis(300)).unwrap();
    assert!(!app.quit());
    photos.engine.moves.open();
    for _ in 0..500 {
        if app.quit() {
            break;
        }
        app.wait(Duration::from_millis(20)).unwrap();
    }
    assert!(app.quit());
    assert_eq!(photos.names("A"), ["!trash/a (1).jpg", "a.jpg"]);
}

#[test]
fn quitting_with_nothing_under_way_is_at_once() {
    let photos = Photos::new(&[]);
    let (mut app, _) = start(&photos.engine, |_| async {});
    app.wait(Duration::from_millis(100)).unwrap();
    app.quit_request().unwrap();
    app.wait(Duration::from_millis(100)).unwrap();
    assert!(app.quit());
}

fn trash_named(name: &str) -> FolderSettings {
    FolderSettings {
        trash: TrashPlace::InScanned { name: name.into() },
        ..FolderSettings::default()
    }
}

#[test]
fn two_windows_do_not_lose_each_others_settings() {
    let folder = tempfile::tempdir().unwrap();
    let data = Some(folder.path().to_owned());
    let (one, two) = (
        CoreEngine::new(data.clone(), None),
        CoreEngine::new(data.clone(), None),
    );
    let (a, b) = (folder.path().join("A"), folder.path().join("B"));
    one.remember(&a, &trash_named("of a")).unwrap();
    two.remember(&b, &trash_named("of b")).unwrap();
    let after = CoreEngine::new(data, None);
    assert_eq!(after.settings_of(&a), trash_named("of a"));
    assert_eq!(after.settings_of(&b), trash_named("of b"));
    assert_eq!(after.last_folder(), Some(b));
}

/// A backup or an antivirus can hold the file for a moment, just as dupe starts.
#[test]
#[cfg(windows)]
fn settings_that_could_not_be_read_are_not_written_over() {
    use std::os::windows::fs::OpenOptionsExt;

    let folder = tempfile::tempdir().unwrap();
    let data = Some(folder.path().to_owned());
    let (a, b) = (folder.path().join("A"), folder.path().join("B"));
    let before = CoreEngine::new(data.clone(), None);
    before.remember(&a, &trash_named("of a")).unwrap();
    before.remember(&b, &trash_named("of b")).unwrap();
    let file = folder.path().join("settings.json");
    let old = fs::read(&file).unwrap();
    let hold = || {
        let mut options = fs::File::options();
        options.read(true).share_mode(0).open(&file).unwrap()
    };

    let held = hold();
    let engine = CoreEngine::new(data.clone(), None);
    assert_eq!(engine.settings_of(&a), FolderSettings::default());
    assert!(engine.remember(&a, &trash_named("new")).is_err());
    drop(held);
    assert_eq!(fs::read(&file).unwrap(), old);
    // Read when it is let go of, and what was changed meanwhile is kept.
    assert_eq!(engine.settings_of(&b), trash_named("of b"));
    assert_eq!(engine.settings_of(&a), trash_named("new"));
    assert_eq!(
        fs::read(folder.path().join("settings.json.bad")).unwrap(),
        old
    );

    // A scan saves the settings on screen. The defaults that stood in are no change.
    let held = hold();
    let engine = CoreEngine::new(data.clone(), None);
    drop(held);
    engine.remember(&b, &FolderSettings::default()).unwrap();
    assert_eq!(
        CoreEngine::new(data, None).settings_of(&b),
        trash_named("of b")
    );
}

#[test]
fn a_folder_keeps_its_own_trash_place() {
    let photos = Photos::new(&[]);
    let (a, b) = (photos.root("A"), photos.root("B"));
    play(&photos.engine, move |store| async move {
        store.choose(a.clone());
        store.change(|s| {
            s.trash = TrashPlace::InScanned {
                name: "of a".into(),
            }
        });
        store.choose(b);
        store.change(|s| {
            s.trash = TrashPlace::NextToFile {
                name: "of b".into(),
            }
        });
        store.choose(a);
        assert_eq!(
            untracked(|| store.setting(|s| s.trash.clone())),
            TrashPlace::InScanned {
                name: "of a".into()
            }
        );
        timer(Duration::from_millis(500)).await;
    });
    let after = TestEngine::new(photos.folder.path());
    assert_eq!(
        after.settings_of(&photos.root("A")).trash,
        TrashPlace::InScanned {
            name: "of a".into()
        }
    );
    assert_eq!(
        after.settings_of(&photos.root("B")).trash,
        TrashPlace::NextToFile {
            name: "of b".into()
        }
    );
}
