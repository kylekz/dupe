//! From rules and picks to the exact moves and renames, before anything is touched.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

use crate::{
    FileId, Group, GroupId, MatchLevel, ScanReport, names,
    rules::{DecidedBy, Outcome, Rule, RuleSet, decide},
};

/// The user's picks: the files to keep, by group.
pub type Picks = HashMap<GroupId, Vec<FileId>>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedMove {
    pub file: FileId,
    /// The copy that stays (the first, when several do).
    pub kept: FileId,
}

/// A kept file that drops its copy mark. Its folder does not change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedRename {
    pub file: FileId,
    pub new_name: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    /// One per group, in the report's order.
    pub outcomes: Vec<Outcome>,
    pub moves: Vec<PlannedMove>,
    pub renames: Vec<PlannedRename>,
    /// The size of every file in `moves`.
    pub bytes: u64,
    /// Groups left alone.
    pub undecided: usize,
}

impl Plan {
    /// How many groups `rule` decided.
    pub fn decided_by(&self, rule: Rule) -> usize {
        self.outcomes
            .iter()
            .filter(|outcome| matches!(outcome, Outcome::Keep { by: DecidedBy::Rule(by), .. } if *by == rule))
            .count()
    }
}

/// Decides every group of `report`.
///
/// A rename is planned only in a group with a file in `moves`, and only when the plain
/// name is free: no file has it (names compare without case, as Windows does), or the
/// file that has it is in the same group and itself in `moves`; and no other planned
/// rename wants it: when two do, neither gets it. The name of a file that goes for
/// another group's sake belongs to another picture.
///
/// `exists` tells whether a path exists on disk, so tests need no files. It is
/// asked some thirty times for each name to tidy, and never when `tidy_names` is off.
///
/// Two more names stay as they are, because their number may mean something:
/// - one of a numbered series, with a near number on disk that is not a copy of it,
///   beside this file or beside a copy of the same name: Explorer names a batch
///   `Holiday (1).jpg`, `Holiday (2).jpg` and so on;
/// - one that ties the file to another by name, such as a Live Photo's clip, the
///   RAW file of a JPEG or an `.xmp` file beside it.
pub fn build_plan(
    report: &ScanReport,
    rules: &RuleSet,
    picks: &Picks,
    exists: &dyn Fn(&Path) -> bool,
) -> Plan {
    let outcomes: Vec<Outcome> = report
        .groups
        .iter()
        .enumerate()
        .map(|(id, group)| decide(report, group, rules, picks.get(&id).map(Vec::as_slice)))
        .collect();

    // No file should be in two groups. If one is, staying in either wins.
    let staying: HashSet<FileId> = report
        .groups
        .iter()
        .zip(&outcomes)
        .flat_map(|(group, outcome)| match outcome {
            Outcome::Keep { files, .. } => files,
            Outcome::Undecided => &group.files,
        })
        .copied()
        .collect();
    let mut moving = HashSet::new();
    let mut moves = Vec::new();
    for (group, outcome) in report.groups.iter().zip(&outcomes) {
        let Outcome::Keep { files, .. } = outcome else {
            continue;
        };
        let Some(&kept) = files.first() else {
            continue;
        };
        for &file in &group.files {
            if !staying.contains(&file) && moving.insert(file) {
                moves.push(PlannedMove { file, kept });
            }
        }
    }

    let renames = if rules.tidy_names {
        plan_renames(report, &outcomes, &moving, exists)
    } else {
        Vec::new()
    };
    Plan {
        bytes: moves
            .iter()
            .map(|m| report.files[m.file].size)
            .fold(0, u64::saturating_add),
        undecided: outcomes
            .iter()
            .filter(|outcome| **outcome == Outcome::Undecided)
            .count(),
        outcomes,
        moves,
        renames,
    }
}

fn plan_renames(
    report: &ScanReport,
    outcomes: &[Outcome],
    moving: &HashSet<FileId>,
    exists: &dyn Fn(&Path) -> bool,
) -> Vec<PlannedRename> {
    let mut seen = HashSet::new();
    let mut wanted: Vec<(PlannedRename, PathBuf, &Group)> = Vec::new();
    for (group, outcome) in report.groups.iter().zip(outcomes) {
        let Outcome::Keep { files, .. } = outcome else {
            continue;
        };
        if !group.files.iter().any(|file| moving.contains(file)) {
            continue;
        }
        for &file in files {
            if seen.insert(file)
                && let Some(new_name) = tidy_name(report, group, file, exists)
            {
                let target = report.files[file].path.with_file_name(&new_name);
                wanted.push((PlannedRename { file, new_name }, target, group));
            }
        }
    }
    if wanted.is_empty() {
        return Vec::new();
    }

    let mut holders: HashMap<String, Vec<FileId>> = HashMap::new();
    for (id, file) in report.files.iter().enumerate() {
        holders.entry(key(&file.path)).or_default().push(id);
    }
    wanted.retain(|(_, target, group)| match holders.get(&key(target)) {
        Some(files) => files
            .iter()
            .all(|file| moving.contains(file) && group.files.contains(file)),
        None => !exists(target),
    });
    let mut wishes: HashMap<String, usize> = HashMap::new();
    for (_, target, _) in &wanted {
        *wishes.entry(key(target)).or_default() += 1;
    }
    wanted
        .into_iter()
        .filter(|(_, target, _)| wishes[&key(target)] == 1)
        .map(|(rename, ..)| rename)
        .collect()
}

/// Extensions of files that belong to a photo or video of the same name: the clip of a
/// Live Photo, the other half of a RAW and JPEG pair, notes and subtitles.
const COMPANIONS: [&str; 15] = [
    "mov", "mp4", "heic", "jpg", "dng", "cr2", "cr3", "nef", "arw", "raf", "orf", "rw2", "xmp",
    "aae", "srt",
];

/// The name `file` should have, or `None` when its own is fine or must stay.
fn tidy_name(
    report: &ScanReport,
    group: &Group,
    file: FileId,
    exists: &dyn Fn(&Path) -> bool,
) -> Option<String> {
    let path = &report.files[file].path;
    // A name that is not valid Unicode would lose something on the way through a `String`.
    let name = path.file_name()?.to_str()?;
    let copies: Vec<(&Path, String)> = group
        .files
        .iter()
        // Similar pictures are not copies.
        .filter(|&&id| id == file || group.level != MatchLevel::Similar)
        .map(|&id| (&*report.files[id].path, report.files[id].name()))
        .collect();
    let names: Vec<&str> = copies.iter().map(|(_, name)| &**name).collect();
    let steps = names::unmarked(name, &names::Stems::of(&names));
    if steps.is_empty() {
        return None;
    }

    // On disk, and not just another copy of this file.
    let apart =
        |path: &Path| exists(path) && !copies.iter().any(|(copy, _)| key(copy) == key(path));
    let has_companion = COMPANIONS.iter().any(|extension| {
        apart(&path.with_extension(extension))
            // Elsewhere these are two names, and cameras write upper case.
            || !cfg!(windows) && apart(&path.with_extension(extension.to_ascii_uppercase()))
    });
    // Some programs add to the whole name.
    let has_notes = ["xmp", "json"]
        .iter()
        .any(|extension| apart(&path.with_added_extension(extension)));
    if has_companion || has_notes {
        return None;
    }

    let mut tidy = name.to_owned();
    for plainer in steps {
        let neighbours = names::series_neighbours(&tidy, &plainer);
        let in_series = copies
            .iter()
            // The number of a copy with the same name came from the same place.
            .filter(|(copy, name)| copy == path || names::same(name, &tidy))
            .any(|(copy, _)| {
                neighbours
                    .iter()
                    .any(|other| apart(&copy.with_file_name(other)))
            });
        if in_series {
            break;
        }
        tidy = plainer;
    }
    (tidy != name).then_some(tidy)
}

/// A path as Windows compares it: without case, and with either separator.
fn key(path: &Path) -> String {
    let mut key = String::with_capacity(path.as_os_str().len() + 1);
    for part in path.components() {
        key.push_str(&names::folded(&part.as_os_str().to_string_lossy()));
        key.push('/');
    }
    key
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::{
        Format, MediaFile, MediaInfo,
        rules::sample::{design, file, report},
    };

    const NOTHING_ELSE: &dyn Fn(&Path) -> bool = &|_| false;

    fn photo(rel: &str) -> MediaFile {
        file(rel, (4000, 3000), 50, 20240817, true)
    }

    /// A plan for re-saved groups of the same photo, keeping the picked files.
    fn picked(groups: &[(&[&str], &[FileId])], on_disk: &[&str]) -> Plan {
        let report = report(
            groups
                .iter()
                .map(|(files, _)| {
                    let files = files.iter().map(|rel| photo(rel)).collect();
                    (MatchLevel::Resaved, files)
                })
                .collect(),
        );
        let picks = groups
            .iter()
            .enumerate()
            .map(|(id, (_, pick))| (id, pick.to_vec()))
            .collect();
        let on_disk: Vec<PathBuf> = on_disk
            .iter()
            .map(|rel| Path::new("/pictures").join(rel))
            .collect();
        build_plan(&report, &RuleSet::default(), &picks, &|path| {
            on_disk.iter().any(|other| key(other) == key(path))
        })
    }

    #[track_caller]
    fn renames(plan: &Plan, expected: &[(FileId, &str)]) {
        let renames: Vec<_> = plan
            .renames
            .iter()
            .map(|rename| (rename.file, rename.new_name.as_str()))
            .collect();
        assert_eq!(renames, expected);
    }

    #[test]
    fn the_design_sample_is_planned_as_drawn() {
        let report = design();
        let on_disk: HashSet<PathBuf> = report.files.iter().map(|f| f.path.clone()).collect();
        let plan = build_plan(&report, &RuleSet::default(), &Picks::new(), &|path| {
            on_disk.contains(path)
        });
        let moves: Vec<_> = plan.moves.iter().map(|m| (m.file, m.kept)).collect();
        assert_eq!(
            moves,
            [
                (1, 0),
                (2, 0),
                (6, 5),
                (7, 5),
                (8, 9),
                (11, 10),
                (12, 10),
                (14, 13),
                (16, 15),
                (18, 17),
            ]
        );
        assert_eq!(plan.bytes, 156_800_000);
        assert_eq!(plan.undecided, 1);
        renames(&plan, &[(0, "IMG_4410.HEIC"), (9, "tokyo-night.jpg")]);
        assert_eq!(
            Rule::ALL.map(|rule| plan.decided_by(rule)),
            [2, 1, 1, 1, 2, 0, 0]
        );
    }

    #[test]
    fn a_pick_settles_the_open_group_and_can_keep_several() {
        let report = design();
        let picks = Picks::from([(1, vec![4]), (0, vec![0, 1]), (2, vec![6, 7])]);
        let plan = build_plan(&report, &RuleSet::default(), &picks, NOTHING_ELSE);
        assert_eq!(plan.undecided, 0);
        assert!(plan.moves.contains(&PlannedMove { file: 3, kept: 4 }));
        assert!(plan.moves.contains(&PlannedMove { file: 5, kept: 6 }));
        assert!(
            plan.moves
                .iter()
                .all(|m| ![0, 1, 4, 6, 7].contains(&m.file))
        );
        renames(
            &plan,
            &[
                (0, "IMG_4410.HEIC"),
                (6, "DSC_0192.jpg"),
                (7, "DSC_0192.jpg"),
                (9, "tokyo-night.jpg"),
            ],
        );
    }

    #[test]
    fn tidying_can_be_off() {
        let rules = RuleSet {
            tidy_names: false,
            ..RuleSet::default()
        };
        let asked = |_: &Path| -> bool { panic!("nothing to look up") };
        let plan = build_plan(&design(), &rules, &Picks::new(), &asked);
        assert_eq!(plan.moves.len(), 10);
        renames(&plan, &[]);
    }

    #[test]
    fn a_plain_name_is_free_when_its_file_is_moved() {
        let plan = picked(&[(&["a (1).jpg", "A.JPG"], &[0])], &["a (1).jpg", "A.JPG"]);
        renames(&plan, &[(0, "a.jpg")]);
    }

    /// Two pages of one scan. The first is kept in another folder, and page 2 must not
    /// take its name.
    #[test]
    fn a_plain_name_of_another_picture_is_not_free() {
        let groups: [(&[&str], &[FileId]); 2] = [
            (&["Scans/Scan.jpg", "Sent/page 1.jpg"], &[1]),
            (&["Scans/Scan (2).jpg", "Sent/page 2.jpg"], &[2]),
        ];
        let plan = picked(&groups, &["Scans/Scan.jpg", "Scans/Scan (2).jpg"]);
        assert_eq!(plan.moves.len(), 2);
        renames(&plan, &[]);
    }

    #[test]
    fn nothing_is_renamed_in_a_group_that_stays_whole() {
        let plan = picked(&[(&["x/a (1).jpg", "a.jpg"], &[0, 1])], &[]);
        assert_eq!((plan.moves.len(), plan.undecided), (0, 0));
        renames(&plan, &[]);
    }

    #[test]
    fn a_group_with_a_file_that_is_not_there_is_left_alone() {
        let mut report = design();
        report.groups[2].files.push(usize::MAX);
        report.groups[7].files.push(report.files.len());
        for picks in [
            Picks::new(),
            Picks::from([(2, vec![5]), (7, vec![usize::MAX])]),
        ] {
            let plan = build_plan(&report, &RuleSet::default(), &picks, NOTHING_ELSE);
            assert_eq!(plan.undecided, 3);
            assert_eq!(plan.moves.len(), 7);
        }
    }

    #[test]
    fn a_plain_name_that_is_taken_stays_with_its_file() {
        // By a file no group has, whatever its case.
        let plan = picked(&[(&["a (1).jpg", "b.jpg"], &[0])], &["A.jpg"]);
        renames(&plan, &[]);
        // By a kept file.
        let plan = picked(
            &[(&["a (1).jpg", "b.jpg"], &[0]), (&["A.JPG", "c.jpg"], &[2])],
            &[],
        );
        renames(&plan, &[]);
        // In another folder it is no trouble.
        let plan = picked(&[(&["x/a (1).jpg", "a.jpg", "b.jpg"], &[0, 1])], &["a.jpg"]);
        renames(&plan, &[(0, "a.jpg")]);
    }

    #[test]
    fn two_files_that_want_one_name_both_keep_their_own() {
        let plan = picked(&[(&["a (1).jpg", "A - Copy.jpg", "b.jpg"], &[0, 1])], &[]);
        assert_eq!(plan.moves, [PlannedMove { file: 2, kept: 0 }]);
        renames(&plan, &[]);
        let plan = picked(
            &[
                (&["a (1).jpg", "x.jpg"], &[0]),
                (&["a (2).jpg", "y.jpg"], &[2]),
            ],
            &[],
        );
        renames(&plan, &[]);
    }

    #[test]
    fn a_numbered_series_keeps_its_numbers() {
        let plan = picked(
            &[(&["Holiday (12).jpg", "x.jpg"], &[0])],
            &["Holiday (12).jpg", "Holiday (13).jpg"],
        );
        renames(&plan, &[]);
        // The mark of a real copy still goes.
        let plan = picked(
            &[(&["Holiday (12) - Copy.jpg", "Holiday (12).jpg"], &[0])],
            &["Holiday (12).jpg", "Holiday (11).jpg"],
        );
        renames(&plan, &[(0, "Holiday (12).jpg")]);
        // Neighbours in the same group are the other copies.
        let plan = picked(
            &[(&["a (1).jpg", "a (2).jpg", "a.jpg"], &[0])],
            &["a (1).jpg", "a (2).jpg", "a.jpg"],
        );
        renames(&plan, &[(0, "a.jpg")]);
    }

    /// Earlier clean-ups leave gaps in a series.
    #[test]
    fn a_series_with_gaps_keeps_its_numbers() {
        let plan = picked(
            &[(&["Screenshot (12).png", "x.png"], &[0])],
            &["Screenshot (12).png", "Screenshot (9).png"],
        );
        renames(&plan, &[]);
    }

    /// `Desktop/Screenshot (12).png` got its number where its copy still is.
    #[test]
    fn a_number_that_came_with_the_file_stays() {
        let files = &["Desktop/Screenshot (12).png", "Shots/Screenshot (12).png"];
        let mut on_disk = files.to_vec();
        on_disk.push("Shots/Screenshot (11).png");
        renames(&picked(&[(files, &[0])], &on_disk), &[]);
        // Beside a copy of another name it says nothing.
        let files = &["Desktop/Screenshot (12).png", "Shots/x.png"];
        on_disk[1] = "Shots/x.png";
        renames(
            &picked(&[(files, &[0])], &on_disk),
            &[(0, "Screenshot.png")],
        );
    }

    /// Page 2 of a scan, with a smaller copy that was sent to someone as `Scan.jpg`.
    #[test]
    fn a_series_of_plain_numbers_keeps_them_too() {
        for number in ["_", "-", " ", "(", "["] {
            let end = match number {
                "(" => ")",
                "[" => "]",
                _ => "",
            };
            let page = |n: u32| format!("Scans/Scan{number}{n}{end}.jpg");
            let plan = picked(
                &[(&[&page(2), "Sent/Scan.jpg"], &[0])],
                &[&page(1), &page(2), &page(3)],
            );
            renames(&plan, &[]);
        }
    }

    /// Similar pictures are no copies of each other, so neither is `Cake 2` one of `Cake`.
    #[test]
    fn numbers_tell_similar_pictures_apart() {
        for name in ["Cake 2.jpg", "Cake (2).jpg"] {
            let plain = if name == "Cake 2.jpg" {
                "Cake.jpg"
            } else {
                "Cake (1).jpg"
            };
            let mut report = report(vec![(
                MatchLevel::Similar,
                vec![photo(name), photo(plain), photo("x.jpg")],
            )]);
            let on_disk: Vec<_> = report.files.iter().map(|file| key(&file.path)).collect();
            let picks = Picks::from([(0, vec![0])]);
            let plan = |report: &ScanReport| {
                build_plan(report, &RuleSet::default(), &picks, &|path| {
                    on_disk.contains(&key(path))
                })
            };
            renames(&plan(&report), &[]);
            report.groups[0].level = MatchLevel::Resaved;
            renames(&plan(&report), &[(0, "Cake.jpg")]);
        }
    }

    #[test]
    fn a_raw_file_and_its_jpeg_keep_one_name() {
        for (kept, other) in [
            ("DSC_1 (1).jpg", "DSC_1 (1).nef"),
            ("DSC_1 (1).nef", "DSC_1 (1).jpg"),
        ] {
            let plan = picked(&[(&[kept, "x.jpg"], &[0])], &[kept, other]);
            renames(&plan, &[]);
        }
        // Darktable and digiKam, and Google's export.
        for notes in ["DSC_1 (1).jpg.xmp", "DSC_1 (1).jpg.json"] {
            let plan = picked(&[(&["DSC_1 (1).jpg", "x.jpg"], &[0])], &[notes]);
            renames(&plan, &[]);
        }
    }

    #[test]
    fn a_name_shared_with_another_file_stays() {
        for companion in ["a (1).mov", "a (1).xmp"] {
            let plan = picked(&[(&["a (1).heic", "b.heic"], &[0])], &[companion]);
            renames(&plan, &[]);
        }
        let plan = picked(
            &[(&["a (1).heic", "b.heic"], &[0])],
            &["a (1).txt", "a.mov"],
        );
        renames(&plan, &[(0, "a.heic")]);
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn a_name_that_is_not_unicode_stays() {
        #[cfg(unix)]
        let name = std::os::unix::ffi::OsStringExt::from_vec(b"caf\xe9 (1).jpg".to_vec());
        #[cfg(windows)]
        let name = {
            let mut name = vec![0xd800];
            name.extend(" (1).jpg".encode_utf16());
            std::os::windows::ffi::OsStringExt::from_wide(&name)
        };
        let name: std::ffi::OsString = name;
        let mut odd = photo("a.jpg");
        odd.path = Path::new("/pictures").join(&name);
        odd.rel = name.into();
        let report = report(vec![(MatchLevel::Identical, vec![odd, photo("b.jpg")])]);
        let picks = Picks::from([(0, vec![0])]);
        let plan = build_plan(&report, &RuleSet::default(), &picks, NOTHING_ELSE);
        assert_eq!(plan.moves.len(), 1);
        renames(&plan, &[]);
    }

    #[test]
    fn a_file_in_two_groups_is_moved_only_when_neither_keeps_it() {
        let mut report = report(vec![(
            MatchLevel::Resaved,
            ["a.jpg", "b.jpg", "c.jpg", "d.jpg"].map(photo).to_vec(),
        )]);
        let group = |files: &[FileId]| Group {
            level: MatchLevel::Resaved,
            files: files.to_vec(),
        };
        report.groups = vec![group(&[0, 1, 3]), group(&[0, 2, 3])];
        let plan = |picks: Picks| build_plan(&report, &RuleSet::default(), &picks, NOTHING_ELSE);
        let kept_once = plan(Picks::from([(0, vec![0]), (1, vec![2])]));
        let files: Vec<_> = kept_once.moves.iter().map(|m| m.file).collect();
        assert_eq!(files, [1, 3]);
        let open_once = plan(Picks::from([(0, vec![1])]));
        assert!(open_once.moves.is_empty());
    }

    /// A made-up scan, rules and picks, with other files that are on disk too.
    #[derive(Debug)]
    struct Case {
        report: ScanReport,
        rules: RuleSet,
        picks: Picks,
        others: Vec<PathBuf>,
    }

    impl Case {
        fn on_disk(&self) -> HashSet<String> {
            let files = self.report.files.iter().map(|file| &file.path);
            files.chain(&self.others).map(|path| key(path)).collect()
        }

        fn plan(&self) -> Plan {
            let on_disk = self.on_disk();
            build_plan(&self.report, &self.rules, &self.picks, &|path| {
                on_disk.contains(&key(path))
            })
        }
    }

    /// Few folders and names, so that names clash all the time.
    fn any_path() -> impl Strategy<Value = PathBuf> {
        (
            prop::sample::select(vec!["", "x", "X/y", "Camera Roll"]),
            prop::sample::select(vec!["a", "A", "b", "IMG_1", "CON", "é"]),
            prop::sample::select(vec![
                "",
                "",
                " (1)",
                " (2)",
                " (3)",
                " - Copy",
                " - Kopie (2)",
                " - Copy (2) (1)",
                "_1",
                " 2",
                " copy",
                "-DESKTOP-7Q2KABC",
                " (2019)",
            ]),
            prop::sample::select(vec!["jpg", "JPG", "heic", "png", "mov"]),
        )
            .prop_map(|(folder, stem, mark, extension)| {
                Path::new(folder).join(format!("{stem}{mark}.{extension}"))
            })
    }

    fn any_file() -> impl Strategy<Value = MediaFile> {
        let side = || prop::option::weighted(0.8, prop::sample::select(vec![0_u32, 100, 200]));
        (
            any_path(),
            prop::sample::select(vec![0_u64, 97, 98, 100, 200, 1 << 40]),
            prop::option::of(prop::sample::select(vec![
                0_i64,
                1_700_000_000_000,
                1_710_000_000_000,
            ])),
            (side(), side(), any::<bool>(), any::<bool>(), any::<bool>()),
        )
            .prop_map(
                |(rel, size, modified_ms, (width, height, taken, camera, place))| MediaFile {
                    path: Path::new("/pictures").join(&rel),
                    format: Format::of(&rel).expect("a photo or video"),
                    rel,
                    size,
                    modified_ms,
                    info: MediaInfo {
                        width,
                        height,
                        duration_ms: None,
                        taken_ms: taken.then_some(1_700_000_000_000),
                        has_camera: camera,
                        has_location: place,
                    },
                },
            )
    }

    fn any_case() -> impl Strategy<Value = Case> {
        let level = prop::sample::select(vec![
            MatchLevel::Identical,
            MatchLevel::Resaved,
            MatchLevel::Resaved,
            MatchLevel::Similar,
        ]);
        let group = (level, prop::collection::vec(any_file(), 2..6));
        let picks =
            prop::collection::hash_map(0..6_usize, prop::collection::vec(0..24_usize, 0..4), 0..5);
        let rules = (
            Just(Rule::ALL.to_vec()).prop_shuffle(),
            0..=Rule::ALL.len(),
            prop::sample::subsequence(vec!["X", "x/y", "camera roll", ""], 0..3),
            prop::bool::weighted(0.9),
        )
            .prop_map(|(mut order, used, folders, tidy_names)| {
                order.truncate(used);
                RuleSet {
                    order,
                    preferred_folders: folders.into_iter().map(PathBuf::from).collect(),
                    tidy_names,
                }
            });
        (
            prop::collection::vec(group, 1..6),
            rules,
            picks,
            prop::collection::vec(any_path(), 0..6),
        )
            .prop_map(|(groups, rules, picks, others)| {
                // One path is one file, and a group has two files or more.
                let mut paths = HashSet::new();
                let groups = groups
                    .into_iter()
                    .map(|(level, mut files)| {
                        files.retain(|file| paths.insert(key(&file.path)));
                        (level, files)
                    })
                    .filter(|(_, files)| files.len() > 1)
                    .collect();
                Case {
                    report: report(groups),
                    rules,
                    picks,
                    others: others
                        .iter()
                        .map(|rel| Path::new("/pictures").join(rel))
                        .collect(),
                }
            })
    }

    proptest! {
        #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::with_cases(1500) })]

        #[test]
        fn a_file_of_every_group_stays_and_none_moves_twice(case in any_case()) {
            let plan = case.plan();
            let moving: HashSet<FileId> = plan.moves.iter().map(|m| m.file).collect();
            prop_assert_eq!(moving.len(), plan.moves.len());
            prop_assert_eq!(plan.outcomes.len(), case.report.groups.len());
            let mut expected = 0;
            for (id, (group, outcome)) in case.report.groups.iter().zip(&plan.outcomes).enumerate() {
                let staying: Vec<FileId> =
                    group.files.iter().copied().filter(|f| !moving.contains(f)).collect();
                prop_assert!(!staying.is_empty());
                let pick: Vec<FileId> = group.files.iter().copied()
                    .filter(|file| case.picks.get(&id).is_some_and(|pick| pick.contains(file)))
                    .collect();
                match outcome {
                    Outcome::Keep { files, by } => {
                        prop_assert_eq!(files, &staying);
                        for m in plan.moves.iter().filter(|m| group.files.contains(&m.file)) {
                            prop_assert_eq!(m.kept, files[0]);
                        }
                        prop_assert_eq!(*by == DecidedBy::You, !pick.is_empty());
                        if *by == DecidedBy::You {
                            prop_assert_eq!(files, &pick);
                        } else {
                            prop_assert_eq!(files.len(), 1);
                            prop_assert!(group.level != MatchLevel::Similar);
                        }
                        expected += group.files.len() - files.len();
                    }
                    Outcome::Undecided => {
                        prop_assert_eq!(&staying, &group.files);
                        prop_assert!(pick.is_empty());
                    }
                }
            }
            prop_assert_eq!(plan.moves.len(), expected);
            let bytes: u64 = plan.moves.iter().map(|m| case.report.files[m.file].size).sum();
            prop_assert_eq!(plan.bytes, bytes);
            let ruled: usize = Rule::ALL.iter().map(|&rule| plan.decided_by(rule)).sum();
            let you = plan.outcomes.iter()
                .filter(|o| matches!(o, Outcome::Keep { by: DecidedBy::You, .. }))
                .count();
            prop_assert_eq!(ruled + you + plan.undecided, plan.outcomes.len());
        }

        #[test]
        fn renames_never_meet_another_file(case in any_case()) {
            let plan = case.plan();
            prop_assert!(case.rules.tidy_names || plan.renames.is_empty());
            // Carried out in the order given, on a disk that compares names without case.
            let mut disk = case.on_disk();
            for m in &plan.moves {
                disk.remove(&key(&case.report.files[m.file].path));
            }
            for rename in &plan.renames {
                let path = &case.report.files[rename.file].path;
                let target = path.with_file_name(&rename.new_name);
                prop_assert_eq!(target.parent(), path.parent());
                prop_assert_eq!(target.extension(), path.extension());
                let group = case.report.groups.iter().find(|group| group.files.contains(&rename.file));
                let group = &group.expect("a renamed file is in a group").files;
                prop_assert!(plan.moves.iter().any(|m| group.contains(&m.file)));
                let taken = case.report.files.iter().enumerate()
                    .any(|(id, file)| !group.contains(&id) && key(&file.path) == key(&target));
                prop_assert!(!taken, "{} is another picture's", target.display());
                prop_assert!(disk.remove(&key(path)), "a file that is moved is not renamed");
                prop_assert!(disk.insert(key(&target)), "{} is taken", target.display());
                prop_assert!(key(Path::new(&target.file_stem().unwrap_or_default())) != "con");
            }
        }

        #[test]
        fn no_copy_known_to_be_better_is_moved_by_the_first_rule(case in any_case()) {
            let mut case = case;
            case.picks.clear();
            let known = |id: FileId| match case.rules.order.first() {
                Some(Rule::Resolution) => {
                    case.report.files[id].info.pixels().filter(|&p| p > 0).map(i128::from)
                }
                Some(Rule::Older) => {
                    case.report.files[id].modified_ms.filter(|&t| t > 0).map(|t| -i128::from(t))
                }
                _ => None,
            };
            for m in case.plan().moves {
                if let (Some(moved), Some(kept)) = (known(m.file), known(m.kept)) {
                    prop_assert!(moved <= kept);
                }
            }
        }

        #[test]
        fn no_order_makes_a_difference(case in any_case()) {
            let groups = case.report.groups.len();
            let mut turned = Case { report: case.report.clone(), picks: Picks::new(), rules: case.rules.clone(), others: case.others.clone() };
            turned.report.groups.reverse();
            for group in &mut turned.report.groups {
                group.files.reverse();
            }
            for (id, pick) in &case.picks {
                if let Some(id) = groups.checked_sub(id + 1) {
                    turned.picks.insert(id, pick.clone());
                }
            }
            let result = |plan: Plan| {
                let moves: HashSet<_> = plan.moves.iter().map(|m| m.file).collect();
                let renames: HashSet<_> =
                    plan.renames.into_iter().map(|r| (r.file, r.new_name)).collect();
                (moves, renames, plan.undecided)
            };
            prop_assert_eq!(result(turned.plan()), result(case.plan()));
        }
    }
}
