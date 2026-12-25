//! What the last restore, or the last try to empty the trash folder, left to explain.

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
};

use dupe_core::trash::{Batch, Renamed, Report, Trouble};
use nsh_core::prelude::*;

use super::recycle::Sent;
use crate::format;

/// How it went for one clean-up. Kept until the next restore, so the page can
/// say it where the files were, even once nothing of the clean-up is left.
#[derive(Debug, Clone, PartialEq)]
pub struct Returned {
    pub batch: String,
    /// When the clean-up was, in milliseconds since 1970 UTC.
    pub when_ms: i64,
    pub root: PathBuf,
    /// Where files are again, under their old names.
    pub back: Vec<PathBuf>,
    /// Files that came back under another name, as something has their own.
    pub elsewhere: Vec<Renamed>,
    /// Files that did not leave.
    pub stayed: Vec<Stayed>,
}

/// A file that is still in the trash folder, or that was not there any more.
#[derive(Debug, Clone, PartialEq)]
pub struct Stayed {
    pub original: PathBuf,
    pub trashed: PathBuf,
    pub why: SharedString,
}

impl Returned {
    fn new(batch: &Batch) -> Self {
        Self {
            batch: batch.id.clone(),
            when_ms: batch.when_ms,
            root: batch.root.clone(),
            back: Vec::new(),
            elsewhere: Vec::new(),
            stayed: Vec::new(),
        }
    }

    /// `report` of restoring files of `batch`, as the record was before.
    pub(super) fn restored(batch: &Batch, report: Report) -> Self {
        let entries = batch.entries.iter();
        let originals: HashMap<_, _> = entries.map(|e| (&e.trashed, &e.original)).collect();
        let renamed: HashSet<_> = report.elsewhere.iter().map(|e| &e.from).collect();
        let original = |trashed| originals.get(trashed).map(|path| path.to_path_buf());
        let back = report.done.iter().filter_map(original);
        Self {
            back: back.filter(|path| !renamed.contains(path)).collect(),
            stayed: report
                .failed
                .iter()
                .map(|(trashed, trouble)| Stayed {
                    original: original(trashed).unwrap_or_else(|| trashed.clone()),
                    trashed: trashed.clone(),
                    why: reason(trouble),
                })
                .collect(),
            elsewhere: report.elsewhere,
            ..Self::new(batch)
        }
    }

    /// The files of `batch` that the system's trash did not get.
    pub(super) fn not_sent(batch: &Batch, sent: &Sent) -> Option<Self> {
        let reasons: HashMap<_, _> = sent.stayed.iter().map(|(path, why)| (path, why)).collect();
        let entries = batch.entries.iter();
        let stayed = entries.filter_map(|e| {
            Some(Stayed {
                original: e.original.clone(),
                trashed: e.trashed.clone(),
                why: (*reasons.get(&e.trashed)?).clone(),
            })
        });
        let stayed: Vec<_> = stayed.collect();
        (!stayed.is_empty()).then(|| Self {
            stayed,
            ..Self::new(batch)
        })
    }
}

/// Why a file did not come back, and what to do.
fn reason(trouble: &Trouble) -> SharedString {
    match trouble {
        Trouble::InUse => "Another program has it open. Close it there, then restore it.".into(),
        Trouble::Changed | Trouble::KeptMissing | Trouble::KeptChanged => {
            "It is no longer in the trash folder.".into()
        }
        Trouble::NoPermission => "You don’t have permission to write to its old folder.".into(),
        Trouble::DiskFull => "The drive it came from is full.".into(),
        Trouble::Other(what) => what.clone().into(),
    }
}

/// What did not go back to its place, in a sentence or two, for where the
/// trash folder does not show.
pub(super) fn summary(all: &[Returned]) -> Option<String> {
    let mut said = Vec::new();
    let mut stayed = all.iter().flat_map(|r| &r.stayed);
    if let Some(first) = stayed.next() {
        let what = match 1 + stayed.count() {
            1 => format!(
                "{} stayed in the trash folder",
                format::name(&first.original)
            ),
            n => format!("{} stayed in the trash folder", format::plural(n, "file")),
        };
        said.push(format!("{what}: {}", first.why));
    }
    let mut elsewhere = all.iter().flat_map(|r| &r.elsewhere);
    if let Some(first) = elsewhere.next() {
        said.push(match 1 + elsewhere.count() {
            1 => format!(
                "{} came back as {}, because another file has its old name.",
                format::name(&first.from),
                format::name(&first.to)
            ),
            n => format!(
                "{} came back with (restored) in their names, because other files have their old ones.",
                format::plural(n, "file")
            ),
        });
    }
    (!said.is_empty()).then(|| said.join(" "))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use dupe_core::trash::{Entry, EntryState, TrashPlace};

    use super::*;

    fn batch() -> Batch {
        let entry = |name: &str| Entry {
            original: Path::new("/p").join(name),
            trashed: Path::new("/p/!trash").join(name),
            kept: "/p/kept.jpg".into(),
            size: 1,
            state: EntryState::InTrash,
        };
        Batch {
            id: "1".into(),
            when_ms: 5,
            root: "/p".into(),
            place: TrashPlace::default(),
            entries: ["a.jpg", "b.jpg", "c.jpg"].map(entry).into(),
            renamed: Vec::new(),
        }
    }

    #[test]
    fn a_restore_is_told_by_where_the_files_were() {
        let report = Report {
            done: vec!["/p/!trash/a.jpg".into(), "/p/!trash/b.jpg".into()],
            failed: vec![("/p/!trash/c.jpg".into(), Trouble::InUse)],
            elsewhere: vec![Renamed {
                from: "/p/b.jpg".into(),
                to: "/p/b (restored).jpg".into(),
            }],
            own_names: Vec::new(),
        };
        let returned = Returned::restored(&batch(), report);
        assert_eq!(returned.back, [Path::new("/p/a.jpg")]);
        assert_eq!(returned.elsewhere.len(), 1);
        assert_eq!(returned.stayed[0].original, Path::new("/p/c.jpg"));
        assert_eq!(
            summary(&[returned]).unwrap(),
            "c.jpg stayed in the trash folder: Another program has it open. Close it there, then restore it. \
             b.jpg came back as b (restored).jpg, because another file has its old name."
        );
    }

    #[test]
    fn what_could_not_be_sent_is_told_by_clean_up() {
        let mut sent = Sent::default();
        assert_eq!(Returned::not_sent(&batch(), &sent), None);
        sent.stayed = vec![
            ("/p/!trash/b.jpg".into(), "No bin.".into()),
            ("/elsewhere/x.jpg".into(), "No bin.".into()),
        ];
        let returned = Returned::not_sent(&batch(), &sent).unwrap();
        assert_eq!(returned.stayed.len(), 1);
        assert_eq!(&*returned.stayed[0].why, "No bin.");
    }
}
