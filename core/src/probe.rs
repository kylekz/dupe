//! Dimensions, duration and metadata, from a file's headers.

use std::path::Path;

use crate::{Format, MediaInfo};

/// Reads what the headers say. Fields it cannot tell stay `None`; errors only
/// when the file cannot be opened or read.
pub fn probe(path: &Path, format: Format) -> std::io::Result<MediaInfo> {
    let _ = (path, format);
    todo!()
}
