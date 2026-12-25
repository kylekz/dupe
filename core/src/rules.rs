//! The keep rules: asked in order, the first that separates the copies decides.

use std::{
    cmp::Reverse,
    path::{Component, Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use crate::{FileId, Format, Group, MatchLevel, MediaFile, MediaInfo, ScanReport, names};

/// A copy loses to a rule only when it is known to be worse than another one. What a
/// rule needs may be unknown for a copy (a header that could not be read, no usable
/// date): that copy stays in the running, and pushes no other one out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Rule {
    /// Most pixels. Unknown when the headers did not say.
    Resolution,
    /// Most of: date taken, camera, location. Unknown when nothing at all could be
    /// read from the headers.
    ///
    /// Dates and places also get into a file later: people add them to scans and
    /// exports, and converters write the day of the conversion. So between copies of
    /// different formats only the camera counts, and in one format a date and a place
    /// together do not beat a camera.
    Metadata,
    /// RAW, HEIC, PNG/TIFF/BMP, AVIF, JPEG, WebP, GIF. Videos always tie, and so do
    /// identical files: one of them has the wrong extension.
    Format,
    /// Most bytes, within 3 %, among the copies of one format: a JPEG made from a HEIC
    /// is larger and worse. The formats dupe has one name for, RAW and the rarer
    /// videos, are told apart by the extension here.
    ///
    /// Copies of several formats that are left after this rule could not be compared,
    /// and one may be far worse. [`Self::CleanName`] and [`Self::Older`] say nothing
    /// about that, so from here on they are passed over until one format is left.
    /// Identical files are as good as each other, and are not held up.
    Size,
    /// No copy mark ([`crate::names`]). When all have one, the fewest:
    /// `Holiday (12).jpg` wins over `Holiday (12) - Copy.jpg`.
    CleanName,
    /// The earliest of [`RuleSet::preferred_folders`] that holds the file. In none
    /// of them comes last.
    PreferredFolder,
    /// Earliest last write time. Unknown when it is before 2 January 1980: that is
    /// the date of an unset clock, or of a file unpacked from an archive without dates.
    Older,
}

impl Rule {
    pub const ALL: [Self; 7] = [
        Self::Resolution,
        Self::Metadata,
        Self::Format,
        Self::Size,
        Self::CleanName,
        Self::PreferredFolder,
        Self::Older,
    ];
}

/// The user's rules.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RuleSet {
    /// The rules in use, first asked first. No rule twice.
    pub order: Vec<Rule>,
    /// Folders relative to the scanned folder, best first. Each covers what is
    /// inside it. Compared without case; an empty path is the scanned folder itself.
    pub preferred_folders: Vec<PathBuf>,
    /// Drop the copy mark from the kept file's name when the plain name is free.
    pub tidy_names: bool,
}

impl Default for RuleSet {
    fn default() -> Self {
        Self {
            order: vec![
                Rule::Resolution,
                Rule::Metadata,
                Rule::Format,
                Rule::Size,
                Rule::CleanName,
            ],
            preferred_folders: Vec::new(),
            tidy_names: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DecidedBy {
    Rule(Rule),
    /// The user picked.
    You,
}

/// What happens to a group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// These stay (at least one, in the group's order), the others go to the trash folder.
    Keep { files: Vec<FileId>, by: DecidedBy },
    /// No rule told one copy from all others, or the group is only similar: nothing
    /// moves until the user picks.
    Undecided,
}

/// Decides `group`. `pick` is the user's own choice of files to keep, which
/// wins over every rule; an empty pick, or one with files of other groups only, is ignored.
/// Files of other groups in a pick do not count.
///
/// The order of the files in the group makes no difference. A group that names a file
/// the report does not have is [`Outcome::Undecided`], whatever the pick.
pub fn decide(
    report: &ScanReport,
    group: &Group,
    rules: &RuleSet,
    pick: Option<&[FileId]>,
) -> Outcome {
    if group.files.iter().any(|&file| file >= report.files.len()) {
        return Outcome::Undecided;
    }
    let picked: Vec<FileId> = group
        .files
        .iter()
        .copied()
        .filter(|file| pick.is_some_and(|pick| pick.contains(file)))
        .collect();
    if !picked.is_empty() {
        return Outcome::Keep {
            files: picked,
            by: DecidedBy::You,
        };
    }
    if group.level == MatchLevel::Similar {
        return Outcome::Undecided;
    }
    match ask(report, group, rules, |_, _| {}) {
        (files, Some(rule)) => Outcome::Keep {
            files,
            by: DecidedBy::Rule(rule),
        },
        (_, None) => Outcome::Undecided,
    }
}

/// Asks the rules in order: the copies left, and the rule that left only one.
/// `heard` gets each rule with what it did.
pub(crate) fn ask(
    report: &ScanReport,
    group: &Group,
    rules: &RuleSet,
    mut heard: impl FnMut(Rule, Turn),
) -> (Vec<FileId>, Option<Rule>) {
    let mut left = group.files.clone();
    let mut decided = None;
    let mut sized = false;
    for &rule in &rules.order {
        if decided.is_some() {
            heard(rule, Turn::NotNeeded);
            continue;
        }
        let not_compared =
            sized && group.level != MatchLevel::Identical && !one_format(report, &left);
        if not_compared && matches!(rule, Rule::CleanName | Rule::Older) {
            heard(rule, Turn::PassedOver);
            continue;
        }
        sized |= rule == Rule::Size;
        let before = left.len();
        left = best(report, group, rules, rule, &left);
        heard(
            rule,
            match left.len() {
                1 => Turn::Decided,
                now if now < before => Turn::Narrowed,
                _ => Turn::Tie,
            },
        );
        if left.len() == 1 {
            decided = Some(rule);
        }
    }
    (left, decided)
}

/// What a rule did in a group when its turn came.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Turn {
    /// It has nothing against any copy still in the running.
    Tie,
    /// Some copies lost to it, and more than one is left.
    Narrowed,
    /// It left one copy.
    Decided,
    /// The copies left are of formats that could not be compared: see [`Rule::Size`].
    PassedOver,
    /// A rule before it had decided, or no rule may decide this group.
    NotNeeded,
}

/// One rule of the order, for showing how a group was decided.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    pub rule: Rule,
    pub turn: Turn,
    /// The copies it has nothing against in the whole group, whether or not they were
    /// still in the running. All of them when it cannot tell them apart.
    pub best: Vec<FileId>,
}

/// What each rule in use makes of `group`, in order: what [`decide`] does without a pick.
pub fn steps(report: &ScanReport, group: &Group, rules: &RuleSet) -> Vec<Step> {
    if group.files.iter().any(|&file| file >= report.files.len()) {
        return Vec::new();
    }
    let mut steps = Vec::new();
    ask(report, group, rules, |rule, turn| {
        steps.push(Step {
            rule,
            turn: match group.level {
                MatchLevel::Similar => Turn::NotNeeded,
                _ => turn,
            },
            best: best(report, group, rules, rule, &group.files),
        });
    });
    steps
}

/// The copies of `left` that `rule` has nothing against: never none of them.
fn best(
    report: &ScanReport,
    group: &Group,
    rules: &RuleSet,
    rule: Rule,
    left: &[FileId],
) -> Vec<FileId> {
    let file = |id: FileId| &report.files[id];
    match rule {
        Rule::Resolution => highest(left, |id| {
            file(id).info.pixels().filter(|&pixels| pixels > 0)
        }),
        Rule::Format if group.level == MatchLevel::Identical => left.to_vec(),
        Rule::Format => highest(left, |id| quality(file(id).format)),
        Rule::Size => unbeaten(left, |a, b| {
            let (a, b) = (file(a), file(b));
            same_format(a, b) && u128::from(a.size) * 97 > u128::from(b.size) * 100
        }),
        Rule::Metadata => unbeaten(left, |a, b| {
            let (a, b) = (file(a), file(b));
            let unread = MediaInfo::default();
            if a.info == unread || b.info == unread {
                return false;
            }
            let (camera, other_camera) = (a.info.has_camera, b.info.has_camera);
            if same_format(a, b) {
                notes(&a.info) > notes(&b.info) && (camera || !other_camera)
            } else {
                camera && !other_camera
            }
        }),
        Rule::CleanName => {
            let names: Vec<String> = group.files.iter().map(|&id| file(id).name()).collect();
            let siblings = names::Stems::of(&names);
            highest(left, |id| {
                Some(Reverse(names::unmarked(&file(id).name(), &siblings).len()))
            })
        }
        Rule::PreferredFolder => highest(left, |id| {
            let place = rules
                .preferred_folders
                .iter()
                .position(|folder| holds(folder, file(id)));
            Some(Reverse(place.unwrap_or(usize::MAX)))
        }),
        Rule::Older => highest(left, |id| {
            file(id)
                .modified_ms
                .filter(|&time| time >= FIRST_REAL_DATE_MS)
                .map(Reverse)
        }),
    }
}

/// 2 January 1980 in UTC, which is past 1 January everywhere: zip files and FAT
/// drives write that day when they have no date.
const FIRST_REAL_DATE_MS: i64 = 315_619_200_000;

/// The files with the highest score, and those whose score is not known.
fn highest<T: Ord>(left: &[FileId], score: impl Fn(FileId) -> Option<T>) -> Vec<FileId> {
    let scores: Vec<Option<T>> = left.iter().map(|&id| score(id)).collect();
    let top = scores.iter().flatten().max();
    left.iter()
        .zip(&scores)
        .filter(|(_, score)| score.is_none() || score.as_ref() == top)
        .map(|(&id, _)| id)
        .collect()
}

/// The files that no other one beats.
fn unbeaten(left: &[FileId], beats: impl Fn(FileId, FileId) -> bool) -> Vec<FileId> {
    left.iter()
        .copied()
        .filter(|&id| !left.iter().any(|&other| beats(other, id)))
        .collect()
}

/// How much of what [`Rule::Metadata`] counts is recorded.
fn notes(info: &MediaInfo) -> u8 {
    u8::from(info.taken_ms.is_some()) + u8::from(info.has_camera) + u8::from(info.has_location)
}

fn one_format(report: &ScanReport, files: &[FileId]) -> bool {
    files
        .windows(2)
        .all(|pair| same_format(&report.files[pair[0]], &report.files[pair[1]]))
}

fn same_format(a: &MediaFile, b: &MediaFile) -> bool {
    let extension = |file: &MediaFile| {
        file.path
            .extension()
            .map(|extension| names::folded(&extension.to_string_lossy()))
    };
    a.format == b.format
        && match a.format {
            Format::Raw | Format::OtherVideo => extension(a) == extension(b),
            _ => true,
        }
}

/// How much of the picture a format keeps, or `None` for a video: its container says nothing.
fn quality(format: Format) -> Option<u8> {
    Some(match format {
        Format::Raw => 6,
        Format::Heic => 5,
        Format::Png | Format::Tiff | Format::Bmp => 4,
        Format::Avif => 3,
        Format::Jpeg => 2,
        Format::Webp => 1,
        Format::Gif => 0,
        Format::Mp4
        | Format::Mov
        | Format::Mkv
        | Format::Webm
        | Format::Avi
        | Format::OtherVideo => return None,
    })
}

/// Whether `file` is in `folder` or in a folder inside it.
pub(crate) fn holds(folder: &Path, file: &MediaFile) -> bool {
    let mut inside = file.folder().components();
    folder
        .components()
        .filter(|part| *part != Component::CurDir)
        .all(|part| {
            inside.next().is_some_and(|own| {
                names::same(
                    &part.as_os_str().to_string_lossy(),
                    &own.as_os_str().to_string_lossy(),
                )
            })
        })
}

/// The design's sample folder, for tests here and in [`crate::plan`].
#[cfg(test)]
pub(crate) mod sample {
    use std::path::Path;

    use crate::{Format, Group, MatchLevel, MediaFile, MediaInfo, ScanReport};

    /// Midnight UTC of a date after 2000, good enough to tell which is earlier.
    fn day(date: i64) -> i64 {
        let (year, month, day) = (date / 10_000, date / 100 % 100, date % 100);
        ((year - 1970) * 372 + (month - 1) * 31 + day) * 86_400_000
    }

    /// A file at `rel`, `size` in tenths of a megabyte.
    pub fn file(rel: &str, (w, h): (u32, u32), size: u64, date: i64, meta: bool) -> MediaFile {
        MediaFile {
            path: Path::new("/pictures").join(rel),
            rel: rel.into(),
            format: Format::of(Path::new(rel)).expect("a photo or video"),
            size: size * 100_000,
            modified_ms: Some(day(date)),
            info: MediaInfo {
                width: Some(w),
                height: Some(h),
                duration_ms: None,
                taken_ms: meta.then_some(day(date)),
                has_camera: meta,
                has_location: meta,
            },
        }
    }

    /// One group per item.
    pub fn report(groups: Vec<(MatchLevel, Vec<MediaFile>)>) -> ScanReport {
        let mut report = ScanReport {
            root: "/pictures".into(),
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

    pub fn design() -> ScanReport {
        use MatchLevel::{Identical, Resaved};
        let (large, small) = ((6000, 4000), (2048, 1536));
        report(vec![
            (
                Resaved,
                vec![
                    file(
                        "Camera Roll/IMG_4410 (1).HEIC",
                        (4032, 3024),
                        29,
                        20240817,
                        true,
                    ),
                    file("Downloads/IMG_4410.jpg", small, 11, 20240902, false),
                    file("Downloads/IMG_4410 - Copy.jpg", small, 11, 20240903, false),
                ],
            ),
            (
                Identical,
                vec![
                    file("Iceland 2023/DSC_0871.jpg", large, 126, 20230611, true),
                    file("To print/DSC_0871.jpg", large, 126, 20230611, true),
                ],
            ),
            (
                Identical,
                vec![
                    file("Iceland 2023/DSC_0192.jpg", large, 142, 20230614, true),
                    file("Iceland 2023/DSC_0192 (1).jpg", large, 142, 20230702, true),
                    file("Downloads/DSC_0192 (2).jpg", large, 142, 20231120, true),
                ],
            ),
            (
                Resaved,
                vec![
                    file("Shared/tokyo-night.jpg", (5184, 3456), 41, 20240330, true),
                    file(
                        "Downloads/tokyo-night (1).jpg",
                        (5184, 3456),
                        98,
                        20240328,
                        true,
                    ),
                ],
            ),
            (
                Resaved,
                vec![
                    file(
                        "Camera Roll/VID_20240817.mp4",
                        (3840, 2160),
                        3120,
                        20240817,
                        true,
                    ),
                    file(
                        "Downloads/VID_20240817_1.mp4",
                        (1280, 720),
                        240,
                        20240818,
                        true,
                    ),
                    file("WhatsApp/VID-WA0007.mp4", (848, 480), 61, 20240818, false),
                ],
            ),
            (
                Resaved,
                vec![
                    file("Exports/dunes_final.png", (3000, 2000), 112, 20220509, true),
                    file("Exports/dunes_final.webp", (3000, 2000), 9, 20220510, true),
                ],
            ),
            (
                Resaved,
                vec![
                    file("Camera Roll/IMG_2208.jpg", (4000, 3000), 52, 20240811, true),
                    file("Messages/IMG_2208.jpg", (4000, 3000), 51, 20240812, false),
                ],
            ),
            (
                Identical,
                vec![
                    file("Drone/clip_0031.mov", (1920, 1080), 860, 20230722, true),
                    file("Drone/clip_0031 (1).mov", (1920, 1080), 860, 20230722, true),
                ],
            ),
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::{
        sample::{design, file, report},
        *,
    };

    fn rules(order: &[Rule]) -> RuleSet {
        RuleSet {
            order: order.to_vec(),
            ..RuleSet::default()
        }
    }

    /// A 12 MP photo that ties with its like on every rule but the ones about names.
    fn photo(rel: &str) -> MediaFile {
        file(rel, (4000, 3000), 50, 20240817, true)
    }

    /// The outcome for one re-saved group.
    fn decided(files: Vec<MediaFile>, rules: &RuleSet) -> Outcome {
        let report = report(vec![(MatchLevel::Resaved, files)]);
        decide(&report, &report.groups[0], rules, None)
    }

    #[track_caller]
    fn wins(files: Vec<MediaFile>, rule: Rule, winner: FileId) {
        assert_eq!(decided(files, &rules(&[rule])), kept(winner, rule));
    }

    #[track_caller]
    fn ties(files: Vec<MediaFile>, rule: Rule) {
        assert_eq!(decided(files, &rules(&[rule])), Outcome::Undecided);
    }

    fn kept(file: FileId, rule: Rule) -> Outcome {
        Outcome::Keep {
            files: vec![file],
            by: DecidedBy::Rule(rule),
        }
    }

    #[test]
    fn the_design_sample_is_decided_as_drawn() {
        let report = design();
        let outcomes: Vec<Outcome> = report
            .groups
            .iter()
            .map(|group| decide(&report, group, &RuleSet::default(), None))
            .collect();
        assert_eq!(
            outcomes,
            [
                kept(0, Rule::Resolution),
                Outcome::Undecided,
                kept(5, Rule::CleanName),
                kept(9, Rule::Size),
                kept(10, Rule::Resolution),
                kept(13, Rule::Format),
                kept(15, Rule::Metadata),
                kept(17, Rule::CleanName),
            ]
        );
    }

    #[test]
    fn steps_tell_how_a_group_was_decided() {
        let report = design();
        let order = [
            Rule::Resolution,
            Rule::Format,
            Rule::Size,
            Rule::Metadata,
            Rule::CleanName,
        ];
        let of = |group: usize, rules: &RuleSet| -> Vec<(Turn, Vec<FileId>)> {
            let steps = steps(&report, &report.groups[group], rules);
            assert!(steps.iter().map(|step| step.rule).eq(rules.order.clone()));
            steps.into_iter().map(|s| (s.turn, s.best)).collect()
        };
        // A HEIC, its small JPEG and a copy of that.
        assert_eq!(
            of(0, &rules(&order)),
            [
                (Turn::Decided, vec![0]),
                (Turn::NotNeeded, vec![0]),
                (Turn::NotNeeded, vec![0, 1, 2]),
                (Turn::NotNeeded, vec![0]),
                (Turn::NotNeeded, vec![1]),
            ]
        );
        // Two files with nothing between them.
        for (turn, best) in of(1, &rules(&order)) {
            assert_eq!((turn, best), (Turn::Tie, vec![3, 4]));
        }
        // A PNG and its WebP: with no word on the format, the size says nothing
        // and the name must not.
        assert_eq!(
            of(5, &rules(&[Rule::Size, Rule::CleanName])),
            [(Turn::Tie, vec![13, 14]), (Turn::PassedOver, vec![13, 14])]
        );
        let mut similar = report.clone();
        similar.groups[0].level = MatchLevel::Similar;
        let steps = steps(&similar, &similar.groups[0], &rules(&order));
        assert!(steps.iter().all(|step| step.turn == Turn::NotNeeded));
        assert_eq!(steps[0].best, [0]);
    }

    #[test]
    fn a_rule_can_narrow_without_deciding() {
        let report = report(vec![(
            MatchLevel::Resaved,
            vec![
                photo("a.jpg"),
                photo("b.jpg"),
                file("c.jpg", (40, 30), 1, 20240817, true),
            ],
        )]);
        let steps = steps(&report, &report.groups[0], &rules(&[Rule::Resolution]));
        assert_eq!(steps[0].turn, Turn::Narrowed);
        assert_eq!(steps[0].best, [0, 1]);
    }

    #[test]
    fn the_first_rule_that_separates_decides() {
        let files = || {
            vec![
                file("a.jpg", (4000, 3000), 20, 20240101, false),
                file("b (1).jpg", (4000, 3000), 50, 20230101, true),
                file("c.jpg", (400, 300), 90, 20220101, true),
            ]
        };
        let order = [Rule::Resolution, Rule::CleanName, Rule::Size];
        assert_eq!(decided(files(), &rules(&order)), kept(0, Rule::CleanName));
        let order = [Rule::Resolution, Rule::Size, Rule::CleanName];
        assert_eq!(decided(files(), &rules(&order)), kept(1, Rule::Size));
        assert_eq!(
            decided(files(), &rules(&[Rule::Older])),
            kept(2, Rule::Older)
        );
        assert_eq!(decided(files(), &rules(&[])), Outcome::Undecided);
    }

    #[test]
    fn an_unknown_resolution_neither_wins_nor_loses() {
        let unknown = |rel| {
            let mut file = photo(rel);
            file.info.width = None;
            file
        };
        let small = || file("small.jpg", (400, 300), 50, 20240817, true);
        ties(vec![photo("a.jpg"), unknown("b.jpg")], Rule::Resolution);
        ties(vec![small(), unknown("b.jpg")], Rule::Resolution);
        ties(vec![unknown("a.jpg"), unknown("b.jpg")], Rule::Resolution);
        // It does not save the copy that is known to be smaller.
        let files = vec![small(), photo("a (1).jpg"), unknown("b.jpg")];
        let order = [Rule::Resolution, Rule::CleanName];
        assert_eq!(decided(files, &rules(&order)), kept(2, Rule::CleanName));
        // A damaged header can say 0.
        let mut zero = photo("b.jpg");
        zero.info.width = Some(0);
        ties(vec![small(), zero], Rule::Resolution);
    }

    #[test]
    fn formats_rank_as_documented() {
        let ranked = [
            "a.dng", "a.heic", "a.png", "a.avif", "a.jpg", "a.webp", "a.gif",
        ];
        for pair in ranked.windows(2) {
            wins(vec![photo(pair[1]), photo(pair[0])], Rule::Format, 1);
        }
        ties(
            vec![photo("a.png"), photo("a.tif"), photo("a.bmp")],
            Rule::Format,
        );
        ties(vec![photo("a.cr2"), photo("a.dng")], Rule::Format);
        ties(
            vec![photo("a.mp4"), photo("a.mov"), photo("a.avi")],
            Rule::Format,
        );
    }

    #[test]
    fn size_has_slack_and_only_compares_one_format() {
        let sized = |rel, size| file(rel, (4000, 3000), size, 20240817, true);
        wins(
            vec![sized("a.jpg", 969), sized("b.jpg", 1000)],
            Rule::Size,
            1,
        );
        ties(vec![sized("a.jpg", 970), sized("b.jpg", 1000)], Rule::Size);
        ties(vec![sized("a.heic", 20), sized("a.jpg", 60)], Rule::Size);
        wins(vec![sized("a.jpeg", 20), sized("a.JPG", 60)], Rule::Size, 1);
        // One name in dupe, two formats in truth.
        ties(vec![sized("a.wmv", 20), sized("a.mpg", 60)], Rule::Size);
        ties(vec![sized("a.cr2", 60), sized("a.dng", 20)], Rule::Size);
        wins(vec![sized("a.cr2", 60), sized("b.CR2", 20)], Rule::Size, 0);
        // The formats left count, not those of the whole group.
        let files = vec![
            sized("a.heic", 20),
            file("b.jpg", (400, 300), 1, 20240817, true),
            sized("c.heic", 30),
        ];
        let order = [Rule::Resolution, Rule::Size];
        assert_eq!(decided(files, &rules(&order)), kept(2, Rule::Size));
        let mut huge = sized("a.jpg", 1);
        huge.size = u64::MAX;
        wins(vec![sized("b.jpg", 1), huge], Rule::Size, 1);
    }

    #[test]
    fn metadata_counts_what_is_recorded() {
        let mut two = photo("a.jpg");
        two.info.has_location = false;
        let mut other_two = photo("b.jpg");
        other_two.info.has_camera = false;
        ties(vec![two.clone(), other_two], Rule::Metadata);
        wins(vec![two.clone(), photo("c.jpg")], Rule::Metadata, 1);
        // Only the camera itself writes its name.
        let mut camera = photo("a.jpg");
        (camera.info.taken_ms, camera.info.has_location) = (None, false);
        let mut added = photo("b.jpg");
        added.info.has_camera = false;
        ties(vec![camera, added], Rule::Metadata);
        // Read, and found to have none.
        let stripped = file("s.jpg", (4000, 3000), 50, 20240817, false);
        wins(vec![stripped, two.clone()], Rule::Metadata, 1);
        let mut unread = photo("u.jpg");
        unread.info = MediaInfo::default();
        ties(vec![unread, two], Rule::Metadata);
    }

    /// Dates and places are added to scans and exports later; a camera's name is not.
    #[test]
    fn between_formats_only_the_camera_counts() {
        let noted = |rel, taken: bool, camera, location| {
            let mut file = photo(rel);
            file.info.taken_ms = file.info.taken_ms.filter(|_| taken);
            file.info.has_camera = camera;
            file.info.has_location = location;
            file
        };
        let decided = |files| decided(files, &RuleSet::default());
        for place in [false, true] {
            let scans = vec![
                noted("scan.tif", false, false, false),
                noted("scan.jpg", true, false, place),
            ];
            assert_eq!(decided(scans), kept(0, Rule::Format));
        }
        let export = vec![
            noted("a.heic", true, true, false),
            noted("a.jpg", true, true, true),
        ];
        assert_eq!(decided(export), kept(0, Rule::Format));
        let made = vec![
            noted("a.jpg", true, true, false),
            noted("a.png", false, false, false),
        ];
        assert_eq!(decided(made), kept(0, Rule::Metadata));
    }

    /// Two files compare the same way whatever else is in the group.
    #[test]
    fn a_third_copy_does_not_change_how_two_compare() {
        let mut files = Vec::new();
        for extension in ["jpg", "png"] {
            for notes in 0..9_u8 {
                let mut file = photo(&format!("{notes}.{extension}"));
                file.size = [100, 98, 96][files.len() % 3];
                file.info.taken_ms = file.info.taken_ms.filter(|_| notes & 1 > 0);
                file.info.has_camera = notes & 2 > 0;
                file.info.has_location = notes & 4 > 0;
                if notes == 8 {
                    file.info = MediaInfo::default();
                }
                files.push(file);
            }
        }
        let count = files.len();
        let report = report(vec![(MatchLevel::Resaved, files)]);
        let group = &report.groups[0];
        for rule in Rule::ALL {
            let stays = |file, left: &[FileId]| {
                best(&report, group, &RuleSet::default(), rule, left).contains(&file)
            };
            for a in 0..count {
                for b in (0..count).filter(|b| *b != a) {
                    for c in (b + 1..count).filter(|c| *c != a) {
                        assert_eq!(
                            stays(a, &[a, b, c]),
                            stays(a, &[a, b]) && stays(a, &[a, c]),
                            "{rule:?}: {a} beside {b} and {c}"
                        );
                    }
                }
            }
        }
    }

    /// Converting a video writes the day of the conversion into the new file.
    #[test]
    fn a_date_alone_does_not_make_a_converted_video_the_original() {
        let clip = |rel, size, taken, camera| {
            let mut clip = file(rel, (1920, 1080), size, 20120704, false);
            clip.info.duration_ms = Some(60_000);
            clip.info.taken_ms = taken;
            clip.info.has_camera = camera;
            clip
        };
        let date = Some(1_700_000_000_000);
        for original in ["00012.MTS", "MVI_0012.AVI", "film.mpg", "film.mkv"] {
            let files = vec![
                clip(original, 1800, None, false),
                clip("converted.mp4", 250, date, false),
            ];
            assert_eq!(decided(files, &RuleSet::default()), Outcome::Undecided);
        }
        // What a converter does not write still counts, and so does a date in one format.
        let phone = clip("IMG_1.MOV", 900, date, true);
        wins(
            vec![phone, clip("a.mp4", 250, date, false)],
            Rule::Metadata,
            0,
        );
        wins(
            vec![
                clip("a.mp4", 250, None, false),
                clip("b.mp4", 250, date, false),
            ],
            Rule::Metadata,
            1,
        );
    }

    #[test]
    fn a_smaller_file_loses_to_its_own_format_whatever_else_is_there() {
        let clip = |rel, size| file(rel, (1920, 1080), size, 20240817, true);
        let files = vec![
            clip("Camera/VID_1.mp4", 1200),
            clip("Telegram/VID_1.mp4", 200),
            clip("Exports/VID_1.mov", 1200),
        ];
        let by = RuleSet {
            order: vec![Rule::Size, Rule::PreferredFolder],
            preferred_folders: vec!["Telegram".into(), "Exports".into()],
            ..RuleSet::default()
        };
        assert_eq!(decided(files, &by), kept(2, Rule::PreferredFolder));
    }

    /// The camera's file, and what was made from it with nothing noted inside.
    #[test]
    fn the_original_photo_wins_over_one_made_from_it() {
        for (made, size) in [("a.png", 190), ("a.avif", 4), ("Edited/a.jpg", 70)] {
            let files = vec![
                photo("Camera/a (1).jpg"),
                file(made, (4000, 3000), size, 20240901, false),
            ];
            assert_eq!(
                decided(files, &RuleSet::default()),
                kept(0, Rule::Metadata),
                "{made}"
            );
        }
        // An export with the same notes is the worse format.
        let files = vec![photo("a.jpg"), photo("a (1).heic")];
        assert_eq!(decided(files, &RuleSet::default()), kept(1, Rule::Format));
    }

    /// 300 MB from an old camera, and 30 MB that somebody made of it.
    #[test]
    fn a_name_or_a_date_does_not_settle_what_size_could_not() {
        let clips = || {
            vec![
                file("DCIM/MVI_2 (1).avi", (1280, 720), 3000, 20120704, false),
                file("Out/MVI_2.mp4", (1280, 720), 300, 20120703, false),
            ]
        };
        assert_eq!(decided(clips(), &RuleSet::default()), Outcome::Undecided);
        let order = [Rule::Size, Rule::Older, Rule::CleanName];
        assert_eq!(decided(clips(), &rules(&order)), Outcome::Undecided);
        let photos = vec![photo("a (1).heic"), photo("a.jpg")];
        assert_eq!(decided(photos, &rules(&order)), Outcome::Undecided);

        // A preferred folder is a wish, whatever is in it.
        let prefer = |folder: &str| RuleSet {
            order: vec![Rule::Size, Rule::PreferredFolder, Rule::CleanName],
            preferred_folders: vec![folder.into()],
            ..RuleSet::default()
        };
        assert_eq!(
            decided(clips(), &prefer("DCIM")),
            kept(0, Rule::PreferredFolder)
        );
        // Of what it leaves, all in one format, the names do decide.
        let mut files = clips();
        files.push(file("DCIM/MVI_2.avi", (1280, 720), 3000, 20120704, false));
        assert_eq!(decided(files, &prefer("DCIM")), kept(2, Rule::CleanName));

        // Nothing was left open when size was not asked, or not yet.
        for order in [&[Rule::CleanName][..], &[Rule::CleanName, Rule::Size]] {
            assert_eq!(decided(clips(), &rules(order)), kept(1, Rule::CleanName));
        }
        // Nor between files with the same bytes.
        let same = vec![photo("a (1).heic"), photo("a.jpg")];
        let report = report(vec![(MatchLevel::Identical, same)]);
        assert_eq!(
            decide(&report, &report.groups[0], &RuleSet::default(), None),
            kept(1, Rule::CleanName)
        );
    }

    #[test]
    fn a_group_with_a_file_that_is_not_there_is_left_alone() {
        let mut report = report(vec![(
            MatchLevel::Resaved,
            vec![photo("a.jpg"), photo("a (1).jpg")],
        )]);
        for missing in [2, usize::MAX] {
            report.groups[0].files = vec![0, 1, missing];
            for pick in [None, Some(&[0][..]), Some(&[missing])] {
                let outcome = decide(&report, &report.groups[0], &RuleSet::default(), pick);
                assert_eq!(outcome, Outcome::Undecided);
            }
        }
    }

    /// A JPEG that someone named `.heic` is not the better picture of the two.
    #[test]
    fn files_with_the_same_bytes_have_the_same_format() {
        let files = vec![photo("a.heic"), photo("a.jpg")];
        let report = report(vec![(MatchLevel::Identical, files)]);
        let outcome = decide(&report, &report.groups[0], &rules(&[Rule::Format]), None);
        assert_eq!(outcome, Outcome::Undecided);
    }

    #[test]
    fn clean_names_win() {
        wins(
            vec![photo("a - Copy.jpg"), photo("b/a.jpg")],
            Rule::CleanName,
            1,
        );
        wins(vec![photo("a_1.jpg"), photo("b/A.jpg")], Rule::CleanName, 1);
        ties(
            vec![photo("IMG_1.jpg"), photo("IMG_7.jpg")],
            Rule::CleanName,
        );
        ties(
            vec![photo("a (1).jpg"), photo("a - Copy.jpg")],
            Rule::CleanName,
        );
        wins(
            vec![photo("Holiday (12) - Copy.jpg"), photo("Holiday (12).jpg")],
            Rule::CleanName,
            1,
        );
        for conflict in [
            "a (Sam's conflicted copy 2024-08-17).jpg",
            "a-DESKTOP-7Q2KABC.jpg",
        ] {
            wins(vec![photo(conflict), photo("a.jpg")], Rule::CleanName, 1);
        }
        // The one name that says what the picture is.
        ties(
            vec![photo("passport copy.jpg"), photo("IMG-20240817-WA0007.jpg")],
            Rule::CleanName,
        );
    }

    #[test]
    fn preferred_folders_rank_in_order_and_cover_what_is_inside() {
        let prefer = |folders: &[&str]| RuleSet {
            order: vec![Rule::PreferredFolder],
            preferred_folders: folders.iter().map(PathBuf::from).collect(),
            ..RuleSet::default()
        };
        let files = || {
            vec![
                photo("Downloads/a.jpg"),
                photo("Drone/2023/a.jpg"),
                photo("Camera Roll/a.jpg"),
                photo("a.jpg"),
            ]
        };
        let by = |winner| kept(winner, Rule::PreferredFolder);
        assert_eq!(decided(files(), &prefer(&["Drone", "Camera Roll"])), by(1));
        assert_eq!(decided(files(), &prefer(&["Camera Roll", "Drone"])), by(2));
        assert_eq!(decided(files(), &prefer(&["camera roll"])), by(2));
        assert_eq!(decided(files(), &prefer(&["./Drone/2023"])), by(1));
        for folders in [
            &[][..],
            &["Iceland"],
            &["Drone/2022"],
            // Every file is in the scanned folder.
            &[""],
            // Not a folder of that name.
            &["Cam"],
        ] {
            assert_eq!(decided(files(), &prefer(folders)), Outcome::Undecided);
        }
    }

    #[test]
    fn a_missing_date_neither_wins_nor_loses() {
        let dated = |rel, modified_ms| MediaFile {
            modified_ms,
            ..photo(rel)
        };
        let (march, april) = (Some(1_709_251_200_000), Some(1_711_929_600_000));
        wins(
            vec![dated("a.jpg", april), dated("b.jpg", march)],
            Rule::Older,
            1,
        );
        ties(
            vec![dated("a.jpg", march), dated("b.jpg", march)],
            Rule::Older,
        );
        // None, 1970, 1980 and the start of Windows' own calendar.
        for nothing in [
            None,
            Some(0),
            Some(315_532_800_000),
            Some(-11_644_473_600_000),
        ] {
            ties(
                vec![dated("a.jpg", april), dated("b.jpg", nothing)],
                Rule::Older,
            );
        }
    }

    #[test]
    fn a_pick_wins_over_the_rules() {
        let report = design();
        let group = &report.groups[0];
        let decide = |pick: &[FileId]| decide(&report, group, &RuleSet::default(), Some(pick));
        let you = |files: &[FileId]| Outcome::Keep {
            files: files.to_vec(),
            by: DecidedBy::You,
        };
        assert_eq!(decide(&[1]), you(&[1]));
        assert_eq!(decide(&[2, 0]), you(&[0, 2]));
        assert_eq!(decide(&[1, 7]), you(&[1]));
        assert_eq!(decide(&[]), kept(0, Rule::Resolution));
        assert_eq!(decide(&[7]), kept(0, Rule::Resolution));
    }

    #[test]
    fn similar_photos_wait_for_the_user() {
        let mut report = design();
        report.groups[0].level = MatchLevel::Similar;
        let group = &report.groups[0];
        let rules = RuleSet::default();
        assert_eq!(decide(&report, group, &rules, None), Outcome::Undecided);
        assert_eq!(
            decide(&report, group, &rules, Some(&[1])),
            Outcome::Keep {
                files: vec![1],
                by: DecidedBy::You
            }
        );
    }
}
