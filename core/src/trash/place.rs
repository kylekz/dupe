//! Where files go: the trash folder, the names it can have, and free names in it.

use std::{
    ffi::{OsStr, OsString},
    fmt,
    path::{Component, Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use super::paths;

/// How many names to try before giving up on a file.
pub(super) const MAX_TRIES: usize = 10_000;
/// The longest file name: UTF-16 units on Windows, bytes elsewhere.
pub(super) const MAX_NAME: usize = 255;

/// Where duplicates go.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum TrashPlace {
    /// `<root>\<name>\<relative folder>\file.jpg`
    InScanned { name: String },
    /// `<file's folder>\<name>\file.jpg`
    NextToFile { name: String },
    /// `<path>\<relative folder>\file.jpg`
    Folder {
        #[serde(with = "paths::text")]
        path: PathBuf,
    },
}

impl Default for TrashPlace {
    fn default() -> Self {
        Self::InScanned {
            name: "!trash".into(),
        }
    }
}

/// Why a name cannot be a trash folder's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NameProblem {
    Empty,
    /// Holds one of `\ / : * ? " < > |` or a control character.
    Character(char),
    /// Ends in a dot or a space, which Windows drops.
    Ending,
    /// `CON`, `NUL`, `COM1`…, with or without an extension; `.` or `..`.
    Reserved,
    /// Longer than 255 UTF-16 units.
    TooLong,
}

/// Checked by Windows' rules on every system, so a folder works wherever the drive is plugged in.
pub fn check_name(name: &str) -> Result<(), NameProblem> {
    if name.is_empty() {
        return Err(NameProblem::Empty);
    }
    if name == "." || name == ".." || is_device(name) {
        return Err(NameProblem::Reserved);
    }
    if let Some(character) = name
        .chars()
        .find(|c| c.is_control() || r#"\/:*?"<>|"#.contains(*c))
    {
        return Err(NameProblem::Character(character));
    }
    if name.ends_with(['.', ' ']) {
        return Err(NameProblem::Ending);
    }
    if name.encode_utf16().count() > MAX_NAME {
        return Err(NameProblem::TooLong);
    }
    Ok(())
}

/// The names Windows gives to devices in every folder, whatever follows a dot.
fn is_device(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default();
    let stem = stem.trim_end_matches(' ').to_ascii_uppercase();
    if ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].contains(&stem.as_str()) {
        return true;
    }
    let number = stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"));
    let mut number = number.unwrap_or_default().chars();
    matches!(
        (number.next(), number.next()),
        (Some('0'..='9' | '¹' | '²' | '³'), None)
    )
}

/// Why a trash folder cannot be used for a scanned folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaceProblem {
    Name(NameProblem),
    /// Not a full path, from the drive or the share down.
    NotFull,
    /// It is the scanned folder, or a folder that holds it: files would land
    /// among the photos and be found again.
    HoldsScanned,
}

impl fmt::Display for PlaceProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Name(_) => "This name cannot be used for a folder. Choose another one.",
            Self::NotFull => "The trash folder needs a full path, starting with its drive.",
            Self::HoldsScanned => {
                "The trash folder holds the folder you are cleaning up. Choose another one."
            }
        })
    }
}

/// Whether `place` can take files from `root`. It does not look at whether the
/// folder can be made or written to: only a move can tell.
pub fn check_place(root: &Path, place: &TrashPlace) -> Result<(), PlaceProblem> {
    let trash = match place {
        TrashPlace::InScanned { name } => {
            check_name(name).map_err(PlaceProblem::Name)?;
            root.join(name)
        }
        TrashPlace::NextToFile { name } => {
            return check_name(name).map_err(PlaceProblem::Name);
        }
        TrashPlace::Folder { path } => {
            for part in path.components() {
                match part {
                    Component::ParentDir => return Err(PlaceProblem::NotFull),
                    // dupe could make such a folder, and Explorer could not open it.
                    Component::Normal(name) if cfg!(windows) => {
                        check_name(&name.to_string_lossy()).map_err(PlaceProblem::Name)?;
                    }
                    _ => {}
                }
            }
            if !path.is_absolute() {
                return Err(PlaceProblem::NotFull);
            }
            path.clone()
        }
    };
    if paths::holds(&trash, root) {
        return Err(PlaceProblem::HoldsScanned);
    }
    Ok(())
}

/// Where `rel` (a file relative to `root`) goes, before any ` (2)` for a name already taken there.
pub fn destination(root: &Path, place: &TrashPlace, rel: &Path) -> PathBuf {
    // Joining a full path, or one with "..", would lead out of the trash folder.
    let rel: PathBuf = rel
        .components()
        .filter(|part| matches!(part, Component::Normal(_)))
        .collect();
    trash_folder(root, place, &rel).join(match place {
        TrashPlace::InScanned { .. } | TrashPlace::Folder { .. } => rel.as_os_str(),
        TrashPlace::NextToFile { .. } => rel.file_name().unwrap_or_default(),
    })
}

/// The trash folder itself, for the file `rel`.
pub(super) fn trash_folder(root: &Path, place: &TrashPlace, rel: &Path) -> PathBuf {
    match place {
        TrashPlace::InScanned { name } => root.join(name),
        TrashPlace::NextToFile { name } => {
            let folder = rel.parent().unwrap_or(Path::new(""));
            root.join(folder).join(name)
        }
        TrashPlace::Folder { path } => path.clone(),
    }
}

/// The first that is free of `wanted`, ` (2)`, ` (3)`…, or with a `word` of
/// ` (restored)`, ` (restored 2)`….
pub(super) fn free_name(
    wanted: &Path,
    word: &str,
    is_free: impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    (1..MAX_TRIES)
        .map(|number| match (word, number) {
            ("", 1) => wanted.to_path_buf(),
            ("", _) => marked(wanted, &format!(" ({number})")),
            (_, 1) => marked(wanted, &format!(" ({word})")),
            _ => marked(wanted, &format!(" ({word} {number})")),
        })
        .find(|path| is_free(path))
}

/// `photo.jpg` with `mark` before the extension. A name that gets too long loses the end of its stem.
pub(super) fn marked(path: &Path, mark: &str) -> PathBuf {
    let with = |stem: &OsStr| -> OsString {
        let mut name = stem.to_os_string();
        name.push(mark);
        if let Some(extension) = path.extension() {
            name.push(".");
            name.push(extension);
        }
        name
    };
    let stem = path.file_stem().unwrap_or_default();
    let mut name = with(stem);
    if let Some(mut stem) = stem.to_str() {
        while units(&name) > MAX_NAME
            && let Some((end, _)) = stem.char_indices().next_back()
            && end > 0
        {
            stem = &stem[..end];
            name = with(stem.as_ref());
        }
    }
    path.with_file_name(name)
}

pub(super) fn units(name: &OsStr) -> usize {
    #[cfg(windows)]
    {
        std::os::windows::ffi::OsStrExt::encode_wide(name).count()
    }
    #[cfg(not(windows))]
    {
        name.len()
    }
}
