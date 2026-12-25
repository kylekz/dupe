//! Which files are copies of each other.

use std::path::Path;

use crate::{MatchLevel, MediaInfo, fingerprint::Fingerprint};

/// A BLAKE3 hash of the whole file.
pub fn content_hash(path: &Path) -> std::io::Result<[u8; 32]> {
    let _ = path;
    todo!()
}

/// How alike two photos are, or `None` when they are different pictures.
///
/// `Resaved` must be safe to act on without a person looking: two shots of a
/// burst are at most `Similar`, also when their metadata was stripped.
/// Different [`MediaInfo::taken_ms`] on both sides means two shots.
pub fn compare_photos(
    a: (&Fingerprint, &MediaInfo),
    b: (&Fingerprint, &MediaInfo),
) -> Option<MatchLevel> {
    let _ = (a, b);
    todo!()
}

/// As [`compare_photos`], over the frames of two videos of about the same length.
pub fn compare_videos(
    a: (&[Fingerprint], &MediaInfo),
    b: (&[Fingerprint], &MediaInfo),
) -> Option<MatchLevel> {
    let _ = (a, b);
    todo!()
}
