//! Small and full-size JPEG previews in a cache folder, so the UI shows every
//! format (HEIC and videos too) and never holds an original open: on Windows an
//! open file cannot be moved.

use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use image::codecs::jpeg::JpegEncoder;

use crate::{
    MediaFile, MediaKind,
    fingerprint::{Cancel, decode},
    video::Ffmpeg,
};

/// Changes when previews are made differently, so old ones are not read.
const VERSION: u8 = 1;

/// Larger previews are for comparing copies: they must not all look equally soft.
const COMPARED_FROM: u32 = 1000;

/// A preview of `file` at most `max_side` pixels wide or tall (never enlarged),
/// upright, made once and then read from `cache`. The cache key covers the path,
/// size, write time and `max_side`. `None` when dupe cannot decode the file.
pub fn preview(
    file: &MediaFile,
    max_side: u32,
    cache: &Path,
    ffmpeg: Option<&Ffmpeg>,
) -> Option<PathBuf> {
    let to = cache.join(format!("{}.jpg", key(file, max_side)));
    if to.is_file() {
        return Some(to);
    }
    fs::create_dir_all(cache).ok()?;
    let part = Part::new(cache);
    match file.kind() {
        MediaKind::Photo => photo(file, max_side.max(1), &part.0).ok()?,
        MediaKind::Video => {
            let ffmpeg = ffmpeg?;
            let length = file.info.duration_ms;
            let length = length.or_else(|| ffmpeg.duration_ms(&file.path, &Cancel::default()));
            // Some clips are shorter than they say.
            [moment(length.unwrap_or(0)), 0]
                .into_iter()
                .find_map(|at| ffmpeg.still(&file.path, at, max_side.max(2), &part.0).ok())?;
        }
    }
    // Another thread may have made the same preview meanwhile, and on Windows a
    // reader may have it open: then this one is not needed.
    if fs::rename(&part.0, &to).is_ok() || to.is_file() {
        Some(to)
    } else {
        None
    }
}

/// Where in a video its still is: past a black start, and the same for copies, whose
/// lengths differ by a few frames. Most lengths are near a whole second, so rounding
/// to one gives both the same number.
fn moment(length_ms: u64) -> u64 {
    (length_ms + 500) / 1000 * 300
}

fn key(file: &MediaFile, max_side: u32) -> String {
    let mut hasher = blake3::Hasher::new();
    hasher.update(&[VERSION]);
    hasher.update(file.path.as_os_str().as_encoded_bytes());
    // No path holds a zero, so no two keys run together.
    hasher.update(&[0]);
    hasher.update(&file.size.to_le_bytes());
    hasher.update(&file.modified_ms.unwrap_or(i64::MIN).to_le_bytes());
    hasher.update(&max_side.to_le_bytes());
    hasher.finalize().to_hex()[..32].to_owned()
}

fn photo(file: &MediaFile, max_side: u32, to: &Path) -> io::Result<()> {
    let raster = decode(&file.path, file.format, max_side, &Cancel::default())
        .map_err(|error| io::Error::other(format!("{error:?}")))?;
    let (w, h) = raster.size();
    let k = (f64::from(max_side) / f64::from(w.max(h))).min(1.0);
    let side = |length: u32| ((f64::from(length) * k).round() as u32).max(1);
    let small = raster.resized(side(w), side(h));
    let mut out = io::BufWriter::new(fs::File::create(to)?);
    let quality = if max_side < COMPARED_FROM { 88 } else { 95 };
    JpegEncoder::new_with_quality(&mut out, quality)
        .encode_image(&small)
        .map_err(io::Error::other)?;
    out.into_inner()
        .map_err(io::IntoInnerError::into_error)
        .map(drop)
}

/// A name of its own for a file being written, removed again if it is still there.
struct Part(PathBuf);

impl Part {
    fn new(folder: &Path) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        Self(folder.join(format!("{}-{n}.part", std::process::id())))
    }
}

impl Drop for Part {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

#[cfg(test)]
mod tests;
