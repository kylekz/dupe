//! A whole clean-up over real pictures: scan, plan, move, scan again, restore.
//!
//! Written from the doc comments alone. "Question" marks a place where the
//! contract can be read in more than one way; the test takes the safest reading.

use std::{
    collections::{BTreeMap, HashSet},
    fs,
    io::Cursor,
    path::{Path, PathBuf},
    sync::{
        OnceLock,
        atomic::{AtomicBool, Ordering},
    },
};

use dupe_core::{
    MatchLevel, MediaKind, ScanReport,
    plan::{Picks, Plan, build_plan},
    rules::RuleSet,
    scan::ScanOptions,
    session::{Progress, ScanError, Stage, run_scan},
    trash::{Batch, Journal, MoveRequest, RenameRequest, Report, TrashPlace, Trouble},
    video::Ffmpeg,
};
use image::{DynamicImage, ImageFormat, Rgb, RgbImage, codecs::jpeg::JpegEncoder};
use tempfile::TempDir;

// ---------------------------------------------------------------- made-up photos

/// A little disc in front of a scene: where it is, from 0 to 1.
type Subject = Option<(f32, f32)>;

/// A picture that depends only on `seed`, drawn at any size: soft light, and a
/// dozen discs about as sharp as things in a photo are.
fn scene(seed: u32, width: u32, height: u32, shift: f32, subject: Subject) -> RgbImage {
    let number = |index: u32| {
        let mixed = (seed * 7919 + index * 104_729 + 1).wrapping_mul(2_654_435_761);
        (mixed >> 8) as f32 / (1 << 24) as f32
    };
    let mut discs: Vec<_> = (0..12)
        .map(|n| {
            let at = 20 + n * 6;
            (
                (number(at), number(at + 1), 0.04 + 0.12 * number(at + 2)),
                [3, 4, 5].map(|c| 0.1 + 0.8 * number(at + c)),
            )
        })
        .collect();
    discs.extend(subject.map(|(x, y)| ((x, y, 0.03), [0.95, 0.9, 0.85])));
    let waves = [0, 1, 2].map(|c| [0, 1, 2].map(|n| number(c * 3 + n)));
    let aspect = height as f32 / width as f32;
    RgbImage::from_fn(width, height, |x, y| {
        let u = (x as f32 + 0.5) / width as f32 + shift;
        let v = (y as f32 + 0.5) / height as f32;
        let mut color = waves.map(|[a, b, phase]| {
            0.5 + 0.3 * ((u * (1.0 + 5.0 * a) + v * (1.0 + 5.0 * b) + phase) * 6.0).sin()
        });
        for ((cx, cy, radius), fill) in &discs {
            let distance = (u - cx).hypot((v - cy) * aspect);
            let cover = ((radius - distance) / 0.006 + 0.5).clamp(0.0, 1.0);
            for (value, fill) in color.iter_mut().zip(fill) {
                *value += (fill - *value) * cover;
            }
        }
        Rgb(color.map(|value| (value * 255.0) as u8))
    })
}

fn picture(seed: u32, width: u32, height: u32) -> RgbImage {
    scene(seed, width, height, 0.0, None)
}

fn jpeg(picture: &RgbImage, quality: u8) -> Vec<u8> {
    let mut bytes = Vec::new();
    JpegEncoder::new_with_quality(&mut bytes, quality)
        .encode_image(picture)
        .expect("a picture can be written as JPEG");
    bytes
}

fn encoded(picture: RgbImage, format: ImageFormat) -> Vec<u8> {
    let mut bytes = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(picture)
        .write_to(&mut bytes, format)
        .expect("a picture can be encoded");
    bytes.into_inner()
}

/// `jpeg` with the time it was taken, as a camera writes it.
fn taken_at(jpeg: &[u8], time: &str) -> Vec<u8> {
    assert_eq!(time.len(), 19, "like 2024:05:01 12:00:00");
    let mut tiff = b"II*\0\x08\0\0\0".to_vec();
    let mut directory = |tag: u16, kind: u16, count: u32, value: u32| {
        tiff.extend(1u16.to_le_bytes());
        tiff.extend(tag.to_le_bytes());
        tiff.extend(kind.to_le_bytes());
        tiff.extend(count.to_le_bytes());
        tiff.extend(value.to_le_bytes());
        tiff.extend(0u32.to_le_bytes());
    };
    // At 8 the pointer to the EXIF directory at 26, whose one text is at 44.
    directory(0x8769, 4, 1, 26);
    directory(0x9003, 2, 20, 44);
    tiff.extend(time.as_bytes());
    tiff.push(0);
    let mut bytes = jpeg[..2].to_vec();
    bytes.extend([0xff, 0xe1]);
    bytes.extend(
        u16::try_from(tiff.len() + 8)
            .expect("it is short")
            .to_be_bytes(),
    );
    bytes.extend(b"Exif\0\0");
    bytes.extend(tiff);
    bytes.extend(&jpeg[2..]);
    bytes
}

/// The folder most tests clean up. Made once: encoding is slow without optimising.
fn holiday() -> &'static BTreeMap<&'static str, Vec<u8>> {
    static FILES: OnceLock<BTreeMap<&'static str, Vec<u8>>> = OnceLock::new();
    FILES.get_or_init(|| {
        let first = encoded(picture(1, 480, 360), ImageFormat::Png);
        let beach = jpeg(&picture(2, 320, 240), 80);
        let (one, other) = (
            jpeg(&picture(3, 320, 240), 85),
            jpeg(&picture(4, 320, 240), 85),
        );
        BTreeMap::from([
            ("IMG_0001.png", first.clone()),
            ("IMG_0001 (1).png", first),
            ("phone/IMG_0001.jpg", jpeg(&picture(1, 240, 180), 75)),
            ("2023/beach.jpg", beach.clone()),
            ("2023/beach - Copy.jpg", beach),
            ("2023/beach (1).jpg", jpeg(&picture(2, 640, 480), 92)),
            // Two pictures with one name, each copied.
            ("b/pic.jpg", one.clone()),
            ("b/pic (1).jpg", one),
            ("c/pic.jpg", other.clone()),
            ("c/pic (1).jpg", other),
            // No copies of anything.
            ("alone.jpg", jpeg(&picture(5, 320, 240), 85)),
            (
                "2023/alone.webp",
                encoded(picture(6, 320, 240), ImageFormat::WebP),
            ),
            ("notes.txt", b"not a picture".to_vec()),
            ("notes (1).txt", b"not a picture".to_vec()),
        ])
    })
}

const HOLIDAY_PICTURES: usize = 12;

// ----------------------------------------------------------------- the whole way

struct World {
    root: PathBuf,
    journal: Journal,
    temp: TempDir,
}

/// Every file under `dir` by relative path, with `/` between folders.
fn tree(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut found = BTreeMap::new();
    let mut folders = vec![dir.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(&folder).expect("a folder of the test can be read") {
            let entry = entry.expect("its entries can be read");
            if entry.file_type().expect("an entry has a type").is_dir() {
                folders.push(entry.path());
                continue;
            }
            let path = entry.path();
            let rel = path.strip_prefix(dir).expect("it is inside");
            let rel = rel.to_string_lossy().replace('\\', "/");
            found.insert(
                rel,
                fs::read(&path).expect("a file of the test can be read"),
            );
        }
    }
    found
}

#[track_caller]
fn assert_same(before: &BTreeMap<String, Vec<u8>>, after: &BTreeMap<String, Vec<u8>>) {
    let names = |of: &BTreeMap<String, Vec<u8>>| of.keys().cloned().collect::<Vec<_>>();
    assert_eq!(
        names(before),
        names(after),
        "the names are not as they were"
    );
    for (name, bytes) in before {
        assert!(after[name] == *bytes, "{name} holds something else");
    }
}

/// Every content that was there is still there, as often as it was.
#[track_caller]
fn assert_nothing_lost(before: &BTreeMap<String, Vec<u8>>, dir: &Path) {
    let hashes = |files: &BTreeMap<String, Vec<u8>>| {
        let mut all: Vec<_> = files.values().map(|bytes| blake3::hash(bytes)).collect();
        all.sort_unstable_by_key(|hash| *hash.as_bytes());
        all
    };
    assert_eq!(hashes(before), hashes(&tree(dir)), "LOST a file");
}

impl World {
    fn new<N: AsRef<str>>(files: impl IntoIterator<Item = (N, Vec<u8>)>) -> Self {
        let temp = tempfile::tempdir().expect("a temporary folder can be made");
        let root = temp.path().join("all").join("Pictures");
        fs::create_dir_all(&root).expect("the scanned folder can be made");
        let journal =
            Journal::open(temp.path().join("journal")).expect("the journal can be opened");
        let world = Self {
            root,
            journal,
            temp,
        };
        for (rel, bytes) in files {
            world.put(rel.as_ref(), &bytes);
        }
        world
    }

    fn holiday() -> Self {
        Self::new(holiday().iter().map(|(name, bytes)| (*name, bytes.clone())))
    }

    fn put(&self, rel: &str, bytes: &[u8]) {
        let path = self.root.join(rel);
        assert!(!path.exists(), "the test would overwrite {rel}");
        fs::create_dir_all(path.parent().expect("it has a folder")).expect("folders can be made");
        fs::write(path, bytes).expect("the test can write a file");
    }

    /// Holds the scanned folder and any trash folder beside it.
    fn all(&self) -> PathBuf {
        self.temp.path().join("all")
    }

    fn options(&self, level: MatchLevel) -> ScanOptions {
        ScanOptions {
            root: self.root.clone(),
            level,
            photos: true,
            videos: true,
            subfolders: true,
            skip_live_clips: true,
            exclude: self.journal.trash_folders(&self.root),
            exclude_names: Vec::new(),
        }
    }

    #[track_caller]
    fn scan(&self, level: MatchLevel) -> ScanReport {
        scan(&self.options(level))
    }

    fn plan(&self, report: &ScanReport) -> Plan {
        build_plan(report, &RuleSet::default(), &Picks::new(), &|path| {
            path.exists()
        })
    }

    #[track_caller]
    fn clean(&self, report: &ScanReport, plan: &Plan, place: &TrashPlace) -> (Batch, Report) {
        let moves: Vec<_> = plan
            .moves
            .iter()
            .map(|planned| {
                let file = &report.files[planned.file];
                let kept = &report.files[planned.kept];
                MoveRequest {
                    path: file.path.clone(),
                    size: file.size,
                    modified_ms: file.modified_ms,
                    kept: kept.path.clone(),
                    kept_size: kept.size,
                    kept_modified_ms: kept.modified_ms,
                }
            })
            .collect();
        let renames: Vec<_> = plan
            .renames
            .iter()
            .map(|planned| RenameRequest {
                path: report.files[planned.file].path.clone(),
                new_name: planned.new_name.clone(),
            })
            .collect();
        self.journal
            .execute(&report.root, place, &moves, &renames, &mut |_| {})
            .expect("the journal can be written")
    }

    #[track_caller]
    fn restore_everything(&self) {
        for batch in self.journal.batches() {
            let paths: Vec<_> = batch.entries.iter().map(|e| e.trashed.clone()).collect();
            let report = self
                .journal
                .restore(&batch.id, &paths)
                .expect("the journal can be written");
            assert_eq!(report.failed, []);
        }
        assert_eq!(self.journal.batches(), []);
    }
}

/// Runs a scan and checks what must hold for any report.
#[track_caller]
fn scan(options: &ScanOptions) -> ScanReport {
    let progress = Progress::new();
    let report = run_scan(options, &progress).expect("the folder can be scanned");
    assert_eq!(report.root, options.root);
    let last = progress.snapshot();
    assert_eq!(last.stage, Stage::Done);
    assert!(last.done <= last.total, "{} of {}", last.done, last.total);
    let mut seen = HashSet::new();
    for group in &report.groups {
        assert!(group.files.len() >= 2);
        assert!(group.level <= options.level);
        let kinds: HashSet<_> = group
            .files
            .iter()
            .map(|id| report.files[*id].kind())
            .collect();
        assert_eq!(kinds.len(), 1, "photos and videos in one group");
        let rels: Vec<_> = group
            .files
            .iter()
            .map(|id| &report.files[*id].rel)
            .collect();
        assert!(rels.is_sorted(), "{rels:?}");
        for id in &group.files {
            assert!(
                seen.insert(*id),
                "{:?} is in two groups",
                report.files[*id].rel
            );
        }
    }
    assert_eq!(seen.len(), report.files.len(), "a file is in no group");
    for file in &report.files {
        assert_eq!(file.path, options.root.join(&file.rel));
        assert_eq!(
            file.size,
            fs::metadata(&file.path).expect("it is there").len()
        );
        assert!(
            !options
                .exclude
                .iter()
                .any(|folder| file.path.starts_with(folder))
        );
    }
    report
}

/// The groups as sorted lists of names.
fn groups(report: &ScanReport) -> Vec<(MatchLevel, Vec<String>)> {
    let mut all: Vec<_> = report
        .groups
        .iter()
        .map(|group| {
            let mut names: Vec<_> = group
                .files
                .iter()
                .map(|id| report.files[*id].rel.to_string_lossy().replace('\\', "/"))
                .collect();
            names.sort();
            (group.level, names)
        })
        .collect();
    all.sort_by(|a, b| a.1.cmp(&b.1));
    all
}

fn names(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_string()).collect()
}

fn places(world: &World) -> [TrashPlace; 4] {
    [
        TrashPlace::default(),
        TrashPlace::NextToFile {
            name: "!trash".into(),
        },
        TrashPlace::Folder {
            path: world.all().join("Dupe trash"),
        },
        TrashPlace::Folder {
            path: world.root.join("Dupes").join("here"),
        },
    ]
}

#[test]
fn a_scan_finds_the_copies_and_touches_nothing() {
    let world = World::holiday();
    let before = tree(&world.root);
    let times = |world: &World| -> Vec<_> {
        before
            .keys()
            .map(|rel| {
                fs::metadata(world.root.join(rel))
                    .and_then(|m| m.modified())
                    .ok()
            })
            .collect()
    };
    let times_before = times(&world);

    let report = world.scan(MatchLevel::Resaved);
    assert_eq!(report.scanned, HOLIDAY_PICTURES);
    assert_eq!(report.skipped, []);
    use MatchLevel::{Identical, Resaved};
    assert_eq!(
        groups(&report),
        [
            (
                Resaved,
                names(&[
                    "2023/beach (1).jpg",
                    "2023/beach - Copy.jpg",
                    "2023/beach.jpg"
                ])
            ),
            (
                Resaved,
                names(&["IMG_0001 (1).png", "IMG_0001.png", "phone/IMG_0001.jpg"])
            ),
            (Identical, names(&["b/pic (1).jpg", "b/pic.jpg"])),
            (Identical, names(&["c/pic (1).jpg", "c/pic.jpg"])),
        ]
    );
    let beach = report
        .files
        .iter()
        .find(|file| file.name() == "beach (1).jpg")
        .expect("it is in a group");
    assert_eq!(
        (beach.info.width, beach.info.height),
        (Some(640), Some(480))
    );
    assert_eq!(beach.kind(), MediaKind::Photo);

    let report = world.scan(MatchLevel::Identical);
    assert_eq!(report.scanned, HOLIDAY_PICTURES);
    assert_eq!(
        groups(&report),
        [
            (
                Identical,
                names(&["2023/beach - Copy.jpg", "2023/beach.jpg"])
            ),
            (Identical, names(&["IMG_0001 (1).png", "IMG_0001.png"])),
            (Identical, names(&["b/pic (1).jpg", "b/pic.jpg"])),
            (Identical, names(&["c/pic (1).jpg", "c/pic.jpg"])),
        ]
    );
    assert_same(&before, &tree(&world.root));
    assert_eq!(times_before, times(&world), "a scan changed a write time");
}

#[test]
fn there_and_back_with_a_trash_folder_in_the_scanned_one() {
    clean_up_scan_again_and_restore(0);
}

#[test]
fn there_and_back_with_a_trash_folder_beside_each_file() {
    clean_up_scan_again_and_restore(1);
}

#[test]
fn there_and_back_with_a_trash_folder_elsewhere() {
    clean_up_scan_again_and_restore(2);
}

#[test]
fn there_and_back_with_a_trash_folder_chosen_inside_the_scanned_one() {
    clean_up_scan_again_and_restore(3);
}

fn clean_up_scan_again_and_restore(place: usize) {
    let world = World::holiday();
    let place = places(&world)[place].clone();
    let before = tree(&world.all());
    let report = world.scan(MatchLevel::Resaved);
    let plan = world.plan(&report);
    assert_eq!((plan.moves.len(), plan.undecided), (6, 0), "{plan:?}");

    let (_, done) = world.clean(&report, &plan, &place);
    assert_eq!(done.failed, [], "{place:?}");
    assert_nothing_lost(&before, &world.all());
    // The larger beach has the plain name now.
    let holiday = holiday();
    let kept = [
        ("IMG_0001.png", "IMG_0001.png"),
        ("2023/beach.jpg", "2023/beach (1).jpg"),
        ("b/pic.jpg", "b/pic.jpg"),
        ("c/pic.jpg", "c/pic.jpg"),
        ("alone.jpg", "alone.jpg"),
        ("2023/alone.webp", "2023/alone.webp"),
        ("notes.txt", "notes.txt"),
        ("notes (1).txt", "notes (1).txt"),
    ];
    let mut left = tree(&world.root);
    left.retain(|name, _| !name.contains("!trash/") && !name.starts_with("Dupes/"));
    assert_same(
        &kept
            .iter()
            .map(|(now, was)| ((*now).to_string(), holiday[was].clone()))
            .collect(),
        &left,
    );

    // The trash folder may be inside the scanned one; it is not scanned again.
    let again = world.scan(MatchLevel::Resaved);
    assert_eq!(groups(&again), [], "{place:?}");
    assert_eq!(again.scanned, 6, "{place:?}");

    world.restore_everything();
    assert_same(&before, &tree(&world.all()));
    let again = world.scan(MatchLevel::Resaved);
    assert_eq!(groups(&again), groups(&report), "{place:?}");
}

/// The trash name changed between two clean-ups. A scan that entered the old one
/// would find each kept file's copy there, and could trash the kept file.
#[test]
fn old_trash_folders_are_not_scanned_after_the_name_changed() {
    let world = World::holiday();
    let before = tree(&world.root);
    let report = world.scan(MatchLevel::Identical);
    let plan = world.plan(&report);
    let next_to = |name: &str| TrashPlace::NextToFile { name: name.into() };
    world.clean(&report, &plan, &next_to("old"));

    let report = world.scan(MatchLevel::Resaved);
    let plan = world.plan(&report);
    assert_eq!(plan.moves.len(), 2, "{:?}", groups(&report));
    world.clean(&report, &plan, &next_to("new"));

    assert_eq!(groups(&world.scan(MatchLevel::Resaved)), []);
    // Also when only one of the folders is scanned.
    let inner = world.root.join("2023");
    let options = ScanOptions {
        root: inner.clone(),
        exclude: world.journal.trash_folders(&inner),
        ..world.options(MatchLevel::Resaved)
    };
    assert_eq!(groups(&scan(&options)), []);

    assert_nothing_lost(&before, &world.root);
    world.restore_everything();
    assert_same(&before, &tree(&world.root));
}

#[test]
fn excluded_folders_are_not_entered_and_others_are() {
    let world = World::holiday();
    let alone = &holiday()["alone.jpg"];
    world.put("!trash/alone.jpg", alone);
    world.put("2023/!trash/alone.jpg", alone);
    world.put("2023/!trash/deep/alone.jpg", alone);
    let plain = world.options(MatchLevel::Identical);
    let of_alone = |report: &ScanReport| {
        report
            .files
            .iter()
            .filter(|file| file.name() == "alone.jpg")
            .count()
    };
    // Nothing says that these are trash folders, so they are folders.
    let report = scan(&plain);
    assert_eq!(
        (report.scanned, of_alone(&report)),
        (HOLIDAY_PICTURES + 3, 4)
    );

    let by_path = ScanOptions {
        exclude: vec![world.root.join("!trash")],
        ..plain.clone()
    };
    let report = scan(&by_path);
    assert_eq!(
        (report.scanned, of_alone(&report)),
        (HOLIDAY_PICTURES + 2, 3)
    );

    let by_name = ScanOptions {
        exclude_names: vec!["!trash".into()],
        ..plain.clone()
    };
    let report = scan(&by_name);
    assert_eq!((report.scanned, of_alone(&report)), (HOLIDAY_PICTURES, 0));

    #[cfg(windows)]
    {
        let upper = world.root.join("!trash").to_string_lossy().to_uppercase();
        let other_case = ScanOptions {
            exclude: vec![upper.into()],
            ..plain.clone()
        };
        assert_eq!(scan(&other_case).scanned, HOLIDAY_PICTURES + 2);
        let other_case = ScanOptions {
            exclude_names: vec!["!TRASH".into()],
            ..plain
        };
        assert_eq!(scan(&other_case).scanned, HOLIDAY_PICTURES);
    }
}

#[test]
fn a_scan_keeps_to_what_was_asked() {
    let world = World::holiday();
    world.put("clip.mp4", b"not really a video");
    world.put("clip (1).mp4", b"not really a video");
    let all = world.options(MatchLevel::Identical);
    let videos = scan(&ScanOptions {
        photos: false,
        ..all.clone()
    });
    assert_eq!(videos.scanned, 2);
    assert!(
        videos
            .files
            .iter()
            .all(|file| file.kind() == MediaKind::Video)
    );
    let photos = scan(&ScanOptions {
        videos: false,
        ..all.clone()
    });
    assert_eq!(photos.scanned, HOLIDAY_PICTURES);
    let top = scan(&ScanOptions {
        subfolders: false,
        ..all.clone()
    });
    assert_eq!(top.scanned, 5);
    // Every byte matches, whatever the bytes are.
    assert_eq!(scan(&all).groups.len(), 5);
}

#[test]
fn damaged_files_do_not_stop_a_scan_or_get_mixed_up() {
    let whole = &holiday()["alone.jpg"];
    let world = World::new([
        ("whole.jpg", whole.clone()),
        ("cut.jpg", whole[..whole.len() / 3].to_vec()),
        ("noise.jpg", b"this is not a JPEG".to_vec()),
        ("other noise.jpg", b"neither is this one".to_vec()),
        ("header only.png", b"\x89PNG\r\n\x1a\n".to_vec()),
        ("other header only.png", b"\x89PNG\r\n\x1a\n\0".to_vec()),
        ("empty.jpg", Vec::new()),
        ("empty.mp4", Vec::new()),
        ("noise.mp4", b"this is not a video".to_vec()),
        ("other noise.mp4", b"this is not a video either".to_vec()),
        ("wrong name.png", whole.clone()),
        ("a RAW.cr2", b"II*\0 a raw file dupe cannot decode".to_vec()),
        ("b RAW.cr2", b"II*\0 another raw file, and longer".to_vec()),
    ]);
    let before = tree(&world.root);
    let report = world.scan(MatchLevel::Resaved);
    let mut found = groups(&report);
    // Question: whether a photo cut short is a re-save of the whole one. If it is
    // called one, a whole one must stay.
    for (_, names) in &mut found {
        names.retain(|name| name != "cut.jpg");
    }
    let level = groups(&report)[0].0;
    assert_eq!(found, [(level, names(&["whole.jpg", "wrong name.png"]))]);
    let plan = world.plan(&report);
    world.clean(&report, &plan, &TrashPlace::default());
    assert_nothing_lost(&before, &world.root);
    let left = tree(&world.root);
    assert!(
        left.iter()
            .any(|(name, bytes)| bytes == whole && !name.starts_with("!trash/")),
        "only the damaged photo stayed"
    );
}

#[test]
fn a_file_edited_after_the_scan_stays() {
    let world = World::holiday();
    let report = world.scan(MatchLevel::Resaved);
    let plan = world.plan(&report);
    let edited = world.root.join("2023/beach.jpg");
    let deleted = world.root.join("b/pic.jpg");
    fs::write(&edited, b"edited in another program").expect("the test can write a file");
    fs::remove_file(&deleted).expect("the test can delete a file");
    let before = tree(&world.root);

    let (batch, done) = world.clean(&report, &plan, &TrashPlace::default());
    assert_nothing_lost(&before, &world.root);
    assert!(
        done.failed.contains(&(edited.clone(), Trouble::Changed)),
        "{done:?}"
    );
    let last_copy = world.root.join("b/pic (1).jpg");
    assert!(
        done.failed.contains(&(last_copy, Trouble::KeptMissing)),
        "{done:?}"
    );
    // So the larger beach cannot have the plain name.
    assert_eq!(batch.renamed, []);
    assert_eq!(
        fs::read(edited).ok(),
        Some(b"edited in another program".to_vec())
    );
    world.restore_everything();
    assert_same(&before, &tree(&world.root));
}

// ---------------------------------------------------- pictures that are no copies

/// Scans these at `Resaved` and at `Similar`: the rules must move nothing.
#[track_caller]
fn assert_all_stay(files: Vec<(&str, Vec<u8>)>) {
    let world = World::new(files);
    let found = groups(&world.scan(MatchLevel::Resaved));
    assert_eq!(found, [], "called copies without a person looking");
    let similar = world.scan(MatchLevel::Similar);
    let plan = world.plan(&similar);
    assert_eq!(plan.moves, [], "{:?}", groups(&similar));
}

#[test]
fn different_pictures_stay() {
    let mut files: Vec<_> = (10..22)
        .map(|seed| jpeg(&picture(seed, 320, 240), 85))
        .collect();
    let flat = |level: u8| {
        encoded(
            RgbImage::from_pixel(200, 150, Rgb([level; 3])),
            ImageFormat::Png,
        )
    };
    files.extend([0, 60, 130, 255].map(flat));
    let named: Vec<_> = files
        .into_iter()
        .enumerate()
        .map(|(n, bytes)| (format!("{n}.jpg"), bytes))
        .collect();
    let named = named
        .iter()
        .map(|(name, bytes)| (name.as_str(), bytes.clone()));
    assert_all_stay(named.collect());
}

/// Two shots by hand, a moment apart: everything moved a little.
#[test]
fn a_burst_stays() {
    assert_all_stay(vec![
        ("1.jpg", jpeg(&scene(7, 640, 480, 0.0, None), 90)),
        ("2.jpg", jpeg(&scene(7, 640, 480, 0.005, None), 90)),
        ("3.jpg", jpeg(&scene(7, 640, 480, 0.02, None), 90)),
    ]);
}

/// Two shots from a tripod: only a small thing in front moved.
///
/// Question: how small a difference must be seen is not said. This one is a
/// disc of 6 % of the width.
#[test]
fn a_burst_from_a_tripod_stays() {
    let shot = |at| jpeg(&scene(8, 640, 480, 0.0, Some(at)), 90);
    assert_all_stay(vec![
        ("1.jpg", shot((0.30, 0.55))),
        ("2.jpg", shot((0.42, 0.50))),
    ]);
}

#[test]
fn two_shots_with_their_own_times_stay() {
    let shot = |quality, time| taken_at(&jpeg(&picture(9, 480, 360), quality), time);
    assert_all_stay(vec![
        ("1.jpg", shot(90, "2024:05:01 12:00:00")),
        ("2.jpg", shot(85, "2024:05:01 12:00:01")),
    ]);
    // The same with one time is a re-save, so the times are what kept them.
    let world = World::new([
        ("1.jpg", shot(90, "2024:05:01 12:00:00")),
        ("2.jpg", shot(70, "2024:05:01 12:00:00")),
    ]);
    let report = world.scan(MatchLevel::Resaved);
    assert_eq!(
        groups(&report),
        [(MatchLevel::Resaved, names(&["1.jpg", "2.jpg"]))]
    );
    assert!(report.files.iter().all(|file| file.info.taken_ms.is_some()));
}

/// Question: `Fingerprint` holds brightness only, so a photo and its
/// black-and-white version look the same to it. That is an edit, not "another
/// size, format or quality", and one of the two would go to the trash.
#[test]
fn a_black_and_white_version_stays() {
    let color = picture(1, 480, 360);
    let gray = DynamicImage::ImageRgb8(color.clone()).to_luma8();
    let gray = DynamicImage::ImageLuma8(gray).to_rgb8();
    assert_all_stay(vec![
        ("color.jpg", jpeg(&color, 90)),
        ("gray.jpg", jpeg(&gray, 90)),
    ]);
}

/// Scanned pages and screenshots: nearly all white, with other words.
#[test]
fn two_pages_of_text_stay() {
    let page = |seed: u32| {
        let mut page = RgbImage::from_pixel(496, 702, Rgb([250; 3]));
        let mut dice = seed;
        for line in 0..36 {
            let mut x = 40;
            while x < 440 {
                dice = dice.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let word = 10 + (dice >> 16) % 40;
                for (x, y) in (x..(x + word).min(450)).flat_map(|x| (0..7).map(move |y| (x, y))) {
                    if (x * 7 + y * 3) % 5 < 3 {
                        page.put_pixel(x, 40 + line * 17 + y, Rgb([30; 3]));
                    }
                }
                x += word + 6;
            }
        }
        encoded(page, ImageFormat::Png)
    };
    assert_all_stay(vec![
        ("page 1.png", page(1)),
        ("page 2.png", page(2)),
        ("page 3.png", page(3)),
    ]);
}

// ------------------------------------------------------------------------- links

/// A link to a photo is not a copy of it: moving the photo would leave nothing.
#[cfg(unix)]
#[test]
fn links_are_not_copies() {
    use std::os::unix::fs::symlink;
    let world = World::holiday();
    let link = |to: &str, at: &str| {
        symlink(world.root.join(to), world.root.join(at)).expect("the test can make a link");
    };
    link("alone.jpg", "link to alone.jpg");
    link("2023", "2023 again");
    link("", "2023/round");
    link("nowhere.jpg", "dangling.jpg");
    let report = world.scan(MatchLevel::Resaved);
    assert_eq!(report.scanned, HOLIDAY_PICTURES);
    assert_eq!(report.groups.len(), 4);
}

/// Nor is a second name of one file: moving it away would free nothing.
#[test]
fn hard_links_are_not_copies() {
    let world = World::holiday();
    let link = |to: &str, at: &str| {
        fs::hard_link(world.root.join(to), world.root.join(at)).expect("the drive has links");
    };
    link("alone.jpg", "alone too.jpg");
    link("2023/beach.jpg", "2023/zz.jpg");
    let report = world.scan(MatchLevel::Resaved);
    assert_eq!(report.scanned, HOLIDAY_PICTURES);
    assert_eq!(report.groups.len(), 4);
    let plan = world.plan(&report);
    let (_, moved) = world.clean(&report, &plan, &TrashPlace::default());
    assert_eq!(moved.failed, []);
}

// ------------------------------------------------------------- stopping and errors

#[test]
fn a_cancelled_scan_stops_and_a_missing_folder_is_an_error() {
    let world = World::holiday();
    let progress = Progress::new();
    progress.cancel();
    let result = run_scan(&world.options(MatchLevel::Resaved), &progress);
    assert!(matches!(result, Err(ScanError::Cancelled)), "{result:?}");

    let missing = ScanOptions {
        root: world.root.join("nowhere"),
        ..world.options(MatchLevel::Resaved)
    };
    let result = run_scan(&missing, &Progress::new());
    assert!(matches!(result, Err(ScanError::Root(_))), "{result:?}");
}

#[test]
fn an_empty_folder_has_no_copies() {
    let world = World::new(Vec::<(&str, Vec<u8>)>::new());
    let report = world.scan(MatchLevel::Similar);
    assert_eq!((report.scanned, report.groups.len()), (0, 0));
    assert_eq!(world.plan(&report), Plan::default());
}

/// Tells a watching thread to stop, also when the test fails before it is done:
/// otherwise the scope would wait for that thread for ever.
struct StopWhenDropped<'a>(&'a AtomicBool);

impl Drop for StopWhenDropped<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

#[test]
fn progress_only_goes_forward() {
    let world = World::holiday();
    let progress = Progress::new();
    let done = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let watcher = scope.spawn(|| {
            let mut last = progress.snapshot();
            while !done.load(Ordering::Relaxed) {
                let now = progress.snapshot();
                assert!(now.done >= last.done, "{} after {}", now.done, last.done);
                assert!(now.share >= last.share && now.share <= 1.0);
                assert!(
                    now.stage >= last.stage,
                    "{:?} after {:?}",
                    now.stage,
                    last.stage
                );
                assert!(now.total == 0 || now.done <= now.total);
                last = now;
                std::thread::yield_now();
            }
        });
        let stop = StopWhenDropped(&done);
        let report = run_scan(&world.options(MatchLevel::Resaved), &progress);
        drop(stop);
        assert!(report.is_ok());
        watcher.join().expect("progress only goes forward");
    });
    assert_eq!(progress.snapshot().stage, Stage::Done);
}

// ------------------------------------------------------------------------ videos

/// "Keep the higher resolution video", and give it the clean name.
#[test]
fn the_larger_video_stays() {
    let Some(ffmpeg) = Ffmpeg::find() else {
        eprintln!("not checked: ffmpeg is not installed");
        return;
    };
    let world = World::new(Vec::<(&str, Vec<u8>)>::new());
    let make = |input: &[&str], rel: &str, quality: &str| {
        let path = world.root.join(rel);
        fs::create_dir_all(path.parent().expect("it has a folder")).expect("folders can be made");
        let made = std::process::Command::new(&ffmpeg.ffmpeg)
            .args(["-nostdin", "-v", "error"])
            .args(input)
            .args([
                "-an", "-c:v", "mpeg4", "-pix_fmt", "yuv420p", "-q:v", quality,
            ])
            .arg(&path)
            .status()
            .expect("ffmpeg runs");
        assert!(made.success(), "ffmpeg could not make {rel}");
        path.to_string_lossy().into_owned()
    };
    // A camera that pans over a wide picture for three seconds.
    let pan = |seed: u32, rel: &str| {
        let wide = world.temp.path().join(format!("{seed}.png"));
        fs::write(&wide, encoded(picture(seed, 900, 400), ImageFormat::Png))
            .expect("the test can write a file");
        let wide = wide.to_string_lossy().into_owned();
        let mut input = vec!["-loop", "1", "-framerate", "10", "-t", "3", "-i", &wide];
        input.extend(["-vf", "crop=640:360:x=t*80:y=20"]);
        make(&input, rel, "3")
    };
    let large = pan(30, "clip (1).mp4");
    make(&["-i", &large, "-vf", "scale=480:270"], "clip.mp4", "4");
    pan(31, "other.mp4");
    pan(32, "sub/clip.mp4");
    let before = tree(&world.root);

    let report = world.scan(MatchLevel::Resaved);
    assert!(!report.videos_need_ffmpeg);
    assert_eq!(report.scanned, 4);
    assert_eq!(
        groups(&report),
        [(MatchLevel::Resaved, names(&["clip (1).mp4", "clip.mp4"]))]
    );
    let plan = world.plan(&report);
    let (_, done) = world.clean(&report, &plan, &TrashPlace::default());
    assert_eq!(done.failed, []);
    let after = tree(&world.root);
    assert!(
        after["clip.mp4"] == before["clip (1).mp4"],
        "the smaller one stayed"
    );
    assert!(!after.contains_key("clip (1).mp4"));
    assert_eq!(groups(&world.scan(MatchLevel::Resaved)), []);
    world.restore_everything();
    assert_same(&before, &tree(&world.root));
}
