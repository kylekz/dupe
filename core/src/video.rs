//! Video frames, through ffmpeg when it is installed.

use std::path::{Path, PathBuf};

use crate::fingerprint::{Fingerprint, FingerprintError};

/// An ffmpeg on this machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ffmpeg {
    pub ffmpeg: PathBuf,
}

impl Ffmpeg {
    /// Looks next to dupe's own executable, then on the `PATH`. On Windows it
    /// must never flash a console window (`CREATE_NO_WINDOW` on every spawn).
    pub fn find() -> Option<Self> {
        todo!()
    }

    /// The fingerprints of five frames spread over the video.
    pub fn frames(
        &self,
        path: &Path,
        duration_ms: u64,
    ) -> Result<Vec<Fingerprint>, FingerprintError> {
        let _ = (path, duration_ms);
        todo!()
    }

    /// Writes one frame as a JPEG at most `max_side` wide or tall.
    pub fn still(&self, path: &Path, at_ms: u64, max_side: u32, to: &Path) -> std::io::Result<()> {
        let _ = (path, at_ms, max_side, to);
        todo!()
    }
}
