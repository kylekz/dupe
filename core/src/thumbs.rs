//! Small and full-size JPEG previews in a cache folder, so the UI shows every
//! format (HEIC and videos too) and never holds an original open: on Windows an
//! open file cannot be moved.

use std::path::{Path, PathBuf};

use crate::{MediaFile, video::Ffmpeg};

/// A preview of `file` at most `max_side` pixels wide or tall (never enlarged),
/// upright, made once and then read from `cache`. The cache key covers the path,
/// size, write time and `max_side`. `None` when dupe cannot decode the file.
pub fn preview(
    file: &MediaFile,
    max_side: u32,
    cache: &Path,
    ffmpeg: Option<&Ffmpeg>,
) -> Option<PathBuf> {
    let _ = (file, max_side, cache, ffmpeg);
    todo!()
}
