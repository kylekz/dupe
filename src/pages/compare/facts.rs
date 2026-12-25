//! What the comparison says about copies and rules, in words.

use std::{path::PathBuf, rc::Rc};

use dupe_core::{
    FileId, Format, Group, GroupId, MatchLevel, MediaFile, MediaInfo, MediaKind, ScanReport, names,
    rules::{DecidedBy, Outcome, Rule, RuleSet, Step, Turn, decide, steps},
};
use nsh_core::prelude::*;

use crate::format;

/// One copy, as the page names it.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub id: FileId,
    pub name: SharedString,
    /// Its folder in the scanned one, as a person says it.
    pub folder: SharedString,
    /// Another copy has this name too, so the folder must tell them apart.
    pub namesake: bool,
    /// As shown, with a guess for a file whose headers did not say.
    pub size: Option<(u32, u32)>,
    pub duration_ms: Option<u64>,
    pub video: bool,
    pub format: &'static str,
}

impl Item {
    /// The line under its name: `4032 × 3024`, `1280 × 720, 0:42`.
    pub fn measures(&self) -> String {
        let mut parts = Vec::new();
        if let Some((w, h)) = self.size {
            parts.push(format::dimensions(w, h));
        }
        if let Some(ms) = self.duration_ms {
            parts.push(format::duration(ms));
        }
        if parts.is_empty() || self.namesake {
            parts.push(self.folder.to_string());
        }
        parts.join(", ")
    }

    /// Its name, and its folder where the name is not enough.
    pub fn full_name(&self) -> String {
        if self.namesake {
            format!("{} in {}", self.name, self.folder)
        } else {
            self.name.to_string()
        }
    }
}

/// A group in words.
#[derive(Debug, Clone, PartialEq)]
pub struct Facts {
    pub group: GroupId,
    /// The name without its copy mark or extension.
    pub title: SharedString,
    /// `Same picture, 3 copies`.
    pub what: SharedString,
    pub items: Rc<[Item]>,
}

impl Facts {
    pub fn of(report: &ScanReport, id: GroupId, rules: &RuleSet) -> Option<Self> {
        let group = report.groups.get(id)?;
        let (ids, files) = files(report, group, rules)?;
        let names: Vec<String> = files.iter().map(|f| f.name()).collect();
        let items = files
            .iter()
            .zip(&names)
            .zip(&ids)
            .map(|((file, name), &id)| {
                let same = |other: &&String| other.to_lowercase() == name.to_lowercase();
                Item {
                    id,
                    name: name.clone().into(),
                    folder: folder(report, file).into(),
                    namesake: names.iter().filter(same).count() > 1,
                    size: file.info.width.zip(file.info.height),
                    duration_ms: file.info.duration_ms,
                    video: file.kind() == MediaKind::Video,
                    format: file.format.label(),
                }
            })
            .collect();
        let kind = files.first()?.kind();
        let what = match (group.level, kind) {
            (MatchLevel::Identical, _) => "Identical",
            (MatchLevel::Resaved, MediaKind::Photo) => "Same picture",
            (MatchLevel::Resaved, MediaKind::Video) => "Same video",
            (MatchLevel::Similar, _) => "Similar shots",
        };
        let many = match group.level {
            MatchLevel::Similar => "files",
            _ => "copies",
        };
        let first = names.first()?;
        let siblings: Vec<&str> = names.iter().map(String::as_str).collect();
        let title = names::without_copy_mark(first, &siblings).unwrap_or(first.clone());
        Some(Self {
            group: id,
            title: stem(&title).to_owned().into(),
            what: format!("{what}, {} {many}", format::count(files.len())).into(),
            items,
        })
    }

    /// Names the copies by where they are now.
    pub fn name_as(&mut self, path_of: impl Fn(FileId) -> Option<PathBuf>) {
        let named = self.items.iter().map(|item| Item {
            name: path_of(item.id).map_or(item.name.clone(), |path| format::name(&path).into()),
            ..item.clone()
        });
        self.items = named.collect();
    }

    pub fn item(&self, id: FileId) -> Option<&Item> {
        self.items.iter().find(|item| item.id == id)
    }
}

/// The copies in the order the page has them: the report's, but with many the
/// one the rules keep comes first, so it is in view beside any other.
fn files<'a>(
    report: &'a ScanReport,
    group: &Group,
    rules: &RuleSet,
) -> Option<(Vec<FileId>, Vec<&'a MediaFile>)> {
    let mut ids = group.files.clone();
    if ids.len() > 3
        && let Some(choice) = choice(report, group, rules)
    {
        ids.sort_by_key(|id| *id != choice);
    }
    let files: Option<Vec<_>> = ids.iter().map(|id| report.files.get(*id)).collect();
    Some((ids, files?))
}

/// What the rules would keep, whatever the user picked.
fn choice(report: &ScanReport, group: &Group, rules: &RuleSet) -> Option<FileId> {
    match decide(report, group, rules, None) {
        Outcome::Keep { files, .. } => files.first().copied(),
        Outcome::Undecided => None,
    }
}

/// The folder of `file`, `Pictures` for one at the top of the scanned folder.
fn folder(report: &ScanReport, file: &MediaFile) -> String {
    match file.folder() {
        top if top.as_os_str().is_empty() => format::name(&report.root),
        folder => folder.display().to_string(),
    }
}

pub fn rule_name(rule: Rule) -> &'static str {
    match rule {
        Rule::Resolution => "Resolution",
        Rule::Metadata => "Metadata",
        Rule::Format => "Format",
        Rule::Size => "File size",
        Rule::CleanName => "Filename",
        Rule::PreferredFolder => "Preferred folder",
        Rule::Older => "Older file",
    }
}

/// [`rule_name`] in the narrow first column of the table.
fn short_name(rule: Rule) -> &'static str {
    match rule {
        Rule::PreferredFolder => "Your folders",
        rule => rule_name(rule),
    }
}

/// How a cell of the table looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Weight {
    /// It lost, or the row says nothing.
    Quiet,
    /// It lost to the row that decided.
    Plain,
    /// The best of its row.
    Best,
    /// The best of the row that decided.
    Winner,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Cell {
    pub text: SharedString,
    pub weight: Weight,
}

/// A row of the table: a rule, the folder or the date.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub label: SharedString,
    /// What the rule did, for a hint and for screen readers; none for a plain fact.
    pub turn: Option<SharedString>,
    /// The rule decided the group.
    pub decides: bool,
    pub cells: Vec<Cell>,
}

/// What the rules in use make of a group.
#[derive(Debug, Clone, PartialEq)]
pub struct Verdict {
    /// What the rules would keep, whatever the user picked.
    pub choice: Option<FileId>,
    pub rows: Vec<Row>,
    /// The table in a few sentences.
    pub explained: SharedString,
}

impl Verdict {
    pub fn of(report: &ScanReport, id: GroupId, rules: &RuleSet) -> Option<Self> {
        let group = report.groups.get(id)?;
        let (ids, files) = files(report, group, rules)?;
        let steps = steps(report, group, rules);
        let names: Vec<String> = files.iter().map(|f| f.name()).collect();
        let decided = steps.iter().position(|step| step.turn == Turn::Decided);
        let mut bold = false;
        let mut rows: Vec<Row> = steps
            .iter()
            .enumerate()
            .map(|(at, step)| {
                let tie = step.best.len() == group.files.len();
                let cells = files
                    .iter()
                    .zip(&ids)
                    .map(|(file, id)| {
                        let text = value(step.rule, file, &files, &names, rules);
                        // What is not known neither wins nor loses.
                        let best = !tie && step.best.contains(id) && text != UNKNOWN;
                        bold |= best;
                        let weight = match (step.turn == Turn::Decided, best) {
                            (true, true) => Weight::Winner,
                            (true, false) => Weight::Plain,
                            (false, true) => Weight::Best,
                            (false, false) => Weight::Quiet,
                        };
                        Cell {
                            text: text.into(),
                            weight,
                        }
                    })
                    .collect();
                Row {
                    label: format!("{}. {}", at + 1, short_name(step.rule)).into(),
                    turn: Some(turn(group, &steps, step)),
                    decides: step.turn == Turn::Decided,
                    cells,
                }
            })
            .collect();
        let fact = |label: &'static str, value: &dyn Fn(&MediaFile) -> String| Row {
            label: label.into(),
            turn: None,
            decides: false,
            cells: files
                .iter()
                .map(|file| Cell {
                    text: value(file).into(),
                    weight: Weight::Quiet,
                })
                .collect(),
        };
        rows.push(fact("Folder", &|file| folder(report, file)));
        let by_the_hour = |f: &&MediaFile| f.modified_ms.is_some_and(|ms| share_a_day(ms, &files));
        if !rules.order.contains(&Rule::Older) || files.iter().any(by_the_hour) {
            rows.push(fact("Date", &date));
        }
        Some(Self {
            choice: choice(report, group, rules),
            explained: explained(group, &files, &steps, decided, bold).into(),
            rows,
        })
    }
}

const UNKNOWN: &str = "Unknown";

fn date(file: &MediaFile) -> String {
    match file.modified_ms {
        Some(ms) => format::date(format::local(ms)),
        None => UNKNOWN.into(),
    }
}

/// What `rule` looks at in `file`.
fn value(
    rule: Rule,
    file: &MediaFile,
    files: &[&MediaFile],
    names: &[String],
    rules: &RuleSet,
) -> String {
    match rule {
        Rule::Resolution => match (file.info.width, file.info.height) {
            (Some(w), Some(h)) if w > 0 && h > 0 => format::dimensions(w, h),
            _ => UNKNOWN.into(),
        },
        Rule::Format => match (file.format, file.path.extension()) {
            // One name in dupe, many in truth.
            (Format::Raw | Format::OtherVideo, Some(extension)) => {
                extension.to_string_lossy().to_uppercase()
            }
            (format, _) => format.label().into(),
        },
        Rule::Size => format::bytes(file.size),
        Rule::Metadata => metadata(&file.info, files),
        Rule::CleanName => match mark(&file.name(), names) {
            Some(mark) => format!("Has “{mark}”"),
            None => "Clean".into(),
        },
        Rule::PreferredFolder => {
            let mut folders = rules.preferred_folders.iter();
            match folders.position(|folder| in_folder(file, folder)) {
                Some(at) if rules.preferred_folders.len() > 1 => format!("Choice {}", at + 1),
                Some(_) => "Preferred".into(),
                None => "Not listed".into(),
            }
        }
        Rule::Older => match file.modified_ms {
            Some(ms) => {
                let time = format::time(format::local(ms), false);
                match share_a_day(ms, files) {
                    // The row of dates below has the day.
                    true => time,
                    false => format::date(format::local(ms)),
                }
            }
            None => UNKNOWN.into(),
        },
    }
}

/// Another of `files` is of the day of `ms` and not of that moment: the day
/// alone would not show which is older.
fn share_a_day(ms: i64, files: &[&MediaFile]) -> bool {
    let day = |ms: i64| format::local(ms).div_euclid(86_400_000);
    let others = files.iter().filter_map(|f| f.modified_ms);
    others.filter(|o| *o != ms).any(|o| day(o) == day(ms))
}

/// As [`Rule::PreferredFolder`] compares: part by part, without case.
fn in_folder(file: &MediaFile, folder: &std::path::Path) -> bool {
    let mut own = file.folder().components();
    folder
        .components()
        .filter(|part| *part != std::path::Component::CurDir)
        .all(|part| {
            own.next().is_some_and(|own| {
                own.as_os_str().to_string_lossy().to_lowercase()
                    == part.as_os_str().to_string_lossy().to_lowercase()
            })
        })
}

/// What a copy records about how it was taken.
fn metadata(info: &MediaInfo, files: &[&MediaFile]) -> String {
    if *info == MediaInfo::default() {
        return UNKNOWN.into();
    }
    let known = [
        (info.taken_ms.is_some(), "date"),
        (info.has_camera, "camera"),
        (info.has_location, "place"),
    ];
    let has: Vec<_> = known.iter().filter(|k| k.0).map(|k| k.1).collect();
    match has.len() {
        3 => "Intact".into(),
        // Screenshots never had any, so nothing was taken out of them.
        0 if files.iter().all(|f| notes(&f.info) == 0) => "None".into(),
        0 => "Stripped".into(),
        _ => {
            let list = has.join(", ");
            let (first, rest) = list.split_at(1);
            format!("{}{rest}", first.to_uppercase())
        }
    }
}

fn notes(info: &MediaInfo) -> u8 {
    u8::from(info.taken_ms.is_some()) + u8::from(info.has_camera) + u8::from(info.has_location)
}

/// The copy mark of `name` as written: `(1)`, `- Copy`.
fn mark(name: &str, siblings: &[String]) -> Option<String> {
    let siblings: Vec<&str> = siblings.iter().map(String::as_str).collect();
    let plain = names::without_copy_mark(name, &siblings)?;
    let stem = stem(name);
    let mark = stem.strip_prefix(self::stem(&plain)).unwrap_or(stem);
    Some(mark.trim().to_owned())
}

/// A file's name without its extension.
fn stem(name: &str) -> &str {
    match name.rsplit_once('.') {
        Some((stem, _)) if !stem.is_empty() => stem,
        _ => name,
    }
}

/// What `step` did, for a hint.
fn turn(group: &Group, steps: &[Step], step: &Step) -> SharedString {
    if group.level == MatchLevel::Similar {
        return "Not asked: these are not copies.".into();
    }
    match step.turn {
        Turn::Decided => "This rule decides.".into(),
        Turn::Narrowed => "Rules out some copies.".into(),
        Turn::Tie => "Finds no difference that counts.".into(),
        Turn::PassedOver => "Not asked: the copies left have different formats.".into(),
        Turn::NotNeeded => {
            let by = steps.iter().find(|s| s.turn == Turn::Decided);
            let by = by.map_or("A rule before it", |s| rule_name(s.rule));
            format!("Not needed: {by} settles it.").into()
        }
    }
}

fn explained(
    group: &Group,
    files: &[&MediaFile],
    steps: &[Step],
    decided: Option<usize>,
    bold: bool,
) -> String {
    let mut said = Vec::new();
    let total = steps.len();
    if group.level == MatchLevel::Similar {
        said.push(
            "These are similar shots, not copies, so your rules leave the choice to you.".into(),
        );
    } else if total == 0 {
        said.push("No rule is in use, so nothing moves until you pick.".into());
    } else if let Some(at) = decided {
        let name = rule_name(steps[at].rule);
        said.push(match total - at - 1 {
            0 => format!("{name} settles it."),
            1 => format!("{name} settles it, so rule {total} isn’t needed."),
            _ => format!(
                "{name} settles it, so rules {} aren’t needed.",
                span(at + 2, total)
            ),
        });
        if at > 0 && steps[..at].iter().all(|step| step.turn == Turn::Tie) {
            said.push(match at {
                1 => "Rule 1 finds no difference.".into(),
                _ => format!("Rules {} find no difference.", span(1, at)),
            });
        }
    } else {
        said.push("Your rules don’t settle this one, so nothing moves until you pick.".into());
    }
    if bold {
        said.push("The best value in each row is bold.".into());
    }
    let formats = |file: &&MediaFile| file.format;
    let mixed = files.windows(2).any(|f| formats(&f[0]) != formats(&f[1]));
    if mixed && steps.iter().any(|step| step.rule == Rule::Size) {
        said.push("File size only counts between files of the same format.".into());
    }
    said.join(" ")
}

/// `2 and 3`, `2 to 5`.
fn span(from: usize, to: usize) -> String {
    let word = if to == from + 1 { "and" } else { "to" };
    format!("{from} {word} {to}")
}

/// The heading over the table.
pub fn heading(by: Option<DecidedBy>, kept: usize, total: usize, overruled: bool) -> String {
    match by {
        None => "Needs your pick".into(),
        Some(DecidedBy::Rule(rule)) => {
            let what = match rule {
                Rule::Resolution => "resolution",
                Rule::Metadata => "metadata",
                Rule::Format => "format",
                Rule::Size => "file size",
                Rule::CleanName => "filename",
                Rule::PreferredFolder => "folder",
                Rule::Older => "date",
            };
            format!("Kept for its {what}")
        }
        Some(DecidedBy::You) if kept == total => match total {
            2 => "Keeping both".into(),
            3 => "Keeping all three".into(),
            n => format!("Keeping all {}", format::count(n)),
        },
        Some(DecidedBy::You) if kept > 1 => {
            format!(
                "Keeping {} of {}",
                format::count(kept),
                format::count(total)
            )
        }
        Some(DecidedBy::You) if overruled => "Your pick overrules the rules".into(),
        Some(DecidedBy::You) => "Kept by your pick".into(),
    }
}

/// `Both`, `All three`, `All 12`.
pub fn all_of(total: usize) -> String {
    match total {
        2 => "Both".into(),
        3 => "All three".into(),
        n => format!("All {}", format::count(n)),
    }
}

/// How `file` compares with `other`, the copy that is kept or would be:
/// `Half the resolution, metadata stripped`. Empty when nothing sets them apart.
pub fn difference(file: &MediaFile, other: &MediaFile) -> String {
    let mut parts = Vec::new();
    if let (Some(own), Some(theirs)) = (file.info.pixels(), other.info.pixels())
        && own > 0
        && theirs > 0
    {
        let side = (own as f64 / theirs as f64).sqrt();
        match side {
            0.45..0.55 => parts.push("half the resolution"),
            ..0.98 => parts.push("lower resolution"),
            1.02.. => parts.push("higher resolution"),
            _ => {}
        }
    }
    let unread = |file: &MediaFile| file.info == MediaInfo::default();
    if !unread(file) && !unread(other) {
        match (notes(&file.info), notes(&other.info)) {
            (0, 1..) => parts.push("metadata stripped"),
            (own, theirs) if own < theirs => parts.push("less metadata"),
            (own, theirs) if own > theirs => parts.push("more metadata"),
            _ => {}
        }
    }
    if file.format == other.format {
        let (own, theirs) = (u128::from(file.size), u128::from(other.size));
        if own * 100 < theirs * 97 && parts.is_empty() {
            parts.push("smaller file");
        } else if own * 97 > theirs * 100 && parts.is_empty() {
            parts.push("larger file");
        }
    }
    let mut text = parts.join(", ");
    if text.is_empty() && file.format != other.format {
        text = format!(
            "{} instead of {}",
            file.format.label(),
            other.format.label()
        );
    }
    match text.char_indices().nth(1) {
        Some((end, _)) => format!("{}{}", text[..end].to_uppercase(), &text[end..]),
        None => text,
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    fn file(rel: &str, (w, h): (u32, u32), kb: u64, intact: bool) -> MediaFile {
        MediaFile {
            path: Path::new("/p").join(rel),
            rel: rel.into(),
            format: Format::of(Path::new(rel)).unwrap(),
            size: kb * 1024,
            modified_ms: Some(1_723_852_800_000),
            info: MediaInfo {
                width: Some(w),
                height: Some(h),
                duration_ms: None,
                taken_ms: intact.then_some(0),
                has_camera: intact,
                has_location: intact,
            },
        }
    }

    fn report(level: MatchLevel, files: Vec<MediaFile>) -> ScanReport {
        ScanReport {
            root: "/p".into(),
            groups: vec![Group {
                level,
                files: (0..files.len()).collect(),
            }],
            files,
            ..ScanReport::default()
        }
    }

    fn design() -> ScanReport {
        report(
            MatchLevel::Resaved,
            vec![
                file("Camera Roll/IMG_4410 (1).HEIC", (4032, 3024), 2970, true),
                file("Downloads/IMG_4410.jpg", (2048, 1536), 1126, false),
                file("Downloads/IMG_4410 - Copy.jpg", (2048, 1536), 1126, false),
            ],
        )
    }

    fn rules(order: &[Rule]) -> RuleSet {
        RuleSet {
            order: order.to_vec(),
            ..RuleSet::default()
        }
    }

    #[test]
    fn the_table_of_the_design() {
        let order = [
            Rule::Resolution,
            Rule::Format,
            Rule::Size,
            Rule::Metadata,
            Rule::CleanName,
        ];
        let verdict = Verdict::of(&design(), 0, &rules(&order)).unwrap();
        assert_eq!(verdict.choice, Some(0));
        let shown: Vec<(String, Vec<(String, Weight)>)> = verdict
            .rows
            .iter()
            .map(|row| {
                let cells = row.cells.iter().map(|c| (c.text.to_string(), c.weight));
                (row.label.to_string(), cells.collect())
            })
            .collect();
        use Weight::{Best, Plain, Quiet, Winner};
        let row = |label: &str, cells: [(&str, Weight); 3]| {
            (
                label.to_owned(),
                cells.map(|(t, w)| (t.to_owned(), w)).to_vec(),
            )
        };
        assert_eq!(
            shown,
            [
                row(
                    "1. Resolution",
                    [
                        ("4032 × 3024", Winner),
                        ("2048 × 1536", Plain),
                        ("2048 × 1536", Plain)
                    ]
                ),
                row(
                    "2. Format",
                    [("HEIC", Best), ("JPEG", Quiet), ("JPEG", Quiet)]
                ),
                row(
                    "3. File size",
                    [("2.9 MB", Quiet), ("1.1 MB", Quiet), ("1.1 MB", Quiet)]
                ),
                row(
                    "4. Metadata",
                    [("Intact", Best), ("Stripped", Quiet), ("Stripped", Quiet)]
                ),
                row(
                    "5. Filename",
                    [
                        ("Has “(1)”", Quiet),
                        ("Clean", Best),
                        ("Has “- Copy”", Quiet)
                    ]
                ),
                row(
                    "Folder",
                    [
                        ("Camera Roll", Quiet),
                        ("Downloads", Quiet),
                        ("Downloads", Quiet)
                    ]
                ),
                row("Date", [("17 Aug 2024", Quiet); 3]),
            ]
        );
        assert_eq!(
            &*verdict.explained,
            "Resolution settles it, so rules 2 to 5 aren’t needed. The best value in each row is bold. File size only counts between files of the same format."
        );
    }

    #[test]
    fn a_tie_and_a_similar_group_wait_for_the_user() {
        let files = || {
            vec![
                file("Iceland/a.jpg", (400, 300), 10, true),
                file("a.jpg", (400, 300), 10, true),
            ]
        };
        let tie = report(MatchLevel::Identical, files());
        let verdict = Verdict::of(&tie, 0, &RuleSet::default()).unwrap();
        assert_eq!(verdict.choice, None);
        assert_eq!(
            &*verdict.explained,
            "Your rules don’t settle this one, so nothing moves until you pick."
        );
        let facts = Facts::of(&design(), 0, &RuleSet::default()).unwrap();
        assert_eq!(&*facts.title, "IMG_4410");
        assert_eq!(&*facts.what, "Same picture, 3 copies");
        let facts = Facts::of(&tie, 0, &RuleSet::default()).unwrap();
        assert_eq!(facts.items[0].full_name(), "a.jpg in Iceland");
        assert_eq!(facts.items[1].measures(), "400 × 300, p");

        let mut files = files();
        files[1].info.width = Some(4000);
        let similar = report(MatchLevel::Similar, files);
        let verdict = Verdict::of(&similar, 0, &RuleSet::default()).unwrap();
        assert_eq!(verdict.choice, None);
        assert!(verdict.explained.starts_with("These are similar shots"));
        assert_eq!(verdict.rows[0].cells[1].weight, Weight::Best);
    }

    #[test]
    fn a_later_rule_says_what_came_before_and_after_it() {
        let files = vec![
            file("a.jpg", (400, 300), 10, true),
            file("a (1).jpg", (400, 300), 10, true),
        ];
        let explained = |order: &[Rule]| {
            let report = report(MatchLevel::Identical, files.clone());
            let verdict = Verdict::of(&report, 0, &rules(order)).unwrap();
            verdict.explained.to_string()
        };
        assert_eq!(
            explained(&[Rule::Resolution, Rule::CleanName]),
            "Filename settles it. Rule 1 finds no difference. The best value in each row is bold."
        );
        assert_eq!(
            explained(&[Rule::Resolution, Rule::Size, Rule::CleanName, Rule::Older]),
            "Filename settles it, so rule 4 isn’t needed. Rules 1 and 2 find no difference. The best value in each row is bold."
        );
    }

    #[test]
    fn what_is_not_known_is_never_bold() {
        let mut files = vec![
            file("a.jpg", (400, 300), 10, true),
            file("b.jpg", (40, 30), 10, true),
            file("c.jpg", (40, 30), 10, true),
        ];
        files[2].info = MediaInfo::default();
        let report = report(MatchLevel::Resaved, files);
        let order = [Rule::Resolution, Rule::Metadata];
        let verdict = Verdict::of(&report, 0, &rules(&order)).unwrap();
        assert_eq!(&*verdict.rows[0].cells[2].text, UNKNOWN);
        assert_eq!(verdict.rows[0].cells[2].weight, Weight::Quiet);
        assert_eq!(verdict.rows[0].cells[0].weight, Weight::Best);
        assert_eq!(&*verdict.rows[1].cells[2].text, UNKNOWN);
    }

    #[test]
    fn copies_of_one_day_are_told_apart_by_the_hour() {
        let mut files = vec![
            file("a.jpg", (400, 300), 10, true),
            file("b.jpg", (400, 300), 10, true),
        ];
        files[1].modified_ms = files[1].modified_ms.map(|ms| ms + 60_000);
        let older = rules(&[Rule::Older]);
        let shown = |files: &[MediaFile]| -> Vec<(String, String)> {
            let report = report(MatchLevel::Identical, files.to_vec());
            let verdict = Verdict::of(&report, 0, &older).unwrap();
            let row = |r: &Row| (r.label.to_string(), r.cells[0].text.to_string());
            verdict.rows.iter().map(row).collect()
        };
        let rows = shown(&files);
        assert!(rows[0].1.contains(':'), "{rows:?}");
        assert_eq!(rows[2].0, "Date");
        files[1].modified_ms = Some(0);
        let rows = shown(&files);
        assert!(rows[0].1.contains("Aug 2024"), "{rows:?}");
        assert_eq!(rows.len(), 2);
    }

    #[test]
    fn with_many_copies_the_rules_choice_comes_first() {
        let sized = |name: &str, w| file(name, (w, 100), 10, true);
        let mut files = vec![
            sized("a.jpg", 100),
            sized("b.jpg", 200),
            sized("c.jpg", 300),
        ];
        let ids = |report: &ScanReport| -> Vec<FileId> {
            let facts = Facts::of(report, 0, &RuleSet::default()).unwrap();
            facts.items.iter().map(|item| item.id).collect()
        };
        assert_eq!(ids(&report(MatchLevel::Resaved, files.clone())), [0, 1, 2]);
        files.push(sized("d.jpg", 400));
        let report = report(MatchLevel::Resaved, files);
        assert_eq!(ids(&report), [3, 0, 1, 2]);
        let verdict = Verdict::of(&report, 0, &RuleSet::default()).unwrap();
        assert_eq!(&*verdict.rows[0].cells[0].text, "400 × 100");
        assert_eq!(verdict.rows[0].cells[0].weight, Weight::Winner);
    }

    #[test]
    fn differences_in_a_few_words() {
        let best = file("a.heic", (4032, 3024), 2970, true);
        let of = |file: MediaFile| difference(&file, &best);
        assert_eq!(
            of(file("a.jpg", (2048, 1536), 1126, false)),
            "Half the resolution, metadata stripped"
        );
        assert_eq!(
            of(file("a.jpg", (4032, 3024), 9000, true)),
            "JPEG instead of HEIC"
        );
        assert_eq!(of(file("b.heic", (4032, 3024), 900, true)), "Smaller file");
        assert_eq!(of(best.clone()), "");
        let mut dated = file("a.png", (4032, 3024), 9000, false);
        dated.info.taken_ms = Some(1);
        assert_eq!(of(dated), "Less metadata");
    }

    #[test]
    fn headings_follow_what_is_kept() {
        let you = Some(DecidedBy::You);
        assert_eq!(heading(None, 0, 2, false), "Needs your pick");
        assert_eq!(
            heading(Some(DecidedBy::Rule(Rule::Resolution)), 1, 3, false),
            "Kept for its resolution"
        );
        assert_eq!(heading(you, 1, 3, true), "Your pick overrules the rules");
        assert_eq!(heading(you, 1, 2, false), "Kept by your pick");
        assert_eq!(heading(you, 2, 2, false), "Keeping both");
        assert_eq!(heading(you, 3, 3, true), "Keeping all three");
        assert_eq!(heading(you, 2, 30, true), "Keeping 2 of 30");
        assert_eq!(all_of(30), "All 30");
    }
}
