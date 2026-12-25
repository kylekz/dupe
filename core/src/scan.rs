//! Finding the photos and videos in a folder.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::{MatchLevel, MediaFile, Skipped, session::Progress};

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

/// Walks the folder. Never follows links or junctions, never enters hidden or
/// system folders or a photo library's package, and never opens a cloud-only file.
/// Errors only when the root itself cannot be read.
pub fn list_media(options: &ScanOptions, progress: &Progress) -> std::io::Result<Listing> {
    let _ = (options, progress);
    todo!()
}
