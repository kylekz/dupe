//! Sample data for building and photographing screens, in development builds only:
//!
//! `DUPE_DEMO=review cargo run`, with `start`, `scanning`, `review`,
//! `moved` (the review after its files moved), `stuck` (some of them could
//! not), `thousands` (of groups), `backup` (most groups differ only by folder),
//! `none` (no duplicates), `compare`, `trash` or `gallery`; add `,dark` or `,light` for an appearance, `,large` or `,200%`
//! for a text size, `,no-ffmpeg` for a computer without it, `,many` for a scan
//! of 100,000 files, and `,unlisted` for moved files that cannot be shown.
//!
//! [`DemoEngine`] answers in place of `dupe_core` and never touches a file.
//! What it decides is a stand-in, good enough for the sample groups only.

use std::{
    io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

use dupe_core::{
    Format, Group, MatchLevel, MediaFile, MediaInfo, ScanReport, SkipReason, Skipped,
    plan::{Picks, Plan, PlannedMove, PlannedRename},
    rules::{DecidedBy, Outcome, Rule, RuleSet},
    scan::ScanOptions,
    session::{GroupPreview, Progress, ScanError, Snapshot, Stage},
    settings::FolderSettings,
    trash::{
        Away, Batch, Entry, EntryState, MoveRequest, NameProblem, PlaceProblem, RenameRequest,
        Renamed, Report, TrashPlace, Trouble, Unlisted,
    },
};
use nsh_core::prelude::*;

use crate::{
    format,
    store::{Engine, FolderProblem, Page, Store, look_at_folder},
};

/// What `DUPE_DEMO` asks for.
pub struct Demo {
    page: String,
    appearance: Option<Appearance>,
    text: Option<f32>,
    no_ffmpeg: bool,
    many: bool,
    unlisted: bool,
}

/// The demo asked for in the environment, if any.
pub fn requested() -> Option<Demo> {
    let asked = std::env::var("DUPE_DEMO").ok()?;
    let mut demo = Demo {
        page: "review".into(),
        appearance: None,
        text: None,
        no_ffmpeg: false,
        many: false,
        unlisted: false,
    };
    for word in asked.split(',').map(str::trim) {
        match word {
            "dark" => demo.appearance = Some(Appearance::Dark),
            "light" => demo.appearance = Some(Appearance::Light),
            "large" => demo.text = Some(1.5),
            "no-ffmpeg" => demo.no_ffmpeg = true,
            "many" => demo.many = true,
            "unlisted" => demo.unlisted = true,
            "" => {}
            size if size.ends_with('%') => {
                demo.text = size
                    .trim_end_matches('%')
                    .parse()
                    .ok()
                    .map(|n: f32| n / 100.0);
            }
            page => demo.page = page.to_owned(),
        }
    }
    Some(demo)
}

impl Demo {
    pub fn engine(&self) -> Arc<dyn Engine> {
        Arc::new(DemoEngine {
            no_ffmpeg: self.no_ffmpeg,
            many: self.many,
            stuck: self.page == "stuck",
            no_folders: self.page == "backup",
            unlisted: self.unlisted,
            ..DemoEngine::new(self.page == "trash")
        })
    }

    /// Opens the page asked for.
    pub fn open(&self, store: Store) {
        if let Some(appearance) = self.appearance {
            set_color_scheme(appearance);
        }
        if self.text.is_some() {
            set_font_scale(self.text);
        }
        match self.page.as_str() {
            "start" => {}
            "scanning" => {
                let progress = Progress::new();
                progress.update(|s| *s = half_way());
                progress.leave_out(skipped());
                store.pose_scan(progress, 110);
            }
            "thousands" => store.show(thousands(5_000)),
            "backup" => store.show(backup()),
            "none" => store.show(ScanReport {
                root: root(),
                scanned: 11_380,
                ..ScanReport::default()
            }),
            "gallery" => {
                store.show(report());
                store.go(Page::Gallery);
            }
            page => {
                store.show(report());
                match page {
                    "crowd" => {
                        store.show(crowd());
                        store.go(Page::Compare(0));
                    }
                    "compare" => store.go(Page::Compare(0)),
                    "trash" => store.go(Page::Trash),
                    "moved" | "stuck" => {
                        spawn(async move {
                            while !store.is_planned() {
                                timer(Duration::from_millis(20)).await;
                            }
                            store.move_files();
                        });
                    }
                    _ => {}
                }
            }
        }
    }
}

const MB: f64 = 1024.0 * 1024.0;

/// Name, width, height, megabytes, folder, days since 1970, metadata intact.
type Row = (&'static str, u32, u32, f64, &'static str, i64, bool);

/// Identical, minutes and seconds of a video, files.
const GROUPS: [(bool, Option<u64>, &[Row]); 8] = [
    (
        false,
        None,
        &[
            (
                "IMG_4410 (1).HEIC",
                4032,
                3024,
                2.9,
                "Camera Roll",
                19952,
                true,
            ),
            ("IMG_4410.jpg", 2048, 1536, 1.1, "Downloads", 19968, false),
            (
                "IMG_4410 - Copy.jpg",
                2048,
                1536,
                1.1,
                "Downloads",
                19969,
                false,
            ),
        ],
    ),
    (
        true,
        None,
        &[
            (
                "DSC_0871.jpg",
                6000,
                4000,
                12.6,
                "Iceland 2023",
                19519,
                true,
            ),
            ("DSC_0871.jpg", 6000, 4000, 12.6, "To print", 19519, true),
        ],
    ),
    (
        true,
        None,
        &[
            (
                "DSC_0192.jpg",
                6000,
                4000,
                14.2,
                "Iceland 2023",
                19522,
                true,
            ),
            (
                "DSC_0192 (1).jpg",
                6000,
                4000,
                14.2,
                "Iceland 2023",
                19540,
                true,
            ),
            (
                "DSC_0192 (2).jpg",
                6000,
                4000,
                14.2,
                "Downloads",
                19681,
                true,
            ),
        ],
    ),
    (
        false,
        None,
        &[
            ("tokyo-night.jpg", 5184, 3456, 4.1, "Shared", 19812, true),
            (
                "tokyo-night (1).jpg",
                5184,
                3456,
                9.8,
                "Downloads",
                19810,
                true,
            ),
        ],
    ),
    (
        false,
        Some(42),
        &[
            (
                "VID_20240817.mp4",
                3840,
                2160,
                312.0,
                "Camera Roll",
                19952,
                true,
            ),
            (
                "VID_20240817_1.mp4",
                1280,
                720,
                24.0,
                "Downloads",
                19953,
                true,
            ),
            ("VID-WA0007.mp4", 848, 480, 6.1, "WhatsApp", 19953, false),
        ],
    ),
    (
        false,
        None,
        &[
            ("dunes_final.png", 3000, 2000, 11.2, "Exports", 19121, true),
            ("dunes_final.webp", 3000, 2000, 0.9, "Exports", 19122, true),
        ],
    ),
    (
        false,
        None,
        &[
            ("IMG_2208.jpg", 4000, 3000, 5.2, "Camera Roll", 19946, true),
            ("IMG_2208.jpg", 4000, 3000, 5.1, "Messages", 19947, false),
        ],
    ),
    (
        true,
        Some(18),
        &[
            ("clip_0031.mov", 1920, 1080, 86.0, "Drone", 19560, true),
            ("clip_0031 (1).mov", 1920, 1080, 86.0, "Drone", 19560, true),
        ],
    ),
];

/// The picture of each group, by how its names start.
const PICTURES: [(&str, &str); 8] = [
    ("IMG_4410", "ridge"),
    ("DSC_0871", "forest"),
    ("DSC_0192", "sea"),
    ("tokyo", "tokyo"),
    ("VID", "drive"),
    ("dunes", "dunes"),
    ("IMG_2208", "stars"),
    ("clip", "waves"),
];

fn root() -> PathBuf {
    std::env::home_dir()
        .unwrap_or_else(|| PathBuf::from(std::path::MAIN_SEPARATOR_STR))
        .join("Pictures")
}

fn report() -> ScanReport {
    let root = root();
    let mut files = Vec::new();
    let mut groups = Vec::new();
    for (identical, seconds, rows) in GROUPS {
        let first = files.len();
        for &(name, width, height, mb, folder, day, intact) in rows {
            let rel = Path::new(folder).join(name);
            let at = day * 86_400_000;
            files.push(MediaFile {
                path: root.join(&rel),
                format: Format::of(&rel).unwrap_or(Format::Jpeg),
                rel,
                size: (mb * MB) as u64,
                modified_ms: Some(at),
                info: MediaInfo {
                    width: Some(width),
                    height: Some(height),
                    duration_ms: seconds.map(|s| s * 1000),
                    taken_ms: intact.then_some(at),
                    has_camera: intact,
                    has_location: intact,
                },
            });
        }
        groups.push(Group {
            level: if identical {
                MatchLevel::Identical
            } else {
                MatchLevel::Resaved
            },
            files: (first..files.len()).collect(),
        });
    }
    ScanReport {
        root,
        files,
        groups,
        scanned: 11_380,
        ..ScanReport::default()
    }
}

/// The sample's groups over and over in other folders, with some similar
/// shots, some groups of many copies, and files the scan left out.
pub fn thousands(groups: usize) -> ScanReport {
    let sample = report();
    let mut many = ScanReport {
        root: sample.root.clone(),
        scanned: groups * 9,
        ..ScanReport::default()
    };
    for at in 0..groups {
        let group = &sample.groups[at % sample.groups.len()];
        let first = many.files.len();
        // One in fifty has the copies of a backup made again and again.
        let times = if at % 50 == 49 { 12 } else { 1 };
        for time in 0..times {
            for file in group.files.iter().map(|f| &sample.files[*f]) {
                let (stem, rest) = file
                    .rel
                    .file_name()
                    .and_then(|n| n.to_str())
                    .map_or(("", ""), |name| {
                        name.split_at(name.find([' ', '.']).unwrap_or(name.len()))
                    });
                let folder = file.folder().join(format!("{}", 2015 + at % 10));
                let folder = match time {
                    0 => folder,
                    n => Path::new("Backups").join(format!("{n:02}")).join(folder),
                };
                let mut file = file.clone();
                file.rel = folder.join(format!("{stem}-{at:04}{rest}"));
                file.path = many.root.join(&file.rel);
                many.files.push(file);
            }
        }
        many.groups.push(Group {
            level: if at % 9 == 8 {
                MatchLevel::Similar
            } else {
                group.level
            },
            files: (first..many.files.len()).collect(),
        });
    }
    let skipped = |name: &str, reason| Skipped {
        path: many.root.join(name).components().collect(),
        reason,
    };
    many.skipped = vec![
        skipped("Downloads/broken.jpg", SkipReason::Unreadable),
        skipped("Camera Roll/IMG_0001.HEIC", SkipReason::CloudOnly),
        skipped("Camera Roll/IMG_0002.HEIC", SkipReason::CloudOnly),
    ];
    many
}

/// The sample, forty photos and videos that the backup of an old computer has
/// again, folders and all, and a folder that would not open.
fn backup() -> ScanReport {
    let mut report = report();
    let album = [
        ("Camera/2023-06 Rome", 3, "DSC_0871", "jpg"),
        ("Camera/2023-07 Ankara", 5, "DSC_0192", "jpg"),
        ("Phone", 15, "IMG_2208", "jpg"),
        ("Videos", 17, "clip_0031", "mov"),
    ];
    for at in 0..40 {
        let (folder, like, name, extension) = album[at % 13 % album.len()];
        let mut file = report.files[like].clone();
        let rel = Path::new(folder).join(format!("{name}-{at:02}.{extension}"));
        let backup = Path::new("Backup 2024/old laptop/My Pictures").join(&rel);
        let first = report.files.len();
        for rel in [backup, rel] {
            file.path = report.root.join(&rel);
            file.rel = rel;
            report.files.push(file.clone());
        }
        report.groups.push(Group {
            level: MatchLevel::Identical,
            files: vec![first, first + 1],
        });
    }
    report.skipped = vec![Skipped {
        path: report.root.join("Backup 2024").join("Locked"),
        reason: SkipReason::UnreadableFolder,
    }];
    report
}

/// `DUPE_DEMO=crowd`: a comparison of thirty copies with long names, one of
/// similar shots, and one of pictures dupe cannot show.
fn crowd() -> ScanReport {
    let sample = report();
    let mut crowd = ScanReport {
        root: sample.root.clone(),
        scanned: sample.scanned,
        ..ScanReport::default()
    };
    let names = [
        "IMG_4410 (1).HEIC",
        "IMG_4410 from the hut above the valley, second morning, edited - Copy (3).jpg",
        "IMG_4410_very_long_name_without_a_single_space_in_it_as_some_apps_write_them.jpg",
        "IMG_4410.jpg",
    ];
    for at in 0..30 {
        let mut file = sample.files[usize::from(at % names.len() != 0)].clone();
        let name = names[at % names.len()];
        file.rel = Path::new(["Camera Roll", "Backups/Old phone/DCIM", "Downloads"][at % 3])
            .join(format!("{at:02}"))
            .join(name);
        file.path = crowd.root.join(&file.rel);
        file.size += at as u64 * 90_000;
        crowd.files.push(file);
    }
    crowd.groups.push(Group {
        level: MatchLevel::Resaved,
        files: (0..30).collect(),
    });
    crowd.files.extend(sample.files[3..5].iter().cloned());
    crowd.groups.push(Group {
        level: MatchLevel::Similar,
        files: vec![30, 31],
    });
    for (name, format) in [
        ("P1000123.RW2", Format::Raw),
        ("P1000123.JPG", Format::Jpeg),
    ] {
        let mut file = sample.files[3].clone();
        file.rel = Path::new("Hikes").join(name);
        file.path = crowd.root.join(&file.rel);
        file.format = format;
        crowd.files.push(file);
    }
    crowd.groups.push(Group {
        level: MatchLevel::Resaved,
        files: vec![32, 33],
    });
    crowd
}

/// The scan of the design's second screen.
fn half_way() -> Snapshot {
    let root = root();
    let group = |rel: &str, copies, level| GroupPreview {
        path: root.join(rel),
        copies,
        level,
    };
    Snapshot {
        stage: Stage::Photos,
        done: 6204,
        total: 11_380,
        share: 0.55,
        current: Some("Camera Roll/2024/08/IMG_4410 (1).HEIC".into()),
        recent: [
            "Exports/dunes_final.png",
            "Camera Roll/IMG_2208.jpg",
            "Drone/clip_0031.mov",
            "Camera Roll/2024/08/IMG_4410 (1).HEIC",
        ]
        .map(|rel| root.join(rel))
        .into(),
        groups: vec![
            group("Iceland 2023/DSC_0192.jpg", 3, MatchLevel::Identical),
            group("Iceland 2023/DSC_0871.jpg", 2, MatchLevel::Identical),
            group("Exports/dunes_final.png", 2, MatchLevel::Resaved),
            group("Camera Roll/IMG_2208.jpg", 2, MatchLevel::Resaved),
            group("Drone/clip_0031.mov", 2, MatchLevel::Identical),
        ],
        skipped: 0,
    }
}

/// The files it could not open.
fn skipped() -> [Skipped; 2] {
    ["Camera Roll/2024/06/IMG_3312.HEIC", "Drone/DJI_0044.mov"].map(|rel| Skipped {
        // With the system's own separators, as a scan has them.
        path: root().join(rel).components().collect(),
        reason: SkipReason::Unreadable,
    })
}

/// A second of a scan that finds nothing, in a folder that may go away meanwhile.
fn no_duplicates(options: &ScanOptions, progress: &Progress) -> Result<ScanReport, ScanError> {
    let total = 214;
    for done in (0..=total).step_by(10) {
        if progress.is_cancelled() {
            return Err(ScanError::Cancelled);
        }
        std::thread::sleep(Duration::from_millis(50));
        progress.update(|s| {
            (s.stage, s.done, s.total) = (Stage::Photos, done, total);
            s.share = done as f32 / total as f32;
        });
    }
    let skipped = if options.root.is_dir() {
        Vec::new()
    } else {
        skipped().into()
    };
    Ok(ScanReport {
        root: options.root.clone(),
        scanned: total,
        skipped,
        ..ScanReport::default()
    })
}

/// A large scan at full speed, a thousand files at each of its steps.
fn many(progress: &Progress) -> Result<ScanReport, ScanError> {
    let end = half_way();
    let total = 100_000;
    let in_folders = |n: usize| {
        format!(
            "Camera Roll/{}/{:02}/IMG_{n:05}.jpg",
            2000 + n / 5000,
            n % 12
        )
    };
    for depth in 0..30 {
        std::thread::sleep(Duration::from_millis(100));
        progress.update(|s| s.current = Some(format!("Camera Roll/{}", 1990 + depth).into()));
        progress.leave_out((0..2000).map(|n| Skipped {
            path: root().join(in_folders(depth * 2000 + n)),
            reason: SkipReason::CloudOnly,
        }));
        if progress.is_cancelled() {
            return Err(ScanError::Cancelled);
        }
    }
    for done in (0..=total).step_by(200) {
        if progress.is_cancelled() {
            return Err(ScanError::Cancelled);
        }
        std::thread::sleep(Duration::from_millis(40));
        progress.update(|s| {
            s.stage = match done {
                0..30_000 => Stage::Identical,
                30_000..80_000 => Stage::Photos,
                _ => Stage::Videos,
            };
            (s.done, s.total) = (done, total);
            s.share = done as f32 / total as f32;
            s.current = Some(in_folders(done).into());
            s.recent = (0..8)
                .map(|n| {
                    let picture = &end.recent[(done / 200 + n) % end.recent.len()];
                    picture.with_file_name(format!("{}{n}{done}.jpg", format::name(picture)))
                })
                .collect();
            s.groups.extend((0..40).map(|n| GroupPreview {
                path: root().join(in_folders(done + n)),
                copies: 2,
                level: MatchLevel::Identical,
            }));
        });
    }
    Ok(report())
}

pub struct DemoEngine {
    settings: Mutex<FolderSettings>,
    batches: Mutex<Vec<Batch>>,
    no_ffmpeg: bool,
    many: bool,
    /// Some files do not move at the first try.
    stuck: bool,
    /// No preferred folder was chosen before.
    no_folders: bool,
    /// Not everything that was moved can be listed.
    unlisted: bool,
    /// The folders that are away and not asked for any more.
    forgotten: Mutex<Vec<PathBuf>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

impl DemoEngine {
    /// `moved`: the sample's files are in the trash folder already.
    pub fn new(moved: bool) -> Self {
        let engine = Self {
            settings: Mutex::default(),
            batches: Mutex::default(),
            no_ffmpeg: false,
            many: false,
            stuck: false,
            no_folders: false,
            unlisted: false,
            forgotten: Mutex::default(),
        };
        if moved {
            let report = report();
            let plan = engine.plan(&report, &RuleSet::default(), &Picks::default());
            let file = |id: usize| &report.files[id];
            let moves: Vec<_> = plan
                .moves
                .iter()
                .map(|m| MoveRequest {
                    path: file(m.file).path.clone(),
                    size: file(m.file).size,
                    modified_ms: None,
                    kept: file(m.kept).path.clone(),
                    kept_size: file(m.kept).size,
                    kept_modified_ms: None,
                })
                .collect();
            let renames: Vec<_> = plan
                .renames
                .iter()
                .map(|r| RenameRequest {
                    path: file(r.file).path.clone(),
                    new_name: r.new_name.clone(),
                })
                .collect();
            let place = TrashPlace::default();
            let _ = engine.record(&report.root, &place, &moves, &renames);
        }
        engine
    }

    fn record(
        &self,
        root: &Path,
        place: &TrashPlace,
        moves: &[MoveRequest],
        renames: &[RenameRequest],
    ) -> Batch {
        let new_path = |path: &Path| {
            let rename = renames.iter().find(|r| r.path == path);
            rename.map_or(path.to_owned(), |r| path.with_file_name(&r.new_name))
        };
        let entries = moves
            .iter()
            .map(|m| Entry {
                original: m.path.clone(),
                trashed: self.destination(
                    root,
                    place,
                    m.path.strip_prefix(root).unwrap_or(&m.path),
                ),
                kept: new_path(&m.kept),
                size: m.size,
                state: EntryState::InTrash,
            })
            .collect();
        let now = nsh_core::time::unix_ms() as i64;
        let mut batches = lock(&self.batches);
        let batch = Batch {
            id: (batches.len() + 1).to_string(),
            when_ms: now,
            root: root.to_owned(),
            place: place.clone(),
            entries,
            renamed: renames
                .iter()
                .map(|r| Renamed {
                    from: r.path.clone(),
                    to: new_path(&r.path),
                })
                .collect(),
        };
        batches.insert(0, batch.clone());
        batch
    }

    fn drop_entries(&self, batch: &str, trashed: &[PathBuf], renamed: bool) {
        let mut batches = lock(&self.batches);
        for b in batches.iter_mut().filter(|b| b.id == batch) {
            b.entries.retain(|e| !trashed.contains(&e.trashed));
            if renamed && b.entries.is_empty() {
                b.renamed.clear();
            }
        }
        batches.retain(|b| !b.entries.is_empty());
    }
}

/// `name` without ` (1)`, ` - Copy` or `_1`.
fn plain(name: &str) -> Option<String> {
    let (stem, extension) = name.rsplit_once('.')?;
    let stem = [" (1)", " (2)", " - Copy", "_1"]
        .iter()
        .find_map(|mark| stem.strip_suffix(mark))?;
    Some(format!("{stem}.{extension}"))
}

fn score(rule: Rule, file: &MediaFile, rules: &RuleSet) -> i64 {
    match rule {
        Rule::Resolution => file.info.pixels().unwrap_or(0) as i64,
        Rule::Format => match file.format {
            Format::Raw => 5,
            Format::Heic => 4,
            Format::Png => 3,
            Format::Jpeg => 2,
            Format::Webp => 1,
            _ => 0,
        },
        Rule::Size => file.size as i64,
        Rule::Metadata => i64::from(file.info.has_camera),
        Rule::CleanName => i64::from(plain(&file.name()).is_none()),
        Rule::PreferredFolder => rules
            .preferred_folders
            .iter()
            .position(|folder| file.rel.starts_with(folder))
            .map_or(i64::MIN, |at| -(at as i64)),
        Rule::Older => -file.modified_ms.unwrap_or(0),
    }
}

fn decide(report: &ScanReport, group: &Group, rules: &RuleSet) -> Outcome {
    if group.level == MatchLevel::Similar {
        return Outcome::Undecided;
    }
    let mut left = group.files.clone();
    for &rule in &rules.order {
        let formats = left.iter().map(|f| report.files[*f].format);
        if rule == Rule::Size && formats.collect::<std::collections::HashSet<_>>().len() > 1 {
            continue;
        }
        let of = |f: usize| score(rule, &report.files[f], rules);
        let Some(best) = left.iter().map(|f| of(*f)).max() else {
            break;
        };
        let least = if rule == Rule::Size {
            best - best * 3 / 100
        } else {
            best
        };
        left.retain(|f| of(*f) >= least);
        if left.len() == 1 {
            return Outcome::Keep {
                files: left,
                by: DecidedBy::Rule(rule),
            };
        }
    }
    Outcome::Undecided
}

impl Engine for DemoEngine {
    fn last_folder(&self) -> Option<PathBuf> {
        Some(root())
    }

    fn settings_of(&self, _: &Path) -> FolderSettings {
        let mut settings = lock(&self.settings).clone();
        if settings.rules.preferred_folders.is_empty() && !self.no_folders {
            settings.rules.preferred_folders = ["Camera Roll", "Iceland 2023", "Drone"]
                .map(PathBuf::from)
                .into();
        }
        settings
    }

    fn remember(&self, _: &Path, settings: &FolderSettings) -> io::Result<()> {
        *lock(&self.settings) = settings.clone();
        Ok(())
    }

    /// The sample folder is always there; any other one is really looked at.
    fn check_folder(&self, folder: &Path) -> Result<(), FolderProblem> {
        if folder == root() {
            Ok(())
        } else {
            look_at_folder(folder)
        }
    }

    fn check_place(&self, folder: &Path, place: &TrashPlace) -> Result<(), PlaceProblem> {
        match place {
            TrashPlace::Folder { path } if folder.starts_with(path) => {
                Err(PlaceProblem::HoldsScanned)
            }
            _ => Ok(()),
        }
    }

    fn has_ffmpeg(&self) -> bool {
        !self.no_ffmpeg
    }

    /// Five seconds of a scan that looks like one. Any folder but the sample
    /// has no duplicates.
    fn scan(&self, options: &ScanOptions, progress: &Progress) -> Result<ScanReport, ScanError> {
        if options.root != root() {
            return no_duplicates(options, progress);
        }
        if self.many {
            return many(progress);
        }
        let end = half_way();
        let steps = 50;
        for step in 1..=steps {
            if progress.is_cancelled() {
                return Err(ScanError::Cancelled);
            }
            std::thread::sleep(Duration::from_millis(100));
            if step == 10 {
                progress.leave_out(skipped());
            }
            progress.update(|s| {
                s.stage = match step {
                    0..5 => Stage::Listing,
                    5..15 => Stage::Identical,
                    15..40 => Stage::Photos,
                    _ => Stage::Videos,
                };
                if step >= 5 {
                    s.total = end.total;
                    s.done = end.total * step / steps;
                    s.share = step as f32 / steps as f32;
                    let current = end.recent.get(step % 4);
                    s.current = current.and_then(|p| Some(p.strip_prefix(root()).ok()?.into()));
                    s.recent = end.recent[..(step / 5).min(4)].to_vec();
                    s.groups = end.groups[..(step / 8).min(5)].to_vec();
                }
            });
        }
        progress.update(|s| s.stage = Stage::Done);
        Ok(report())
    }

    fn plan(&self, report: &ScanReport, rules: &RuleSet, picks: &Picks) -> Plan {
        let mut plan = Plan::default();
        for (id, group) in report.groups.iter().enumerate() {
            let outcome = match picks.get(&id) {
                Some(files) => Outcome::Keep {
                    files: files.clone(),
                    by: DecidedBy::You,
                },
                None => decide(report, group, rules),
            };
            match &outcome {
                Outcome::Keep { files, .. } => {
                    for &file in group.files.iter().filter(|f| !files.contains(f)) {
                        plan.moves.push(PlannedMove {
                            file,
                            kept: files[0],
                        });
                        plan.bytes += report.files[file].size;
                    }
                    if rules.tidy_names {
                        plan.renames.extend(files.iter().filter_map(|&file| {
                            let new_name = plain(&report.files[file].name())?;
                            Some(PlannedRename { file, new_name })
                        }));
                    }
                }
                Outcome::Undecided => plan.undecided += 1,
            }
            plan.outcomes.push(outcome);
        }
        plan
    }

    fn disk_changed(&self) {}

    fn check_name(&self, name: &str) -> Result<(), NameProblem> {
        match name.chars().find(|c| r#"\/:*?"<>|"#.contains(*c)) {
            Some(c) => Err(NameProblem::Character(c)),
            None if name.is_empty() => Err(NameProblem::Empty),
            None if name.ends_with(['.', ' ']) => Err(NameProblem::Ending),
            None => Ok(()),
        }
    }

    fn destination(&self, root: &Path, place: &TrashPlace, rel: &Path) -> PathBuf {
        match place {
            TrashPlace::InScanned { name } => root.join(name).join(rel),
            TrashPlace::NextToFile { name } => {
                let path = root.join(rel);
                let file = path.file_name().unwrap_or_default().to_owned();
                path.with_file_name(name).join(file)
            }
            TrashPlace::Folder { path } => path.join(rel),
        }
    }

    fn trash_folders(&self, _: &Path) -> Vec<PathBuf> {
        Vec::new()
    }

    /// The sample's folders are albums; any other one is really looked at.
    fn hidden_photos(&self, root: &Path, place: &TrashPlace) -> Option<PathBuf> {
        let albums = ["Camera Roll", "Iceland 2023", "Exports", "Drone"];
        match place {
            TrashPlace::InScanned { name } if albums.contains(&&**name) => Some(root.join(name)),
            _ => None,
        }
    }

    fn execute(
        &self,
        root: &Path,
        place: &TrashPlace,
        moves: &[MoveRequest],
        renames: &[RenameRequest],
        on_file: &mut dyn FnMut(usize),
    ) -> io::Result<(Batch, Report)> {
        for done in 1..=moves.len() {
            std::thread::sleep(Duration::from_millis(60));
            on_file(done);
        }
        let mut outcome = Report::default();
        let first = lock(&self.batches).is_empty();
        let mut moves = moves.to_vec();
        if self.stuck && first {
            moves.retain(|m| {
                let why = match m.path.file_name().and_then(|n| n.to_str()) {
                    Some("IMG_4410 - Copy.jpg") => Trouble::InUse,
                    Some("dunes_final.webp") => Trouble::Changed,
                    _ => return true,
                };
                outcome.failed.push((m.path.clone(), why));
                false
            });
        }
        let batch = self.record(root, place, &moves, renames);
        Ok((batch, outcome))
    }

    fn batches(&self) -> Vec<Batch> {
        lock(&self.batches).clone()
    }

    fn unlisted(&self) -> Unlisted {
        if !self.unlisted {
            return Unlisted::default();
        }
        let away = |folder: &str, files| Away {
            folder: root().join(folder),
            files,
        };
        let mut away = vec![away("Old laptop", 214), away("Scans", 1)];
        away.retain(|away| !lock(&self.forgotten).contains(&away.folder));
        Unlisted {
            unreadable: vec![root().join("1735000000000-7.json")],
            away,
        }
    }

    fn last_copies(&self) -> Vec<PathBuf> {
        let batches = lock(&self.batches);
        let entries = batches.iter().flat_map(|b| &b.entries);
        let alone = entries.filter(|e| self.unlisted && e.kept.ends_with("clip_0031.mov"));
        alone.map(|e| e.trashed.clone()).collect()
    }

    fn restore(&self, batch: &str, trashed: &[PathBuf]) -> io::Result<Report> {
        self.drop_entries(batch, trashed, true);
        Ok(Report {
            done: trashed.to_vec(),
            ..Report::default()
        })
    }

    fn forget(&self, batch: &str, trashed: &[PathBuf]) -> io::Result<()> {
        self.drop_entries(batch, trashed, false);
        Ok(())
    }

    fn forget_away(&self, folder: &Path) -> io::Result<()> {
        lock(&self.forgotten).push(folder.to_owned());
        Ok(())
    }

    fn preview(&self, path: &Path, max_side: u32) -> Option<PathBuf> {
        let has_left = lock(&self.batches).iter().any(|b| {
            b.renamed.iter().any(|r| r.from == path) || b.entries.iter().any(|e| e.original == path)
        });
        if has_left {
            return None;
        }
        let name = path.file_name()?.to_str()?;
        let (_, picture) = PICTURES.iter().find(|(start, _)| name.starts_with(start))?;
        let picture = match (*picture, max_side) {
            ("ridge", 1000..) if name.contains("(1)") => "ridge-full",
            ("ridge", 1000..) => "ridge-half",
            (picture, _) => picture,
        };
        let here = env!("CARGO_MANIFEST_DIR");
        // Built on Linux for Windows, and run in Wine: its drive Z is Linux.
        let drive = if cfg!(windows) && here.starts_with('/') {
            "Z:"
        } else {
            ""
        };
        Some(PathBuf::from(format!(
            "{drive}{here}/assets/demo/{picture}.jpg"
        )))
    }
}
