//! `names`, `rules` and `plan`, from their doc comments alone. No files here:
//! what is on the disk is a list of paths.
//!
//! "Question" marks a place where the contract can be read in more than one
//! way; the test takes the safest reading.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

use dupe_core::{
    FileId, Format, Group, MatchLevel, MediaFile, MediaInfo, ScanReport,
    names::without_copy_mark,
    plan::{Picks, Plan, build_plan},
    rules::{DecidedBy, Outcome, Rule, RuleSet, decide},
};

// --------------------------------------------------------------- building blocks

/// 1 January 2020, a write time a real file could have.
const NEW_YEAR_2020: i64 = 1_577_836_800_000;
const DAY: i64 = 86_400_000;

/// A photo of 1000 bytes and 100 x 100 pixels with no metadata. Its headers were
/// read: a file whose [`MediaInfo`] is entirely empty counts as unknown.
fn file(rel: &str) -> MediaFile {
    // With the system's own separators, as a scan would give them.
    let parts: PathBuf = rel.split('/').collect();
    MediaFile {
        path: root().join(&parts),
        rel: parts,
        format: Format::of(Path::new(rel)).expect("the test names a photo or a video"),
        size: 1000,
        modified_ms: Some(NEW_YEAR_2020),
        info: MediaInfo {
            width: Some(100),
            height: Some(100),
            ..MediaInfo::default()
        },
    }
}

/// `file` when nothing could be read from its headers.
fn unread(rel: &str) -> MediaFile {
    MediaFile {
        info: MediaInfo::default(),
        ..file(rel)
    }
}

fn root() -> PathBuf {
    std::env::temp_dir().join("Pictures")
}

trait With: Sized {
    fn px(self, width: u32, height: u32) -> Self;
    fn bytes(self, size: u64) -> Self;
    fn written(self, ms: i64) -> Self;
    fn meta(self, taken: bool, camera: bool, location: bool) -> Self;
}

impl With for MediaFile {
    fn px(mut self, width: u32, height: u32) -> Self {
        self.info.width = Some(width);
        self.info.height = Some(height);
        self
    }

    fn bytes(mut self, size: u64) -> Self {
        self.size = size;
        self
    }

    fn written(mut self, ms: i64) -> Self {
        self.modified_ms = Some(ms);
        self
    }

    fn meta(mut self, taken: bool, camera: bool, location: bool) -> Self {
        self.info.taken_ms = taken.then_some(1_500_000_000_000);
        self.info.has_camera = camera;
        self.info.has_location = location;
        self
    }
}

/// A report with these groups, their files numbered in order.
fn report(groups: Vec<(MatchLevel, Vec<MediaFile>)>) -> ScanReport {
    let mut report = ScanReport {
        root: root(),
        ..ScanReport::default()
    };
    for (level, files) in groups {
        let first = report.files.len();
        report.files.extend(files);
        report.groups.push(Group {
            level,
            files: (first..report.files.len()).collect(),
        });
    }
    report.scanned = report.files.len();
    report
}

fn rules(order: &[Rule]) -> RuleSet {
    RuleSet {
        order: order.to_vec(),
        ..RuleSet::default()
    }
}

/// Decides one re-saved group of `files`.
fn outcome(files: &[MediaFile], rules: &RuleSet) -> Outcome {
    let report = report(vec![(MatchLevel::Resaved, files.to_vec())]);
    decide(&report, &report.groups[0], rules, None)
}

#[track_caller]
fn assert_keeps(files: &[MediaFile], rules: &RuleSet, winner: FileId, by: Rule) {
    // The order the files are listed in must not matter.
    let mut turned = files.to_vec();
    turned.reverse();
    let last = files.len() - 1;
    for (files, winner) in [(files.to_vec(), winner), (turned, last - winner)] {
        assert_eq!(
            outcome(&files, rules),
            Outcome::Keep {
                files: vec![winner],
                by: DecidedBy::Rule(by)
            },
            "{:?}",
            files.iter().map(|f| &f.rel).collect::<Vec<_>>()
        );
    }
}

#[track_caller]
fn assert_undecided(files: &[MediaFile], rules: &RuleSet) {
    assert_eq!(
        outcome(files, rules),
        Outcome::Undecided,
        "{:?}",
        files.iter().map(|f| &f.rel).collect::<Vec<_>>()
    );
}

/// Some files are clearly worse, but the best ones tie.
///
/// Question: the contract does not say whether the worse ones go. Leaving the
/// group alone and keeping every tied file are both safe; choosing one of the
/// tied files at random is not.
#[track_caller]
fn assert_ties_among(files: &[MediaFile], rules: &RuleSet, tied: &[FileId]) {
    match outcome(files, rules) {
        Outcome::Undecided => {}
        Outcome::Keep { files, .. } => assert_eq!(files, tied),
    }
}

/// A disk that compares names as Windows does.
fn windows_disk(paths: impl IntoIterator<Item = PathBuf>) -> impl Fn(&Path) -> bool {
    let paths: HashSet<_> = paths.into_iter().map(|path| folded(&path)).collect();
    move |path| paths.contains(&folded(path))
}

fn linux_disk(paths: impl IntoIterator<Item = PathBuf>) -> impl Fn(&Path) -> bool {
    let paths: HashSet<_> = paths.into_iter().collect();
    move |path| paths.contains(path)
}

fn folded(path: &Path) -> String {
    path.to_string_lossy().to_lowercase()
}

fn on_disk(report: &ScanReport) -> Vec<PathBuf> {
    report.files.iter().map(|file| file.path.clone()).collect()
}

/// Plans with every file of the report on the disk and nothing else.
fn plan(report: &ScanReport, rules: &RuleSet) -> Plan {
    build_plan(report, rules, &Picks::new(), &windows_disk(on_disk(report)))
}

/// The planned renames as `folder/old name` → new name.
fn renames(report: &ScanReport, plan: &Plan) -> Vec<(String, String)> {
    plan.renames
        .iter()
        .map(|rename| {
            let rel = report.files[rename.file].rel.to_string_lossy();
            (rel.replace('\\', "/"), rename.new_name.clone())
        })
        .collect()
}

fn renamed(from: &str, to: &str) -> (String, String) {
    (from.into(), to.into())
}

// ------------------------------------------------------------------------- names

#[track_caller]
fn assert_mark(name: &str, siblings: &[&str], plain: &str) {
    assert_eq!(
        without_copy_mark(name, siblings).as_deref(),
        Some(plain),
        "{name:?} beside {siblings:?}"
    );
}

#[track_caller]
fn assert_no_mark(name: &str, siblings: &[&str]) {
    assert_eq!(
        without_copy_mark(name, siblings),
        None,
        "{name:?} beside {siblings:?}"
    );
}

#[test]
fn explorers_marks_are_known_without_a_sibling() {
    for (name, plain) in [
        ("photo (1).jpg", "photo.jpg"),
        ("photo (2).jpg", "photo.jpg"),
        ("photo (12).jpg", "photo.jpg"),
        ("photo - Copy.jpg", "photo.jpg"),
        ("photo - Copy (2).jpg", "photo.jpg"),
        ("photo - Copy (13).jpg", "photo.jpg"),
        ("photo - Kopie.jpg", "photo.jpg"),
        ("photo - Kopie (3).jpg", "photo.jpg"),
        ("photo - Copie.jpg", "photo.jpg"),
        ("photo - Copie (2).jpg", "photo.jpg"),
        ("photo - copia.jpg", "photo.jpg"),
        ("photo - copia (2).jpg", "photo.jpg"),
        ("IMG_0001 (1).JPG", "IMG_0001.JPG"),
        ("two words (1).jpeg", "two words.jpeg"),
        ("a.b.c (1).jpg", "a.b.c.jpg"),
        ("фото (1).jpg", "фото.jpg"),
        ("🎉 party 🎂 (1).heic", "🎉 party 🎂.heic"),
        ("写真 - Copy.png", "写真.png"),
        ("clip (1).mp4", "clip.mp4"),
        // Explorer in other languages.
        ("photo - Kopia.jpg", "photo.jpg"),
        ("photo - Kopi.jpg", "photo.jpg"),
        ("photo - Kopio.jpg", "photo.jpg"),
        ("photo - Kopya.jpg", "photo.jpg"),
        ("photo - Cópia (2).jpg", "photo.jpg"),
        ("photo — kopia.jpg", "photo.jpg"),
        ("фото — копия.jpg", "фото.jpg"),
        ("фото — копия (2).jpg", "фото.jpg"),
        ("写真 - コピー.jpg", "写真.jpg"),
        ("照片 - 副本.jpg", "照片.jpg"),
        ("照片 - 副本 (2).jpg", "照片.jpg"),
        ("照片 - 複製.jpg", "照片.jpg"),
        ("사진 - 복사본.jpg", "사진.jpg"),
    ] {
        assert_mark(name, &[], plain);
        assert_mark(name, &["something else.jpg"], plain);
    }
}

#[test]
fn other_systems_marks_count_only_beside_the_plain_name() {
    for name in [
        "photo copy.jpg",
        "photo copy 2.jpg",
        "Copy of photo.jpg",
        "photo (copy).jpg",
        "photo (copy 2).jpg",
        "photo_1.jpg",
        "photo~2.jpg",
    ] {
        assert_mark(name, &["photo.jpg"], "photo.jpg");
        assert_mark(name, &["other.jpg", "photo.jpg"], "photo.jpg");
        assert_no_mark(name, &[]);
        assert_no_mark(name, &["other.jpg", "my photo.jpg", "photos.jpg"]);
    }
}

#[test]
fn a_plain_number_counts_only_beside_the_name_without_it() {
    for (name, plain) in [("IMG_1.jpg", "IMG.jpg"), ("holiday 2.jpg", "holiday.jpg")] {
        assert_no_mark(name, &[]);
        assert_no_mark(name, &["IMG_2.jpg", "holiday 3.jpg", "other.jpg"]);
        assert_mark(name, &["other.jpg", plain], plain);
    }
    // The same number everywhere, but it belongs to the camera.
    assert_no_mark("IMG_1234.jpg", &["IMG_1235.jpg", "DSC_1234.jpg"]);
    assert_no_mark("holiday 2.jpg", &["holidays.jpg", "my holiday.jpg"]);
}

#[test]
fn ordinary_names_have_no_mark() {
    for name in [
        "photo.jpg",
        "IMG_20240131_120000.jpg",
        "2024-01-31 12.00.00.jpg",
        "PXL_20240131.MP.jpg",
        "Copy of nothing.txt.jpg",
        "copy.jpg",
        "Copy.jpg",
        "Kopie.jpg",
        "photocopy.jpg",
        "photo-copy-shop.jpg",
        "photo - Copyright.jpg",
        "Copacabana.jpg",
        "photo (one).jpg",
        "photo ().jpg",
        "photo (1.jpg",
        "photo 1).jpg",
        "photo (1) edited.jpg",
        "f(1)rst.jpg",
        "WhatsApp Image 2024-01-31 at 12.00.00.jpeg",
        "x.jpg",
        "1.jpg",
        "",
    ] {
        assert_no_mark(name, &[]);
    }
}

/// Dropping the mark must leave a name.
#[test]
fn a_mark_alone_is_a_name() {
    for name in [
        "(1).jpg",
        " (1).jpg",
        " - Copy.jpg",
        "- Copy.jpg",
        " copy.jpg",
        "Copy of .jpg",
        " - Copy (2).jpg",
        "_1.jpg",
        " 2.jpg",
    ] {
        assert_no_mark(name, &[]);
        assert_no_mark(name, &[".jpg", "jpg", ""]);
    }
}

/// Question: `(2019)` has the shape of Explorer's mark, but is far more likely a
/// year the person wrote. Without a sibling it is read as part of the name.
#[test]
fn a_year_is_not_a_mark() {
    assert_no_mark("Rome (2019).jpg", &[]);
    assert_no_mark("Rome (1987).jpg", &["Rome (1988).jpg"]);
}

#[test]
fn a_copy_of_a_copy_loses_at_least_one_mark() {
    for (name, one_less) in [
        ("photo (1) (1).jpg", "photo (1).jpg"),
        ("photo - Copy - Copy.jpg", "photo - Copy.jpg"),
        ("photo (1) - Copy.jpg", "photo (1).jpg"),
    ] {
        // Question: one mark or all of them; both are accepted.
        let plain = without_copy_mark(name, &[]).expect("it has a mark");
        assert!(plain == one_less || plain == "photo.jpg", "{name}: {plain}");
    }
}

#[test]
fn no_name_makes_it_panic_or_lose_its_extension() {
    let pieces = [
        "",
        " ",
        "(",
        ")",
        "(1)",
        " (1)",
        " (2)",
        " - Copy",
        " copy",
        " - ",
        "-",
        "_1",
        " 2",
        ".",
        "..",
        "x",
        "é",
        "🎉",
        "写",
        "\u{301}",
        "\n",
        "(99999999999999999999999)",
        " (0)",
        " (01)",
        "Copy of ",
        "~2",
        " — копия",
        ".jpg",
        ".JPG",
    ];
    for a in pieces {
        for b in pieces {
            for c in pieces {
                let name = format!("{a}{b}{c}");
                for siblings in [&[][..], &["x.jpg", "é", ".jpg"][..]] {
                    let Some(plain) = without_copy_mark(&name, siblings) else {
                        continue;
                    };
                    assert_ne!(plain, name);
                    assert!(plain.len() < name.len(), "{name:?} became {plain:?}");
                    let (old, new) = (Path::new(&name), Path::new(&plain));
                    assert_eq!(
                        old.extension(),
                        new.extension(),
                        "{name:?} became {plain:?}"
                    );
                    let stem = new.file_stem().expect("a name is left").to_string_lossy();
                    assert!(
                        !stem.trim().is_empty() && name.contains(&*stem),
                        "{name:?} became {plain:?}"
                    );
                }
            }
        }
    }
}

// ------------------------------------------------------------------- single rules

#[test]
fn the_most_pixels_win() {
    let by = rules(&[Rule::Resolution]);
    let files = [
        file("a.jpg").px(800, 600),
        file("b.jpg").px(4000, 3000),
        file("c.jpg").px(1600, 1200),
    ];
    assert_keeps(&files, &by, 1, Rule::Resolution);
    // Pixels, not width, and more than fit in 32 bits.
    let files = [file("a.jpg").px(5000, 100), file("b.jpg").px(1000, 1000)];
    assert_keeps(&files, &by, 1, Rule::Resolution);
    let files = [
        file("a.tif").px(65_536, 65_537),
        file("b.tif").px(1000, 1000),
    ];
    assert_keeps(&files, &by, 0, Rule::Resolution);
    // Turned on its side is the same number of pixels.
    assert_undecided(
        &[file("a.jpg").px(800, 600), file("b.jpg").px(600, 800)],
        &by,
    );
    let videos = [file("a.mp4").px(1280, 720), file("b.mkv").px(1920, 1080)];
    assert_keeps(&videos, &by, 1, Rule::Resolution);
}

/// "Unknown data never wins or loses."
///
/// Question: with a file of unknown size beside two of known size, whether the
/// smaller of those two goes. Both readings are accepted.
#[test]
fn an_unknown_resolution_neither_wins_nor_loses() {
    let by = rules(&[Rule::Resolution]);
    assert_undecided(&[unread("a.jpg"), file("b.jpg").px(800, 600)], &by);
    assert_undecided(&[unread("a.jpg"), unread("b.jpg")], &by);
    let mut half = file("a.jpg");
    half.info.height = None;
    assert_undecided(&[half, file("b.jpg")], &by);
    let files = [
        unread("a.jpg"),
        file("b.jpg").px(4000, 3000),
        file("c.jpg").px(800, 600),
    ];
    assert_ties_among(&files, &by, &[0, 1]);
}

#[test]
fn formats_rank_as_documented() {
    let by = rules(&[Rule::Format]);
    let ranks: [&[&str]; 7] = [
        &["x.dng", "x.cr2"],
        &["x.heic", "x.heif"],
        &["x.png", "x.tiff", "x.bmp"],
        &["x.avif"],
        &["x.jpg", "x.jpeg"],
        &["x.webp"],
        &["x.gif"],
    ];
    for (rank, better) in ranks.iter().enumerate() {
        for name in *better {
            for worse in ranks[rank + 1..].iter().copied().flatten() {
                // Larger in every way, and still the worse format.
                let worse = file(worse).px(9000, 9000).bytes(9_000_000);
                assert_keeps(&[file(name), worse], &by, 0, Rule::Format);
            }
            for same in *better {
                assert_undecided(&[file(name), file(&format!("other/{same}"))], &by);
            }
        }
    }
}

#[test]
fn videos_tie_on_format() {
    let by = rules(&[Rule::Format]);
    let names = ["x.mp4", "x.mov", "x.mkv", "x.webm", "x.avi", "x.wmv"];
    for a in names {
        for b in names {
            assert_undecided(&[file(a), file(&format!("other/{b}"))], &by);
        }
    }
}

#[test]
fn the_most_bytes_win_beyond_three_percent() {
    let by = rules(&[Rule::Size]);
    let pair = |a, b| [file("a.jpg").bytes(a), file("b.jpg").bytes(b)];
    assert_keeps(&pair(1_100_000, 1_000_000), &by, 0, Rule::Size);
    assert_keeps(&pair(1_000_000, 1_050_000), &by, 1, Rule::Size);
    assert_undecided(&pair(1_000_000, 1_000_000), &by);
    assert_undecided(&pair(1_000_000, 1_020_000), &by);
    assert_undecided(&pair(0, 0), &by);
    assert_keeps(&pair(0, 1_000), &by, 1, Rule::Size);
    assert_keeps(&pair(u64::MAX, 1_000), &by, 0, Rule::Size);

    // 1.025 is within 3 % of the largest, 1.000 is not.
    let files = [
        file("a.jpg").bytes(1_000_000),
        file("b.jpg").bytes(1_025_000),
        file("c.jpg").bytes(1_050_000),
    ];
    assert_ties_among(&files, &by, &[1, 2]);
}

#[test]
fn sizes_of_different_formats_are_not_compared() {
    let by = rules(&[Rule::Size]);
    let heic = || file("a.heic").bytes(2_000_000);
    assert_undecided(&[heic(), file("b.jpg").bytes(5_000_000)], &by);
    assert_undecided(
        &[
            file("a.mp4").bytes(2_000_000),
            file("b.mkv").bytes(5_000_000),
        ],
        &by,
    );

    // Once the formats were told apart, the sizes of those left do count.
    let by = rules(&[Rule::Format, Rule::Size]);
    let files = [
        heic(),
        file("b.heic").bytes(3_000_000),
        file("c.jpg").bytes(9_000_000),
    ];
    match outcome(&files, &by) {
        Outcome::Keep { files, .. } => assert_eq!(files, [1]),
        Outcome::Undecided => panic!("the larger HEIC is the best by the rules"),
    }
}

/// Two formats, and nothing says which is the better picture: a clean name or an
/// early date must not decide it. Only for identical files does it not matter.
///
/// Question: whether this also holds when `CleanName` or `Older` comes before
/// `Size` in the order. Not checked.
#[test]
fn names_and_dates_do_not_choose_between_formats() {
    let photos = [
        file("x.jpg").written(NEW_YEAR_2020),
        file("x (1).heic").written(NEW_YEAR_2020 + DAY),
    ];
    let videos = [
        file("x.mp4").written(NEW_YEAR_2020),
        file("x (1).mkv").written(NEW_YEAR_2020 + DAY),
    ];
    for files in [&photos, &videos] {
        for last in [Rule::CleanName, Rule::Older] {
            assert_undecided(files, &rules(&[Rule::Size, last]));
            // `Size` is not in use, so nobody asked for the better picture.
            assert_keeps(files, &rules(&[last]), 0, last);
        }
        let report = report(vec![(MatchLevel::Identical, files.to_vec())]);
        for last in [Rule::CleanName, Rule::Older] {
            assert_eq!(
                decide(
                    &report,
                    &report.groups[0],
                    &rules(&[Rule::Size, last]),
                    None
                ),
                Outcome::Keep {
                    files: vec![0],
                    by: DecidedBy::Rule(last)
                }
            );
        }
    }
    assert_undecided(&videos, &RuleSet::default());
    // The other rules still decide, and so do names within one format.
    assert_keeps(
        &photos,
        &rules(&[Rule::Size, Rule::Format]),
        1,
        Rule::Format,
    );
    let mut by = rules(&[Rule::Size, Rule::PreferredFolder]);
    by.preferred_folders = vec!["a".into()];
    let files = [file("a/x (1).mkv"), file("x.mp4")];
    assert_keeps(&files, &by, 0, Rule::PreferredFolder);
    let files = [file("x.mp4"), file("x (1).mp4")];
    assert_keeps(
        &files,
        &rules(&[Rule::Size, Rule::CleanName]),
        0,
        Rule::CleanName,
    );
}

#[test]
fn the_most_kinds_of_metadata_win() {
    let by = rules(&[Rule::Metadata]);
    let with = |name, (taken, camera, location)| file(name).meta(taken, camera, location);
    let none = (false, false, false);
    for (more, less) in [
        ((true, true, true), (true, true, false)),
        ((false, true, true), (true, false, false)),
        ((true, false, false), none),
        ((false, true, false), none),
        ((false, false, true), none),
    ] {
        let files = [with("a.jpg", more), with("b.jpg", less)];
        assert_keeps(&files, &by, 0, Rule::Metadata);
    }
    let files = [
        with("a.jpg", (true, false, false)),
        with("b.jpg", (false, true, false)),
    ];
    assert_undecided(&files, &by);
}

/// Headers that could not be read are not headers without metadata.
#[test]
fn unread_headers_neither_win_nor_lose_on_metadata() {
    let by = rules(&[Rule::Metadata]);
    let rich = file("b.jpg").meta(true, true, true);
    assert_undecided(&[unread("a.jpg"), rich.clone()], &by);
    assert_undecided(&[unread("a.jpg"), file("b.jpg")], &by);
    let files = [unread("a.jpg"), rich, file("c.jpg")];
    assert_ties_among(&files, &by, &[0, 1]);
}

#[test]
fn a_name_without_a_copy_mark_wins() {
    let by = rules(&[Rule::CleanName]);
    for marked in ["x (1).jpg", "x - Copy.jpg", "other/x - Kopie (2).jpg"] {
        assert_keeps(&[file("x.jpg"), file(marked)], &by, 0, Rule::CleanName);
    }
    assert_keeps(
        &[file("IMG.jpg"), file("IMG_1.jpg")],
        &by,
        0,
        Rule::CleanName,
    );
    assert_undecided(&[file("IMG_1.jpg"), file("IMG_2.jpg")], &by);
    assert_undecided(&[file("x (1).jpg"), file("x (2).jpg")], &by);
    assert_undecided(&[file("x.jpg"), file("a/x.jpg")], &by);
}

#[test]
fn the_first_preferred_folder_wins() {
    let mut by = rules(&[Rule::PreferredFolder]);
    by.preferred_folders = vec!["Best".into(), Path::new("2023").join("May")];
    let keeps = |winner: &str, loser: &str| {
        assert_keeps(&[file(winner), file(loser)], &by, 0, Rule::PreferredFolder);
    };
    keeps("Best/x.jpg", "2023/May/x.jpg");
    keeps("Best/deep/down/x.jpg", "2023/May/x.jpg");
    keeps("2023/May/x.jpg", "2023/x.jpg");
    keeps("2023/May/x.jpg", "x.jpg");
    // Covers what is inside it, not what only starts with the same letters.
    keeps("2023/May/x.jpg", "Best of/x.jpg");
    keeps("Best/x.jpg", "a/Best/x.jpg");
    for (a, b) in [
        ("Best/x.jpg", "Best/deep/y.jpg"),
        ("x.jpg", "2023/y.jpg"),
        ("Best of/x.jpg", "Best.jpg"),
    ] {
        assert_undecided(&[file(a), file(b)], &by);
    }

    // "The earliest that holds the file", also when a later one is closer.
    by.preferred_folders = vec!["a".into(), Path::new("a").join("b")];
    assert_undecided(&[file("a/b/x.jpg"), file("a/x.jpg")], &by);
    by.preferred_folders.reverse();
    assert_keeps(
        &[file("a/b/x.jpg"), file("a/x.jpg")],
        &by,
        0,
        Rule::PreferredFolder,
    );
    by.preferred_folders.clear();
    assert_undecided(&[file("a/x.jpg"), file("b/x.jpg")], &by);
}

#[test]
fn the_earliest_written_wins() {
    let by = rules(&[Rule::Older]);
    let pair = |a, b| [file("a.jpg").written(a), file("b.jpg").written(b)];
    assert_keeps(
        &pair(NEW_YEAR_2020, NEW_YEAR_2020 + DAY),
        &by,
        0,
        Rule::Older,
    );
    // 3 January 1980: old, and possible.
    assert_keeps(&pair(NEW_YEAR_2020, 315_705_600_000), &by, 1, Rule::Older);
    assert_undecided(&pair(NEW_YEAR_2020, NEW_YEAR_2020), &by);
}

/// Before 2 January 1980 is what a drive or a program writes when it does not
/// know the time.
#[test]
fn an_unknown_write_time_neither_wins_nor_loses() {
    let by = rules(&[Rule::Older]);
    let known = || file("b.jpg");
    let mut unknown = file("a.jpg");
    unknown.modified_ms = None;
    assert_undecided(&[unknown.clone(), known()], &by);
    for never in [
        0,
        -1,
        // Where Windows, and FAT drives, begin to count.
        -11_644_473_600_000,
        315_532_800_000,
        315_532_800_000 + DAY / 2,
    ] {
        assert_undecided(&[file("a.jpg").written(never), known()], &by);
    }
    let files = [unknown, known(), file("c.jpg").written(NEW_YEAR_2020 + DAY)];
    assert_ties_among(&files, &by, &[0, 1]);
}

// ------------------------------------------------------------- rules in an order

#[test]
fn the_first_rule_that_separates_decides() {
    let big = file("x (1).jpg").px(4000, 3000).bytes(1_000_000);
    let clean = file("x.jpg").px(800, 600).bytes(5_000_000);
    let files = [clean, big];
    for (order, winner, by) in [
        (vec![Rule::Resolution, Rule::CleanName], 1, Rule::Resolution),
        (vec![Rule::CleanName, Rule::Resolution], 0, Rule::CleanName),
        (vec![Rule::Size, Rule::Resolution], 0, Rule::Size),
        // Ties are passed over.
        (vec![Rule::Older, Rule::Format, Rule::Size], 0, Rule::Size),
        (vec![Rule::Metadata, Rule::Resolution], 1, Rule::Resolution),
    ] {
        assert_keeps(&files, &rules(&order), winner, by);
    }
    assert_eq!(
        outcome(&files, &RuleSet::default()),
        Outcome::Keep {
            files: vec![1],
            by: DecidedBy::Rule(Rule::Resolution)
        },
        "the larger picture is kept before the cleaner name"
    );
}

#[test]
fn the_default_order_is_as_decided() {
    assert_eq!(
        RuleSet::default().order,
        [
            Rule::Resolution,
            Rule::Metadata,
            Rule::Format,
            Rule::Size,
            Rule::CleanName
        ]
    );
    // An original JPEG stays before a PNG made from it.
    let files = [file("a.jpg").meta(true, true, false), file("b.png")];
    assert_keeps(&files, &RuleSet::default(), 0, Rule::Metadata);
}

#[test]
fn a_rule_that_is_not_in_use_decides_nothing() {
    let files = [
        file("x.heic")
            .px(4000, 3000)
            .bytes(9)
            .written(1)
            .meta(true, true, true),
        file("x (1).jpg").px(8, 6).bytes(1).written(2),
    ];
    assert_undecided(&files, &rules(&[]));
    assert_undecided(&files, &rules(&[Rule::PreferredFolder]));
}

/// A later rule chooses among the copies an earlier one left, not among all.
#[test]
fn a_file_out_of_the_race_does_not_come_back() {
    let files = [
        file("a.jpg").px(4000, 3000),
        file("b.webp").px(4000, 3000),
        file("c.png").px(800, 600),
    ];
    let by = rules(&[Rule::Resolution, Rule::Format]);
    // Question: which rule `by` names when two of them did it. Not checked.
    match outcome(&files, &by) {
        Outcome::Keep { files, .. } => assert_eq!(files, [0]),
        Outcome::Undecided => panic!("resolution and then format leave one copy"),
    }
}

#[test]
fn tied_copies_are_never_told_apart_at_random() {
    let by = rules(&[Rule::Resolution, Rule::Older]);
    let files = [
        file("a.jpg").px(800, 600),
        file("b.jpg").px(4000, 3000),
        file("c.jpg").px(4000, 3000),
        file("d.jpg").px(4000, 3000),
    ];
    assert_ties_among(&files, &by, &[1, 2, 3]);
    assert_undecided(&files[1..], &by);
    assert_undecided(&files[1..], &RuleSet::default());
}

#[test]
fn rules_never_decide_a_group_that_is_only_similar() {
    let files = vec![
        file("x.jpg").px(4000, 3000).bytes(5_000_000),
        file("x (1).jpg").px(80, 60),
    ];
    let report = report(vec![(MatchLevel::Similar, files)]);
    let by = rules(&Rule::ALL);
    assert_eq!(
        decide(&report, &report.groups[0], &by, None),
        Outcome::Undecided
    );
    for empty in [&[][..], &[77][..]] {
        assert_eq!(
            decide(&report, &report.groups[0], &by, Some(empty)),
            Outcome::Undecided
        );
    }
    assert_eq!(
        decide(&report, &report.groups[0], &by, Some(&[1])),
        Outcome::Keep {
            files: vec![1],
            by: DecidedBy::You
        }
    );
    let plan = plan(&report, &by);
    assert_eq!((plan.moves.len(), plan.renames.len()), (0, 0));
    assert_eq!((plan.undecided, plan.bytes), (1, 0));
}

// ------------------------------------------------------------------------- picks

fn two_groups() -> ScanReport {
    report(vec![
        (
            MatchLevel::Identical,
            vec![file("x.jpg"), file("x (1).jpg"), file("x (2).jpg")],
        ),
        (MatchLevel::Resaved, vec![file("y.jpg"), file("y (1).jpg")]),
    ])
}

#[test]
fn a_pick_wins_over_every_rule() {
    let report = two_groups();
    let first = &report.groups[0];
    let decided = |pick: &[FileId]| decide(&report, first, &RuleSet::default(), Some(pick));
    let you = |files: &[FileId]| Outcome::Keep {
        files: files.to_vec(),
        by: DecidedBy::You,
    };
    let by_rule = Outcome::Keep {
        files: vec![0],
        by: DecidedBy::Rule(Rule::CleanName),
    };
    assert_eq!(decided(&[1]), you(&[1]));
    // Also when the rules would have said the same.
    assert_eq!(decided(&[0]), you(&[0]));
    assert_eq!(decided(&[2, 1]), you(&[1, 2]), "in the group's order");
    assert_eq!(decided(&[2, 2]), you(&[2]), "each file once");
    assert_eq!(decided(&[2, 1, 0]), you(&[0, 1, 2]));
    // Nothing of this group is picked, so the rules decide.
    for pick in [&[][..], &[3], &[3, 4], &[999], &[usize::MAX]] {
        assert_eq!(decided(pick), by_rule, "{pick:?}");
    }
    // Question: a mixed pick is read as its part that is in the group.
    assert_eq!(decided(&[4, 1, 999]), you(&[1]));
}

#[test]
fn picks_reach_the_plan() {
    let report = two_groups();
    let exists = windows_disk(on_disk(&report));
    let picks = Picks::from([(0, vec![1, 2]), (1, vec![]), (17, vec![0])]);
    let plan = build_plan(&report, &RuleSet::default(), &picks, &exists);
    let moves: Vec<_> = plan.moves.iter().map(|m| (m.file, m.kept)).collect();
    assert_eq!(moves, [(0, 1), (4, 3)]);
    assert_eq!(plan.renames, [], "both kept files want `x.jpg`");

    // The person keeps a whole group: nothing in it is touched, not even a name.
    let picks = Picks::from([(0, vec![0, 1, 2]), (1, vec![3, 4])]);
    let plan = build_plan(&report, &RuleSet::default(), &picks, &exists);
    assert_eq!((plan.moves.len(), plan.renames.len()), (0, 0));
    assert_eq!((plan.undecided, plan.bytes), (0, 0));
}

#[test]
fn a_group_kept_whole_keeps_its_names() {
    // `a/x.jpg` and `b/y.jpg` are free.
    let report = report(vec![(
        MatchLevel::Identical,
        vec![file("a/x (1).jpg"), file("b/y - Copy.jpg")],
    )]);
    let picks = Picks::from([(0, vec![0, 1])]);
    let exists = windows_disk(on_disk(&report));
    let plan = build_plan(&report, &RuleSet::default(), &picks, &exists);
    assert_eq!((plan.moves.len(), plan.renames.len()), (0, 0));
}

// ------------------------------------------------------------------------- plans

#[test]
fn a_plan_says_what_moves_and_adds_it_up() {
    let report = report(vec![
        (
            MatchLevel::Resaved,
            vec![
                file("a/x (1).jpg").px(4000, 3000).bytes(7_000),
                file("a/x.jpg").px(800, 600).bytes(500),
                file("b/x.jpg").px(1600, 1200).bytes(30),
            ],
        ),
        (
            MatchLevel::Identical,
            vec![file("a/same.jpg"), file("b/same.jpg")],
        ),
        (
            MatchLevel::Identical,
            vec![file("y - Copy.jpg").bytes(4), file("y.jpg").bytes(4)],
        ),
    ]);
    let plan = plan(&report, &RuleSet::default());
    assert_eq!(plan.outcomes.len(), 3);
    assert_eq!(plan.outcomes[1], Outcome::Undecided);
    let mut moves: Vec<_> = plan.moves.iter().map(|m| (m.file, m.kept)).collect();
    moves.sort_unstable();
    assert_eq!(moves, [(1, 0), (2, 0), (5, 6)]);
    assert_eq!(plan.bytes, 534);
    assert_eq!(plan.undecided, 1);
    assert_eq!(plan.decided_by(Rule::Resolution), 1);
    assert_eq!(plan.decided_by(Rule::CleanName), 1);
    assert_eq!(plan.decided_by(Rule::Older), 0);
    assert_eq!(
        renames(&report, &plan),
        [renamed("a/x (1).jpg", "x.jpg")],
        "the larger copy takes the plain name of the one that goes"
    );
}

#[test]
fn an_empty_report_plans_nothing() {
    let plan = plan(&ScanReport::default(), &RuleSet::default());
    assert_eq!(plan, Plan::default());
    assert_eq!(plan.decided_by(Rule::Size), 0);
}

/// `x (1).jpg` of the folder `a` stays, and a copy in `b` goes.
fn kept_with_a_mark() -> ScanReport {
    report(vec![(
        MatchLevel::Resaved,
        vec![
            file("a/x (1).jpg").px(4000, 3000),
            file("b/x.jpg").px(800, 600),
        ],
    )])
}

#[test]
fn a_kept_file_is_tidied_when_the_plain_name_is_free() {
    let report = kept_with_a_mark();
    let tidied = plan(&report, &RuleSet::default());
    assert_eq!(renames(&report, &tidied), [renamed("a/x (1).jpg", "x.jpg")]);
    let off = RuleSet {
        tidy_names: false,
        ..RuleSet::default()
    };
    assert_eq!(plan(&report, &off).renames, []);
    // The user's own pick is tidied as well.
    let picks = Picks::from([(0, vec![0])]);
    let picked = build_plan(
        &report,
        &RuleSet::default(),
        &picks,
        &windows_disk(on_disk(&report)),
    );
    assert_eq!(renames(&report, &picked), [renamed("a/x (1).jpg", "x.jpg")]);
}

#[test]
fn a_name_on_the_disk_is_not_free() {
    let report = kept_with_a_mark();
    let mut disk = on_disk(&report);
    // A file no scan cares about, or one that is not a duplicate.
    disk.push(root().join("a").join("x.jpg"));
    let exists = windows_disk(disk);
    let plan = build_plan(&report, &RuleSet::default(), &Picks::new(), &exists);
    assert_eq!(plan.renames, []);
    assert_eq!(plan.moves.len(), 1, "the copy still goes");
}

#[test]
fn a_name_is_free_when_its_file_of_the_same_group_goes() {
    let same_group = report(vec![(
        MatchLevel::Resaved,
        vec![
            file("a/x (1).jpg").px(4000, 3000),
            file("a/x.jpg").px(800, 600),
        ],
    )]);
    let planned = plan(&same_group, &RuleSet::default());
    assert_eq!(
        renames(&same_group, &planned),
        [renamed("a/x (1).jpg", "x.jpg")]
    );

    // `a/x.jpg` goes too, but it is a copy of another picture. Giving its name to
    // this one would make its restore, and the person, stumble.
    let mut groups = vec![
        (
            MatchLevel::Resaved,
            vec![
                file("a/x (1).jpg").px(4000, 3000),
                file("b/one.jpg").px(800, 600),
            ],
        ),
        (
            MatchLevel::Resaved,
            vec![
                file("a/x.jpg").px(80, 60),
                file("b/other.jpg").px(1600, 1200),
            ],
        ),
    ];
    for level in [MatchLevel::Resaved, MatchLevel::Similar] {
        groups[1].0 = level;
        for _ in 0..2 {
            let report = report(groups.clone());
            assert_eq!(plan(&report, &RuleSet::default()).renames, []);
            groups.reverse();
        }
    }
}

/// `Holiday (3).jpg` between `Holiday (2).jpg` and `Holiday (4).jpg` is the third
/// picture of a holiday: Explorer names a whole selection that way.
///
/// Question: "neighbours" is read as either one of them.
#[test]
fn a_number_in_a_series_stays() {
    let rename_beside = |kept: &str, copy: &str, others: &[&str]| {
        let report = report(vec![(
            MatchLevel::Resaved,
            vec![file(kept).px(4000, 3000), file(copy).px(800, 600)],
        )]);
        let mut disk = on_disk(&report);
        disk.extend(others.iter().map(|other| file(other).path));
        let exists = windows_disk(disk);
        let plan = build_plan(&report, &RuleSet::default(), &Picks::new(), &exists);
        assert_eq!(plan.moves.len(), 1);
        !plan.renames.is_empty()
    };
    let (kept, copy) = ("a/Holiday (3).jpg", "b/copy.jpg");
    for others in [
        &["a/Holiday (2).jpg", "a/Holiday (4).jpg"][..],
        &["a/Holiday (2).jpg"],
        &["a/Holiday (4).jpg"],
    ] {
        assert!(!rename_beside(kept, copy, others), "{others:?}");
    }
    assert!(!rename_beside(
        "a/Holiday (1).jpg",
        copy,
        &["a/Holiday (2).jpg"]
    ));
    assert!(!rename_beside("a/IMG_3.jpg", "a/IMG.jpg", &["a/IMG_4.jpg"]));
    // Neighbours of the group itself, or in another folder, make no series.
    assert!(rename_beside(kept, copy, &[]));
    assert!(rename_beside(kept, "a/Holiday (2).jpg", &[]));
    assert!(rename_beside(
        kept,
        copy,
        &["b/Holiday (2).jpg", "a/other (4).jpg"]
    ));
    assert!(rename_beside("a/IMG_3.jpg", "a/IMG.jpg", &[]));
}

#[test]
fn names_that_differ_only_in_case_are_one_name() {
    // `X.JPG` stays: its group is only similar.
    let staying = report(vec![
        (
            MatchLevel::Resaved,
            vec![
                file("a/x (1).jpg").px(4000, 3000),
                file("b/one.jpg").px(800, 600),
            ],
        ),
        (
            MatchLevel::Similar,
            vec![file("a/X.JPG"), file("b/other.jpg")],
        ),
    ]);
    // On a disk that does tell case apart the report itself holds the name.
    for exists in [
        Box::new(windows_disk(on_disk(&staying))) as Box<dyn Fn(&Path) -> bool>,
        Box::new(linux_disk(on_disk(&staying))),
    ] {
        let plan = build_plan(&staying, &RuleSet::default(), &Picks::new(), &*exists);
        assert_eq!(plan.renames, []);
    }

    // `X.JPG` goes, so `x.jpg` is free.
    let going = report(vec![(
        MatchLevel::Resaved,
        vec![
            file("a/x (1).jpg").px(4000, 3000),
            file("a/X.JPG").px(800, 600),
        ],
    )]);
    for exists in [
        Box::new(windows_disk(on_disk(&going))) as Box<dyn Fn(&Path) -> bool>,
        Box::new(linux_disk(on_disk(&going))),
    ] {
        let plan = build_plan(&going, &RuleSet::default(), &Picks::new(), &*exists);
        assert_eq!(renames(&going, &plan), [renamed("a/x (1).jpg", "x.jpg")]);
    }
}

#[test]
fn two_kept_files_that_want_one_name_both_keep_their_own() {
    let report = report(vec![
        (
            MatchLevel::Resaved,
            vec![
                file("a/x (1).jpg").px(4000, 3000),
                file("b/one.jpg").px(800, 600),
            ],
        ),
        (
            MatchLevel::Resaved,
            vec![
                file("a/X - Copy.JPG").px(4000, 3000),
                file("b/two.jpg").px(800, 600),
            ],
        ),
        // Another folder is another name.
        (
            MatchLevel::Resaved,
            vec![
                file("c/x (3).jpg").px(4000, 3000),
                file("b/three.jpg").px(800, 600),
            ],
        ),
    ]);
    for exists in [
        Box::new(windows_disk(on_disk(&report))) as Box<dyn Fn(&Path) -> bool>,
        Box::new(linux_disk(on_disk(&report))),
    ] {
        let plan = build_plan(&report, &RuleSet::default(), &Picks::new(), &*exists);
        assert_eq!(renames(&report, &plan), [renamed("c/x (3).jpg", "x.jpg")]);
    }
}

#[test]
fn a_plain_number_is_dropped_only_beside_its_plain_name() {
    let of_group = report(vec![(
        MatchLevel::Resaved,
        vec![
            file("IMG.jpg").px(800, 600),
            file("IMG_1.jpg").px(4000, 3000),
        ],
    )]);
    let plan_of = |report: &ScanReport| {
        let plan = plan(report, &RuleSet::default());
        renames(report, &plan)
    };
    assert_eq!(plan_of(&of_group), [renamed("IMG_1.jpg", "IMG.jpg")]);
    let camera = report(vec![(
        MatchLevel::Resaved,
        vec![
            file("IMG_1.jpg").px(4000, 3000),
            file("IMG_2.jpg").px(800, 600),
        ],
    )]);
    assert_eq!(plan_of(&camera), []);
}

// ------------------------------------------------------ whatever the scan found

/// A small xorshift, so that a failure can be repeated from its seed.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % sides as u64).expect("it is less than `sides`")
    }

    fn one<'a, T>(&mut self, of: &'a [T]) -> &'a T {
        &of[self.roll(of.len())]
    }
}

fn random_file(dice: &mut Dice, taken: &mut HashSet<String>) -> MediaFile {
    let folders = ["", "a/", "A of/", "a/b/", "c/"];
    let stems = [
        "x",
        "x (1)",
        "x (2)",
        "X",
        "X (1)",
        "x - Copy",
        "x - Copy (2)",
        "x_1",
        "x 2",
        "y",
        "y (1)",
        "x copy",
    ];
    let extensions = ["jpg", "JPG", "png", "heic", "webp"];
    loop {
        let rel = format!(
            "{}{}.{}",
            dice.one(&folders),
            dice.one(&stems),
            dice.one(&extensions)
        );
        // Two names that differ only in case cannot both be on a Windows disk.
        if !taken.insert(rel.to_lowercase()) {
            continue;
        }
        let mut file = file(&rel)
            .bytes(*dice.one(&[0, 1_000, 1_010, 2_000, 90_000]))
            .written(*dice.one(&[0, NEW_YEAR_2020, NEW_YEAR_2020 + DAY]))
            .meta(dice.roll(2) == 0, dice.roll(2) == 0, dice.roll(2) == 0);
        match dice.roll(6) {
            0 => file.info = MediaInfo::default(),
            1 => file.info.width = None,
            _ => file = file.px(*dice.one(&[100, 200]), 100),
        }
        if dice.roll(8) == 0 {
            file.modified_ms = None;
        }
        return file;
    }
}

/// Plans thousands of made-up scans, then plays each one on a list of names.
#[test]
fn no_plan_loses_or_overwrites_anything() {
    for seed in 1..=4_000u64 {
        let mut dice = Dice(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let mut taken = HashSet::new();
        let mut groups = Vec::new();
        for _ in 0..dice.roll(5) {
            let mut files: Vec<_> = (0..2 + dice.roll(3))
                .map(|_| random_file(&mut dice, &mut taken))
                .collect();
            files.sort_by(|a, b| a.rel.cmp(&b.rel));
            let level = *dice.one(&[
                MatchLevel::Identical,
                MatchLevel::Resaved,
                MatchLevel::Similar,
            ]);
            groups.push((level, files));
        }
        let report = report(groups);
        // Files that are no duplicates.
        let mut disk = on_disk(&report);
        for _ in 0..dice.roll(6) {
            disk.push(random_file(&mut dice, &mut taken).path);
        }
        let mut order = Rule::ALL.to_vec();
        for at in (1..order.len()).rev() {
            order.swap(at, dice.roll(at + 1));
        }
        order.truncate(dice.roll(8));
        let rules = RuleSet {
            order,
            preferred_folders: vec!["a/b".into(), "a".into()],
            tidy_names: dice.roll(4) > 0,
        };
        let mut picks: Picks = HashMap::new();
        for group in 0..report.groups.len() {
            if dice.roll(3) == 0 {
                let pick = (0..dice.roll(3))
                    .map(|_| dice.roll(report.files.len() + 1))
                    .collect();
                picks.insert(group, pick);
            }
        }
        check_plan(&report, &rules, &picks, &disk, seed);
    }
}

/// `x (1).jpg` and `x (3).jpg` for `x (2).jpg`; nothing for a name without such a number.
fn neighbours(name: &str) -> Vec<String> {
    let parts = name.rsplit_once(" (").and_then(|(stem, rest)| {
        let (number, extension) = rest.split_once(").")?;
        Some((stem, number.parse::<u32>().ok()?, extension))
    });
    let Some((stem, number, extension)) = parts else {
        return Vec::new();
    };
    if stem.ends_with(" - Copy") {
        return Vec::new();
    }
    [number - 1, number + 1]
        .map(|number| format!("{stem} ({number}).{extension}"))
        .to_vec()
}

fn check_plan(report: &ScanReport, rules: &RuleSet, picks: &Picks, disk: &[PathBuf], seed: u64) {
    let plan = build_plan(report, rules, picks, &windows_disk(disk.to_vec()));
    let at = format!("seed {seed}");
    assert_eq!(
        plan,
        build_plan(report, rules, picks, &windows_disk(disk.to_vec())),
        "{at}: the same question has one answer"
    );
    assert_eq!(plan.outcomes.len(), report.groups.len(), "{at}");
    let moved: HashMap<FileId, FileId> = plan.moves.iter().map(|m| (m.file, m.kept)).collect();
    assert_eq!(moved.len(), plan.moves.len(), "{at}: a file moves twice");
    let mut kept_files = HashSet::new();
    let mut expected_moves = 0;
    let mut by_you = 0;
    for (index, (group, outcome)) in report.groups.iter().zip(&plan.outcomes).enumerate() {
        let pick = picks.get(&index).map(Vec::as_slice);
        assert_eq!(*outcome, decide(report, group, rules, pick), "{at}");
        let picked: Vec<_> = group
            .files
            .iter()
            .copied()
            .filter(|id| pick.is_some_and(|pick| pick.contains(id)))
            .collect();
        match outcome {
            Outcome::Undecided => {
                assert!(picked.is_empty(), "{at}: a pick was ignored");
                assert!(
                    group.files.iter().all(|id| !moved.contains_key(id)),
                    "{at}: a file of an undecided group moves"
                );
            }
            Outcome::Keep { files, by } => {
                assert!(!files.is_empty(), "{at}: nothing is kept");
                let in_order: Vec<_> = group
                    .files
                    .iter()
                    .copied()
                    .filter(|id| files.contains(id))
                    .collect();
                assert_eq!(*files, in_order, "{at}: not the group's files or order");
                match by {
                    DecidedBy::You => {
                        assert_eq!(*files, picked, "{at}");
                        by_you += 1;
                    }
                    DecidedBy::Rule(rule) => {
                        assert!(picked.is_empty(), "{at}: a pick was ignored");
                        assert!(rules.order.contains(rule), "{at}: {rule:?} is not in use");
                        assert_ne!(group.level, MatchLevel::Similar, "{at}");
                    }
                }
                for id in &group.files {
                    if files.contains(id) {
                        assert!(!moved.contains_key(id), "{at}: a kept file moves");
                        kept_files.insert(*id);
                    } else {
                        assert_eq!(moved.get(id), Some(&files[0]), "{at}");
                        expected_moves += 1;
                    }
                }
            }
        }
    }
    assert_eq!(plan.moves.len(), expected_moves, "{at}");
    assert_eq!(
        plan.bytes,
        moved.keys().map(|id| report.files[*id].size).sum::<u64>(),
        "{at}"
    );
    let undecided = plan
        .outcomes
        .iter()
        .filter(|outcome| **outcome == Outcome::Undecided)
        .count();
    assert_eq!(plan.undecided, undecided, "{at}");
    let by_rules: usize = Rule::ALL.iter().map(|rule| plan.decided_by(*rule)).sum();
    assert_eq!(by_rules + by_you + undecided, plan.outcomes.len(), "{at}");

    // Play it: the moves, then the renames, on a disk that ignores case.
    let mut names: HashSet<_> = disk.iter().map(|path| folded(path)).collect();
    let on_disk = names.clone();
    for id in moved.keys() {
        assert!(names.remove(&folded(&report.files[*id].path)), "{at}");
    }
    assert!(rules.tidy_names || plan.renames.is_empty(), "{at}");
    for rename in &plan.renames {
        let file = &report.files[rename.file];
        assert!(kept_files.contains(&rename.file), "{at}: it is not kept");
        assert_eq!(
            Path::new(&rename.new_name).file_name(),
            Some(rename.new_name.as_ref()),
            "{at}: not a plain name"
        );
        let group = report
            .groups
            .iter()
            .find(|group| group.files.contains(&rename.file))
            .expect("it is in a group");
        let others: Vec<_> = group
            .files
            .iter()
            .filter(|id| **id != rename.file)
            .map(|id| report.files[*id].name())
            .collect();
        let others: Vec<_> = others.iter().map(String::as_str).collect();
        assert_eq!(
            without_copy_mark(&file.name(), &others),
            Some(rename.new_name.clone()),
            "{at}"
        );
        assert!(
            group.files.iter().any(|id| moved.contains_key(id)),
            "{at}: renamed in a group that was kept whole"
        );
        let of_group: HashSet<_> = group
            .files
            .iter()
            .map(|id| folded(&report.files[*id].path))
            .collect();
        for name in neighbours(&file.name()) {
            let path = folded(&file.path.with_file_name(&name));
            assert!(
                of_group.contains(&path) || !on_disk.contains(&path),
                "{at}: {name} is there, so the number belongs to a series"
            );
        }
        assert!(names.remove(&folded(&file.path)), "{at}: renamed twice");
        let target = file.path.with_file_name(&rename.new_name);
        assert!(
            names.insert(folded(&target)),
            "{at}: {} would land on another file",
            target.display()
        );
        let target = folded(&target);
        assert!(
            of_group.contains(&target) || !on_disk.contains(&target),
            "{at}: the name belongs to a file of another group"
        );
    }
    assert_eq!(names.len() + moved.len(), on_disk.len(), "{at}");
}
