//! Finding the photos and videos in a folder.

use std::{
    collections::HashSet,
    ffi::OsStr,
    fs::{self, Metadata},
    io,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::{
    Format, MatchLevel, MediaFile, MediaInfo, MediaKind, SkipReason, Skipped, probe,
    session::Progress,
};

#[cfg(test)]
mod tests;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScanOptions {
    pub root: PathBuf,
    pub level: MatchLevel,
    pub photos: bool,
    pub videos: bool,
    pub subfolders: bool,
    /// Leave out the short clip of a Live Photo (`IMG_1.MOV` beside `IMG_1.HEIC`).
    pub skip_live_clips: bool,
    /// Folders never entered: trash folders in use now or before.
    pub exclude: Vec<PathBuf>,
    /// Folder names never entered anywhere under the root (`!trash` beside each file).
    pub exclude_names: Vec<String>,
}

/// What a walk found: `info` is still empty in every file.
#[derive(Debug, Default)]
pub struct Listing {
    pub files: Vec<MediaFile>,
    pub skipped: Vec<Skipped>,
}

/// A Live Photo's clip runs for about three seconds.
const LONGEST_LIVE_CLIP_MS: u64 = 5_000;

/// Walks the folder. Never follows links or junctions, never enters hidden or
/// system folders or a photo library's package, and never opens a cloud-only file.
/// Errors only when the root itself cannot be read.
///
/// [`Listing::skipped`] has the files and folders that could not be looked at.
/// What is not for this scan is left out without a word: hidden and empty files
/// too. Both lists are in order of path.
///
/// Meanwhile `progress` names the folder being read and counts what was skipped.
/// Once it is cancelled, the listing is cut short.
pub fn list_media(options: &ScanOptions, progress: &Progress) -> io::Result<Listing> {
    let walk = Walk::new(options, progress);
    let mut listing = Listing::default();
    if walk.root_is_excluded() {
        return Ok(listing);
    }

    let mut folders = vec![PathBuf::new()];
    let mut first = Some(walk.read_folder(Path::new(""))?);
    while !folders.is_empty() && !progress.is_cancelled() {
        let results: Vec<Folder> = match first.take() {
            Some(root) => vec![root],
            None => folders
                .par_iter()
                .map(|rel| {
                    walk.read_folder(rel)
                        .unwrap_or_else(|_| walk.unreadable(rel))
                })
                .collect(),
        };
        folders.clear();
        for result in results {
            folders.extend(result.folders);
            listing.files.extend(result.files);
            listing.skipped.extend(result.skipped);
        }
        progress.update(|snapshot| {
            snapshot.skipped = snapshot.skipped.max(listing.skipped.len());
        });
    }
    listing.files.par_sort_unstable_by(|a, b| a.rel.cmp(&b.rel));
    listing.skipped.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    Ok(listing)
}

/// Whether reading the file would download it (OneDrive's Files On-Demand and
/// the like). Asking is free: it needs no more than the folder's own listing.
pub(crate) fn is_cloud_only(metadata: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const OFFLINE: u32 = 0x1000;
        const RECALL_ON_OPEN: u32 = 0x0004_0000;
        const RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;
        metadata.file_attributes() & (OFFLINE | RECALL_ON_OPEN | RECALL_ON_DATA_ACCESS) != 0
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::macos::fs::MetadataExt;
        const DATALESS: u32 = 0x4000_0000;
        metadata.st_flags() & DATALESS != 0
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = metadata;
        false
    }
}

struct Walk<'a> {
    options: &'a ScanOptions,
    progress: &'a Progress,
    /// The root and the excluded folders as [`comparable`] parts, each both as
    /// given and as the system resolves it: they may be written through
    /// different links or drive letters.
    roots: Vec<Vec<String>>,
    exclude: HashSet<Vec<String>>,
    exclude_names: HashSet<String>,
}

/// What one folder holds.
#[derive(Default)]
struct Folder {
    folders: Vec<PathBuf>,
    files: Vec<MediaFile>,
    skipped: Vec<Skipped>,
}

impl<'a> Walk<'a> {
    fn new(options: &'a ScanOptions, progress: &'a Progress) -> Self {
        let both = |path: &Path| {
            let resolved = fs::canonicalize(path).ok();
            [Some(path.to_owned()), resolved]
                .into_iter()
                .flatten()
                .map(|path| comparable(&path))
        };
        let programs = programs_folders();
        Self {
            options,
            progress,
            roots: both(&options.root).collect(),
            exclude: options
                .exclude
                .iter()
                // An empty path would name every folder.
                .filter(|path| !path.as_os_str().is_empty())
                .chain(&programs)
                .flat_map(|path| both(path))
                .collect(),
            exclude_names: options
                .exclude_names
                .iter()
                .map(|name| fold(OsStr::new(name)))
                .collect(),
        }
    }

    /// Whether the root is in an excluded folder, or is one. Windows' own folders
    /// do not count: whoever picks one means it.
    fn root_is_excluded(&self) -> bool {
        self.options.exclude.iter().any(|path| {
            let folders = [Some(path.clone()), fs::canonicalize(path).ok()];
            folders.into_iter().flatten().any(|folder| {
                let folder = comparable(&folder);
                !folder.is_empty() && self.roots.iter().any(|root| root.starts_with(&folder))
            })
        })
    }

    fn unreadable(&self, rel: &Path) -> Folder {
        Folder {
            skipped: vec![Skipped {
                path: self.options.root.join(rel),
                reason: SkipReason::Unreadable,
            }],
            ..Folder::default()
        }
    }

    /// Lists one folder. Errors only when it cannot be opened.
    fn read_folder(&self, rel: &Path) -> io::Result<Folder> {
        let mut folder = Folder::default();
        if self.progress.is_cancelled() {
            return Ok(folder);
        }
        let path = self.options.root.join(rel);
        let entries = fs::read_dir(&path)?;
        if rel != Path::new("") {
            self.progress
                .update(|snapshot| snapshot.current = Some(rel.to_owned()));
        }

        // Photos count here even when only videos are asked for.
        let mut photos = HashSet::new();
        for entry in entries {
            if self.progress.is_cancelled() {
                return Ok(folder);
            }
            let Ok(entry) = entry else {
                // What was listed so far still counts.
                folder.skipped.extend(self.unreadable(rel).skipped);
                break;
            };
            photos.extend(self.read_entry(rel, &entry, &mut folder));
        }
        if self.options.skip_live_clips {
            self.drop_live_clips(&mut folder, &photos);
        }
        Ok(folder)
    }

    /// Adds `entry` to `folder` if it belongs there. Gives a photo's name without
    /// its extension when a Live Photo's clip could go with it.
    fn read_entry(&self, rel: &Path, entry: &fs::DirEntry, folder: &mut Folder) -> Option<String> {
        let name = entry.file_name();
        if is_hidden_name(&name) {
            return None;
        }
        let rel = rel.join(&name);
        let path = self.options.root.join(&rel);
        let format = Format::of(&rel);
        let mut skip = |reason| {
            folder.skipped.push(Skipped {
                path: path.clone(),
                reason,
            });
            None
        };
        let (kind, mut metadata) = match entry.file_type() {
            // Junctions count as links here, but OneDrive's folders do not.
            Ok(kind) if kind.is_symlink() => return None,
            Ok(kind) if !kind.is_dir() && format.is_none() => return None,
            Ok(kind) => match entry.metadata() {
                Ok(metadata) => (kind, metadata),
                Err(_) => return skip(SkipReason::Unreadable),
            },
            Err(_) if format.is_some() => return skip(SkipReason::Unreadable),
            Err(_) => return None,
        };
        if is_hidden(&metadata) {
            return None;
        }

        if kind.is_dir() {
            if !self.options.subfolders || self.is_excluded(&rel, &name) {
                return None;
            }
            // Windows drops a dot or space from the end of a name, so this path could
            // lead to the folder next to it, whose files would seem to be there twice.
            if cfg!(windows) && name.to_string_lossy().ends_with(['.', ' ']) {
                return skip(SkipReason::Unreadable);
            }
            folder.folders.push(rel);
            return None;
        }

        let format = format.filter(|_| kind.is_file())?;
        let live = matches!(format, Format::Heic | Format::Jpeg)
            .then(|| path.file_stem().map(fold))
            .flatten();
        let wanted = match format.kind() {
            MediaKind::Photo => self.options.photos,
            MediaKind::Video => self.options.videos,
        };
        if !wanted {
            return live;
        }
        if is_cloud_only(&metadata) {
            skip(SkipReason::CloudOnly);
            return live;
        }
        // Windows may list a file still being written, or changed through a hard
        // link, with its old size.
        if metadata.len() == 0 {
            match fs::metadata(&path) {
                Ok(fresh) if fresh.len() > 0 => metadata = fresh,
                _ => return live,
            }
        }
        folder.files.push(MediaFile {
            path,
            rel,
            format,
            size: metadata.len(),
            modified_ms: modified_ms(&metadata),
            info: MediaInfo::default(),
        });
        live
    }

    fn is_excluded(&self, rel: &Path, name: &OsStr) -> bool {
        if self.exclude_names.contains(&fold(name)) || is_never_entered(name) {
            return true;
        }
        !self.exclude.is_empty()
            && self.roots.iter().any(|root| {
                let mut path = root.clone();
                path.extend(comparable(rel));
                self.exclude.contains(&path)
            })
    }

    /// Opens the headers of the few videos that have a photo of the same name
    /// beside them. A clip whose length cannot be told stays in.
    fn drop_live_clips(&self, folder: &mut Folder, photos: &HashSet<String>) {
        if photos.is_empty() {
            return;
        }
        let files = std::mem::take(&mut folder.files);
        folder.files = files
            .into_par_iter()
            .filter(|file| {
                let beside_photo = file.format == Format::Mov
                    && file
                        .path
                        .file_stem()
                        .is_some_and(|stem| photos.contains(&fold(stem)));
                let is_clip = beside_photo
                    && !self.progress.is_cancelled()
                    && probe::probe(&file.path, file.format)
                        .ok()
                        .and_then(|info| info.duration_ms)
                        .is_some_and(|ms| ms <= LONGEST_LIVE_CLIP_MS);
                !is_clip
            })
            .collect();
    }
}

pub(crate) fn modified_ms(metadata: &Metadata) -> Option<i64> {
    let modified = metadata.modified().ok()?;
    match modified.duration_since(UNIX_EPOCH) {
        Ok(after) => i64::try_from(after.as_millis()).ok(),
        Err(before) => i64::try_from(before.duration().as_millis())
            .ok()
            .map(|ms| -ms),
    }
}

/// Dot names are hidden everywhere: phones and cameras put their thumbnails and
/// deleted photos under them, and macOS its notes on files (`._IMG_1.JPG`).
fn is_hidden_name(name: &OsStr) -> bool {
    name.as_encoded_bytes().starts_with(b".")
}

fn is_hidden(metadata: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const HIDDEN: u32 = 0x2;
        const SYSTEM: u32 = 0x4;
        metadata.file_attributes() & (HIDDEN | SYSTEM) != 0
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::macos::fs::MetadataExt;
        const HIDDEN: u32 = 0x8000;
        metadata.st_flags() & HIDDEN != 0
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = metadata;
        false
    }
}

/// Folders that belong to the system or to another program, which would break if
/// a file went missing.
fn is_never_entered(name: &OsStr) -> bool {
    const SYSTEM: [&str; 9] = [
        "$recycle.bin",
        "recycler",
        "system volume information",
        "lost+found",
        // The recycle bins and thumbnails of network drives.
        "#recycle",
        "@recycle",
        "@recently-snapshot",
        "@eadir",
        "#snapshot",
    ];
    const PACKAGES: [&str; 13] = [
        "photoslibrary",
        "photolibrary",
        "migratedphotolibrary",
        "aplibrary",
        "apvault",
        "lrdata",
        "lrlibrary",
        "lrcat-data",
        "cocatalog",
        "imovielibrary",
        "fcpbundle",
        "theater",
        "app",
    ];
    let name = name.to_string_lossy().to_lowercase();
    SYSTEM.contains(&name.as_str())
        || name
            .rsplit_once('.')
            .is_some_and(|(_, extension)| PACKAGES.contains(&extension))
}

/// Windows and its programs, which are in plain sight when a whole drive is scanned.
fn programs_folders() -> Vec<PathBuf> {
    if !cfg!(windows) {
        return Vec::new();
    }
    [
        "SystemRoot",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "ProgramData",
    ]
    .iter()
    .filter_map(std::env::var_os)
    .filter(|path| !path.is_empty())
    .map(PathBuf::from)
    .collect()
}

/// A path's parts, equal for two paths that name the same folder.
fn comparable(path: &Path) -> Vec<String> {
    use std::path::{Component, Prefix};
    path.components()
        .filter_map(|part| match part {
            Component::Prefix(prefix) => Some(match prefix.kind() {
                Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => {
                    char::from(letter.to_ascii_lowercase()).to_string()
                }
                Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share) => {
                    format!(r"\\{}\{}", fold(server), fold(share))
                }
                _ => fold(prefix.as_os_str()),
            }),
            Component::CurDir => None,
            part => Some(fold(part.as_os_str())),
        })
        .collect()
}

/// A name as the system compares it: Windows and macOS do so without case.
fn fold(name: &OsStr) -> String {
    let name = name.to_string_lossy();
    if cfg!(any(windows, target_os = "macos")) {
        name.to_lowercase()
    } else {
        name.into_owned()
    }
}
