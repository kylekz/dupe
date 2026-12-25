//! What a scan left out: the line that counts it, and the list a press away.

use std::path::Path;

use dupe_core::{SkipReason, Skipped};
use nsh_core::{EllipsizeMode, prelude::*};

use crate::{format, store::Store, ui::*};

/// Why something was left out, in the order they are listed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Why {
    /// A folder that could not be opened: nobody knows what is in it.
    ClosedFolder,
    ClosedFile,
    InCloud,
}

impl Why {
    const ALL: [Self; 3] = [Self::ClosedFolder, Self::ClosedFile, Self::InCloud];

    fn of(skipped: &Skipped) -> Self {
        match skipped.reason {
            SkipReason::CloudOnly => Self::InCloud,
            SkipReason::Unreadable if skipped.is_folder() => Self::ClosedFolder,
            SkipReason::Unreadable => Self::ClosedFile,
        }
    }
}

/// `2 files couldn’t be opened and were skipped`; nothing when `skipped` is empty.
pub(super) fn left_out_line(skipped: &[Skipped]) -> String {
    let [folders, files, cloud] =
        Why::ALL.map(|why| skipped.iter().filter(|s| Why::of(s) == why).count());
    let closed = files + folders;
    let were = if closed + cloud == 1 { "was" } else { "were" };
    let in_cloud = format!(
        "{} {} only in the cloud",
        format::plural(cloud, "file"),
        if cloud == 1 { "is" } else { "are" }
    );
    let what = match (files, folders) {
        (_, 0) => format::plural(files, "file"),
        (0, _) => format::plural(folders, "folder"),
        _ => format!(
            "{} and {}",
            format::plural(files, "file"),
            format::plural(folders, "folder")
        ),
    };
    match (closed, folders, cloud) {
        (0, _, 0) => String::new(),
        (0, ..) => format!("{in_cloud} and {were} skipped"),
        (_, _, 0) => format!("{what} couldn’t be opened and {were} skipped"),
        (_, 0, _) => format!(
            "{} were skipped, {} of them only in the cloud",
            format::plural(files + cloud, "file"),
            format::count(cloud)
        ),
        _ => format!("{what} couldn’t be opened and {in_cloud}, so they were skipped"),
    }
}

/// The files and folders a scan left out, taken when the user asks for them.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct LeftOut(Vec<Row>);

#[derive(Debug, Clone, PartialEq)]
enum Row {
    Reason(Why, usize),
    /// A file or a folder.
    Path(SharedString),
}

impl LeftOut {
    /// `skipped`, which a scan of `root` left out.
    pub(super) fn of(root: &Path, skipped: &[Skipped]) -> Self {
        let mut rows = Vec::new();
        for why in Why::ALL {
            let of_it = skipped.iter().filter(|s| Why::of(s) == why);
            let mut paths: Vec<SharedString> = of_it
                .map(|s| match s.path.strip_prefix(root) {
                    // Without the separator at the end of a folder's.
                    Ok(rel) => format::inside(root, rel.components().as_path()).into(),
                    Err(_) => format::path(&s.path).into(),
                })
                .collect();
            if paths.is_empty() {
                continue;
            }
            paths.sort_unstable_by(|a, b| a.as_str().cmp(b.as_str()));
            rows.push(Row::Reason(why, paths.len()));
            rows.extend(paths.into_iter().map(Row::Path));
        }
        Self(rows)
    }

    /// How tall the list is: all of it, up to about a dozen files.
    fn height(&self) -> f32 {
        let tall = |row: &Row| match row {
            Row::Reason(..) => 76.0,
            Row::Path(_) => 26.0,
        };
        (self.0.iter().map(tall).sum::<f32>() * untracked(font_scale)).min(380.0)
    }
}

/// What was left out, by reason: there can be thousands.
pub(super) fn left_out_dialog(store: Store, shown: Signal<Option<LeftOut>>) -> impl IntoElement {
    let row = move |at: usize| shown.with(|s| s.as_ref()?.0.get(at).cloned());
    dialog(
        move || shown.with(Option::is_some),
        "Skipped files",
        move || shown.set(None),
        move || {
            let height = shown.with_untracked(|s| s.as_ref().map_or(0.0, LeftOut::height));
            let folder = untracked(|| store.folder_label());
            [
                text(format!("In {folder}. Dupe never moves a skipped file."))
                    .text_color(muted)
                    .into_element(),
                list(
                    move || shown.with(|s| s.as_ref().map_or(0, |s| s.0.len())),
                    move |at| {
                        let row = computed(move || row(at.index()));
                        view()
                            .child(when(
                                move || matches!(row.get(), Some(Row::Reason(..))),
                                move || reason_row(row),
                            ))
                            .child(when(
                                move || matches!(row.get(), Some(Row::Path(_))),
                                move || {
                                    text(move || match row.get() {
                                        Some(Row::Path(path)) => path,
                                        _ => " ".into(),
                                    })
                                    .type_small()
                                    .py(px(4.0))
                                    .truncate()
                                    .text_overflow(EllipsizeMode::Head)
                                },
                            ))
                    },
                )
                .estimated_item_size(px(26.0))
                .h(px(height))
                .flex_shrink(1.0)
                .into_element(),
            ]
        },
    )
}

/// The heading over the paths of one reason, and what to do about it.
fn heading(why: Why, count: usize) -> (String, &'static str) {
    match why {
        Why::ClosedFolder => (
            format!("{} couldn’t be opened", format::plural(count, "folder")),
            if cfg!(windows) {
                "What is inside was not scanned. You may not have permission, or the name ends in a dot or a space, which Windows can’t open."
            } else {
                "What is inside was not scanned. You may not have permission, or the drive may have stopped answering."
            },
        ),
        Why::ClosedFile => (
            format!("{} couldn’t be opened", format::plural(count, "file")),
            "Another program may have them open, you may not have permission, or they are damaged or changed during the scan.",
        ),
        Why::InCloud => (
            format!("{} only in the cloud", format::plural(count, "file")),
            if cfg!(windows) {
                "Reading them would download them. To include them, choose “Always keep on this device” for them in File Explorer, then scan again."
            } else {
                "Reading them would download them. To include them, download them first, then scan again."
            },
        ),
    }
}

fn reason_row(row: Memo<Option<Row>>) -> impl IntoElement {
    let says = computed(move || match row.get() {
        Some(Row::Reason(why, count)) => heading(why, count),
        _ => (" ".to_owned(), " "),
    });
    view()
        .py(px(8.0))
        .gap(px(2.0))
        .child(text(move || says.with(|s| s.0.clone())).semibold())
        .child(
            text(move || says.with(|s| s.1))
                .type_small()
                .text_color(muted),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn skipped(folders: usize, files: usize, cloud: usize) -> Vec<Skipped> {
        let root = Path::new("photos");
        let folder = |n| Skipped::folder(&root.join(format!("{n}")));
        let file = |reason| {
            move |n| Skipped {
                path: root.join(format!("{n}.jpg")),
                reason,
            }
        };
        let folders = (0..folders).map(folder);
        let files = (0..files).map(file(SkipReason::Unreadable));
        let cloud = (0..cloud).map(file(SkipReason::CloudOnly));
        files.chain(cloud).chain(folders).collect()
    }

    #[test]
    fn what_was_skipped_is_counted_by_reason() {
        for ((folders, files, cloud), line) in [
            ((0, 0, 0), ""),
            ((0, 1, 0), "1 file couldn’t be opened and was skipped"),
            ((0, 2, 0), "2 files couldn’t be opened and were skipped"),
            ((1, 0, 0), "1 folder couldn’t be opened and was skipped"),
            (
                (1, 3, 0),
                "3 files and 1 folder couldn’t be opened and were skipped",
            ),
            (
                (0, 0, 1204),
                "1,204 files are only in the cloud and were skipped",
            ),
            (
                (0, 2, 1204),
                "1,206 files were skipped, 1,204 of them only in the cloud",
            ),
            (
                (2, 0, 1),
                "2 folders couldn’t be opened and 1 file is only in the cloud, so they were skipped",
            ),
        ] {
            assert_eq!(left_out_line(&skipped(folders, files, cloud)), line);
        }
    }

    #[test]
    fn what_was_skipped_is_listed_under_its_reason() {
        let root = Path::new("photos");
        let left_out = LeftOut::of(root, &skipped(1, 1, 2));
        assert_eq!(
            left_out.0,
            [
                Row::Reason(Why::ClosedFolder, 1),
                Row::Path("0".into()),
                Row::Reason(Why::ClosedFile, 1),
                Row::Path("0.jpg".into()),
                Row::Reason(Why::InCloud, 2),
                Row::Path("0.jpg".into()),
                Row::Path("1.jpg".into()),
            ]
        );
        // The scanned folder itself, when it goes away during the scan.
        let whole = LeftOut::of(root, &[Skipped::folder(root)]);
        assert_eq!(whole.0[1], Row::Path("photos".into()));
        assert_eq!(LeftOut::of(root, &[]), LeftOut::default());
    }
}
