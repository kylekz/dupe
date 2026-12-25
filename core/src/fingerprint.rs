//! What a picture looks like, small enough to compare with thousands of others.

use std::path::Path;

use crate::Format;

/// The side of [`Fingerprint::gray`].
pub const SIDE: usize = 64;

/// A picture boiled down: turned upright, stretched to a square.
#[derive(Debug, Clone, PartialEq)]
pub struct Fingerprint {
    /// A 64-bit difference hash, for finding candidates.
    pub hash: u64,
    /// `SIDE * SIDE` luma samples, for telling a re-save from a second shot.
    pub gray: Vec<u8>,
    /// Width / height of the upright picture.
    pub aspect: f32,
}

#[derive(Debug)]
pub enum FingerprintError {
    /// dupe cannot decode this format (most RAW files): compare it byte for byte only.
    Unsupported,
    /// The file is damaged or could not be read.
    Unreadable(String),
}

/// Decodes the photo at `path` (JPEG at a reduced scale) and fingerprints it.
pub fn photo(path: &Path, format: Format) -> Result<Fingerprint, FingerprintError> {
    let _ = (path, format);
    todo!()
}
