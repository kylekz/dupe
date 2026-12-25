//! The clean-ups as one long list of rows, so thousands of files scroll as
//! ten do, and what each row says.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

use dupe_core::trash::{Batch, Entry, EntryState, Renamed, TrashPlace};
use nsh_core::prelude::*;

use crate::{
    format,
    store::{Returned, Shared, Stayed, place_label},
};

/// A row of the page. The numbers are places in [`Listing`]'s data.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Row {
    /// A clean-up's time and folder.
    Heading { section: usize },
    /// Something the last restore left to explain, above the table.
    Note { section: usize, note: usize },
    /// The names of the columns.
    Columns { section: usize },
    File {
        section: usize,
        entry: usize,
        last: bool,
    },
    /// Nothing of the clean-up is left here.
    AllBack { section: usize },
}

/// Where a row is in its card, for the corners.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Corners {
    pub top: bool,
    pub bottom: bool,
}

/// Why something is not where the user would look for it.
#[derive(Debug, Clone, PartialEq)]
pub struct Note {
    pub text: String,
    /// The file it is about, to show it.
    pub show: Option<PathBuf>,
}

/// One clean-up: what is left of it, and what the last restore did to it.
#[derive(Debug, Clone, PartialEq)]
struct Section {
    batch: Option<usize>,
    when_ms: i64,
    root: PathBuf,
    /// `IMG_4410.jpg is back in Downloads`.
    message: String,
    notes: Vec<Note>,
}

/// Everything the page lists.
#[derive(Debug, Clone, PartialEq)]
pub struct Listing {
    batches: Shared<Vec<Batch>>,
    sections: Vec<Section>,
    pub rows: Vec<Row>,
    /// Why files are still here, by where they are.
    reasons: HashMap<PathBuf, SharedString>,
}

/// A file's row in words.
#[derive(Debug, Clone, PartialEq)]
pub struct File {
    pub batch: String,
    pub entry: Entry,
    pub name: String,
    pub from: String,
    pub kept: String,
    pub why: Option<SharedString>,
}

impl Listing {
    /// `batches` and `returned` are both newest first.
    pub fn new(batches: Shared<Vec<Batch>>, returned: &[Returned]) -> Self {
        let is_left = |entry: &&Entry| entry.state == EntryState::InTrash;
        let mut told: HashMap<&str, &Returned> =
            returned.iter().map(|r| (r.batch.as_str(), r)).collect();
        let mut sections: Vec<Section> = Vec::new();
        for (at, batch) in batches.iter().enumerate() {
            if !batch.entries.iter().any(|e| is_left(&e)) {
                continue;
            }
            let returned = told.remove(batch.id.as_str());
            let left = batch.entries.iter().filter(is_left).map(|e| &e.trashed);
            sections.push(Section {
                batch: Some(at),
                when_ms: batch.when_ms,
                root: batch.root.clone(),
                message: returned.map(message).unwrap_or_default(),
                notes: returned.map_or(Vec::new(), |r| notes(r, &left.collect())),
            });
        }
        // Clean-ups with nothing left still tell how it went.
        sections.extend(told.into_values().map(|returned| Section {
            batch: None,
            when_ms: returned.when_ms,
            root: returned.root.clone(),
            message: String::new(),
            notes: notes(returned, &HashSet::new()),
        }));
        sections.sort_by_key(|section| std::cmp::Reverse(section.when_ms));

        let mut rows = Vec::new();
        for (section, data) in sections.iter().enumerate() {
            rows.push(Row::Heading { section });
            rows.extend((0..data.notes.len()).map(|note| Row::Note { section, note }));
            let Some(batch) = data.batch else {
                if data.notes.is_empty() {
                    rows.push(Row::AllBack { section });
                }
                continue;
            };
            rows.push(Row::Columns { section });
            let entries = batches[batch].entries.iter().enumerate();
            let start = rows.len();
            rows.extend(
                entries
                    .filter(|(_, e)| is_left(e))
                    .map(|(entry, _)| Row::File {
                        section,
                        entry,
                        last: false,
                    }),
            );
            if let Some(Row::File { last, .. }) = rows[start..].last_mut() {
                *last = true;
            }
        }
        let stayed = returned.iter().flat_map(|r| &r.stayed);
        Self {
            reasons: stayed.map(|s| (s.trashed.clone(), s.why.clone())).collect(),
            batches,
            sections,
            rows,
        }
    }

    pub fn row(&self, at: usize) -> Option<&Row> {
        self.rows.get(at)
    }

    /// What stays the same of a row when others come and go.
    pub fn key(&self, at: usize) -> (u8, i64, Option<&Path>) {
        let when = |section: usize| self.sections[section].when_ms;
        match self.rows.get(at) {
            Some(Row::Heading { section }) => (0, when(*section), None),
            Some(Row::Note { section, note }) => (4 + (*note).min(200) as u8, when(*section), None),
            Some(Row::Columns { section }) => (1, when(*section), None),
            Some(Row::AllBack { section }) => (2, when(*section), None),
            Some(Row::File { section, entry, .. }) => (
                3,
                when(*section),
                self.entry(*section, *entry).map(|e| e.trashed.as_path()),
            ),
            None => (u8::MAX, 0, None),
        }
    }

    pub fn corners(&self, at: usize) -> Corners {
        match self.rows.get(at) {
            Some(Row::File { last, .. }) => Corners {
                top: false,
                bottom: *last,
            },
            Some(Row::Note { section, note }) => Corners {
                top: *note == 0,
                bottom: note + 1 == self.sections[*section].notes.len(),
            },
            _ => Corners {
                top: true,
                bottom: false,
            },
        }
    }

    pub fn batch(&self, section: usize) -> Option<&Batch> {
        self.batches.get(self.sections.get(section)?.batch?)
    }

    fn entry(&self, section: usize, entry: usize) -> Option<&Entry> {
        self.batch(section)?.entries.get(entry)
    }

    pub fn when_ms(&self, section: usize) -> i64 {
        self.sections.get(section).map_or(0, |s| s.when_ms)
    }

    /// `from ~/Pictures`, and with several clean-ups where to: `from
    /// ~/Pictures to !trash next to each file`.
    pub fn from(&self, section: usize) -> String {
        let Some(root) = self.sections.get(section).map(|s| &s.root) else {
            return String::new();
        };
        let from = format!("from {}", format::path(root));
        match self.batch(section) {
            Some(batch) if self.has_many() => {
                format!("{from} to {}", place_label(&batch.root, &batch.place))
            }
            _ => from,
        }
    }

    pub fn message(&self, section: usize) -> String {
        let section = self.sections.get(section);
        section.map_or(String::new(), |s| s.message.clone())
    }

    pub fn note(&self, section: usize, note: usize) -> Option<&Note> {
        self.sections.get(section)?.notes.get(note)
    }

    pub fn file(&self, section: usize, entry: usize) -> Option<File> {
        let batch = self.batch(section)?;
        let entry = batch.entries.get(entry)?;
        Some(File {
            batch: batch.id.clone(),
            name: format::name(&entry.original),
            from: folder(&entry.original, &batch.root),
            kept: kept_instead(batch, entry),
            why: self.reasons.get(&entry.trashed).cloned(),
            entry: entry.clone(),
        })
    }

    /// Files of more than one clean-up are here, so each has buttons of its own.
    pub fn has_many(&self) -> bool {
        self.sections.iter().filter(|s| s.batch.is_some()).count() > 1
    }
}

/// The folder a clean-up's files are in: the first one, when each file's is beside it.
pub fn trash_folder(batch: &Batch) -> Option<PathBuf> {
    match &batch.place {
        TrashPlace::InScanned { name } => Some(batch.root.join(name)),
        TrashPlace::NextToFile { .. } => {
            Some(batch.entries.first()?.trashed.parent()?.to_path_buf())
        }
        TrashPlace::Folder { path } => Some(path.clone()),
    }
}

/// `path`'s folder in the scanned one: `Downloads`, or the scanned folder's name at its top.
fn folder(path: &Path, root: &Path) -> String {
    let Some(folder) = path.parent() else {
        return format::path(path);
    };
    match folder.strip_prefix(root) {
        Ok(rel) if rel.as_os_str().is_empty() => format::name(root),
        Ok(rel) => rel.display().to_string(),
        Err(_) => format::path(folder),
    }
}

/// The copy that stayed, under its name now; with its folder when it has the
/// same name as the file that went.
fn kept_instead(batch: &Batch, entry: &Entry) -> String {
    let renamed = batch.renamed.iter().find(|r| r.from == entry.kept);
    let kept = renamed.map_or(&entry.kept, |r| &r.to);
    let name = format::name(kept);
    if name.to_lowercase() == format::name(&entry.original).to_lowercase() {
        format!("{name} in {}", folder(kept, &batch.root))
    } else {
        name
    }
}

/// What came back, in a line beside the heading.
fn message(returned: &Returned) -> String {
    match &returned.back[..] {
        [] => String::new(),
        [one] => format!(
            "{} is back in {}",
            format::name(one),
            folder(one, &returned.root)
        ),
        many => format!("{} are back", format::plural(many.len(), "file")),
    }
}

/// What needs a row of its own: files under another name, and files that are
/// neither back nor in the table (`left`).
fn notes(returned: &Returned, left: &HashSet<&PathBuf>) -> Vec<Note> {
    let elsewhere = |Renamed { from, to }: &Renamed| Note {
        text: format!(
            "{} came back to {} as {}, because another file has its name now.",
            format::name(from),
            folder(to, &returned.root),
            format::name(to)
        ),
        show: Some(to.clone()),
    };
    let missing = |stayed: &Stayed| Note {
        text: format!(
            "{} did not come back. {}",
            format::name(&stayed.original),
            stayed.why
        ),
        show: None,
    };
    let stayed = returned.stayed.iter();
    let missed = stayed.filter(|stayed| !left.contains(&stayed.trashed));
    let back = returned.elsewhere.iter().map(elsewhere);
    back.chain(missed.map(missing)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(rel: &str, kept: &str, state: EntryState) -> Entry {
        Entry {
            original: Path::new("/p").join(rel),
            trashed: Path::new("/p/!trash").join(rel),
            kept: Path::new("/p").join(kept),
            size: 10,
            state,
        }
    }

    fn batch(id: &str, when_ms: i64, entries: Vec<Entry>) -> Batch {
        Batch {
            id: id.into(),
            when_ms,
            root: "/p".into(),
            place: TrashPlace::default(),
            entries,
            renamed: vec![Renamed {
                from: "/p/Camera Roll/IMG_4410 (1).HEIC".into(),
                to: "/p/Camera Roll/IMG_4410.HEIC".into(),
            }],
        }
    }

    fn returned(id: &str, when_ms: i64) -> Returned {
        Returned {
            batch: id.into(),
            when_ms,
            root: "/p".into(),
            back: Vec::new(),
            elsewhere: Vec::new(),
            stayed: Vec::new(),
        }
    }

    fn listing(batches: Vec<Batch>, returned: &[Returned]) -> Listing {
        Listing::new(Shared::new(batches), returned)
    }

    use EntryState::{InTrash, Restored};

    #[test]
    fn each_clean_up_is_a_heading_a_head_and_its_files() {
        let list = listing(
            vec![
                batch(
                    "2",
                    20,
                    vec![
                        entry("a.jpg", "b.jpg", Restored),
                        entry("c.jpg", "b.jpg", InTrash),
                    ],
                ),
                batch(
                    "1",
                    10,
                    vec![
                        entry("d.jpg", "e.jpg", InTrash),
                        entry("f.jpg", "e.jpg", InTrash),
                    ],
                ),
            ],
            &[],
        );
        let file = |section, entry, last| Row::File {
            section,
            entry,
            last,
        };
        assert_eq!(
            list.rows,
            [
                Row::Heading { section: 0 },
                Row::Columns { section: 0 },
                file(0, 1, true),
                Row::Heading { section: 1 },
                Row::Columns { section: 1 },
                file(1, 0, false),
                file(1, 1, true),
            ]
        );
        assert!(list.has_many());
        let trash = format::path(&Path::new("/p").join("!trash"));
        assert_eq!(list.from(1), format!("from /p to {trash}"));
        let keys: HashSet<_> = (0..list.rows.len()).map(|at| list.key(at)).collect();
        assert_eq!(keys.len(), list.rows.len());
    }

    #[test]
    fn a_row_says_where_the_file_was_and_what_stayed() {
        let list = listing(
            vec![batch(
                "1",
                1,
                vec![
                    entry(
                        "Downloads/IMG_4410.jpg",
                        "Camera Roll/IMG_4410 (1).HEIC",
                        InTrash,
                    ),
                    entry("Shared/tokyo.jpg", "Downloads/tokyo.jpg", InTrash),
                    entry("top.jpg", "top.JPG", InTrash),
                ],
            )],
            &[],
        );
        let said = |entry| {
            let file = list.file(0, entry).unwrap();
            [file.name, file.from, file.kept]
        };
        assert_eq!(said(0), ["IMG_4410.jpg", "Downloads", "IMG_4410.HEIC"]);
        assert_eq!(said(1), ["tokyo.jpg", "Shared", "tokyo.jpg in Downloads"]);
        assert_eq!(said(2), ["top.jpg", "p", "top.JPG in p"]);
    }

    #[test]
    fn what_did_not_go_as_asked_is_explained_where_it_was() {
        let mut half = returned("1", 1);
        half.back = vec!["/p/Downloads/a.jpg".into()];
        half.elsewhere = vec![Renamed {
            from: "/p/Downloads/b.jpg".into(),
            to: "/p/Downloads/b (restored).jpg".into(),
        }];
        let stayed = |name: &str, why: &'static str| Stayed {
            original: Path::new("/p").join(name),
            trashed: Path::new("/p/!trash").join(name),
            why: why.into(),
        };
        half.stayed = vec![stayed("c.jpg", "In use."), stayed("d.jpg", "Not there.")];
        let list = listing(
            vec![batch("1", 1, vec![entry("c.jpg", "e.jpg", InTrash)])],
            &[half],
        );
        assert_eq!(list.message(0), "a.jpg is back in Downloads");
        assert_eq!(list.file(0, 0).unwrap().why.as_deref(), Some("In use."));
        let notes: Vec<_> = (0..2)
            .map(|n| list.note(0, n).unwrap().text.clone())
            .collect();
        assert_eq!(
            notes,
            [
                "b.jpg came back to Downloads as b (restored).jpg, because another file has its name now.",
                "d.jpg did not come back. Not there.",
            ]
        );
        assert_eq!(list.rows.len(), 5);
        assert_eq!(
            list.corners(1),
            Corners {
                top: true,
                bottom: false
            }
        );
        assert_eq!(
            list.corners(2),
            Corners {
                top: false,
                bottom: true
            }
        );
    }

    #[test]
    fn a_clean_up_that_is_all_back_says_so_in_its_place() {
        let list = listing(
            vec![batch("1", 10, vec![entry("c.jpg", "e.jpg", InTrash)])],
            &[returned("2", 20)],
        );
        assert_eq!(list.rows[0], Row::Heading { section: 0 });
        assert_eq!(list.rows[1], Row::AllBack { section: 0 });
        assert_eq!(list.rows[2], Row::Heading { section: 1 });
        assert_eq!(list.when_ms(0), 20);
        assert_eq!(list.from(0), "from /p");
    }
}
