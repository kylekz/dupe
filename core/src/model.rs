//! The types every part of dupe shares.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// An index into [`ScanReport::files`].
pub type FileId = usize;
/// An index into [`ScanReport::groups`].
pub type GroupId = usize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MediaKind {
    Photo,
    Video,
}

/// A file format, told by the extension (case-insensitive).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Format {
    Raw,
    Heic,
    Avif,
    Png,
    Tiff,
    Bmp,
    Jpeg,
    Webp,
    Gif,
    Mp4,
    Mov,
    Mkv,
    Webm,
    Avi,
    /// Any other video container dupe can only compare byte for byte or through ffmpeg.
    OtherVideo,
}

impl Format {
    /// The format of `path`, or `None` when it is not a photo or a video.
    pub fn of(path: &Path) -> Option<Self> {
        let extension = path.extension()?.to_str()?.to_ascii_lowercase();
        Some(match extension.as_str() {
            "dng" | "cr2" | "cr3" | "crw" | "nef" | "nrw" | "arw" | "srf" | "sr2" | "rw2"
            | "orf" | "raf" | "pef" | "srw" | "raw" | "rwl" | "3fr" | "iiq" => Self::Raw,
            "heic" | "heif" | "hif" => Self::Heic,
            "avif" => Self::Avif,
            "png" => Self::Png,
            "tif" | "tiff" => Self::Tiff,
            "bmp" => Self::Bmp,
            "jpg" | "jpeg" | "jpe" | "jfif" => Self::Jpeg,
            "webp" => Self::Webp,
            "gif" => Self::Gif,
            "mp4" | "m4v" => Self::Mp4,
            "mov" | "qt" => Self::Mov,
            "mkv" => Self::Mkv,
            "webm" => Self::Webm,
            "avi" => Self::Avi,
            "wmv" | "mpg" | "mpeg" | "3gp" | "3g2" | "mts" | "m2ts" | "flv" | "vob" => {
                Self::OtherVideo
            }
            _ => return None,
        })
    }

    pub fn kind(self) -> MediaKind {
        match self {
            Self::Mp4 | Self::Mov | Self::Mkv | Self::Webm | Self::Avi | Self::OtherVideo => {
                MediaKind::Video
            }
            _ => MediaKind::Photo,
        }
    }

    /// What the UI calls it.
    pub fn label(self) -> &'static str {
        match self {
            Self::Raw => "RAW",
            Self::Heic => "HEIC",
            Self::Avif => "AVIF",
            Self::Png => "PNG",
            Self::Tiff => "TIFF",
            Self::Bmp => "BMP",
            Self::Jpeg => "JPEG",
            Self::Webp => "WebP",
            Self::Gif => "GIF",
            Self::Mp4 => "MP4",
            Self::Mov => "MOV",
            Self::Mkv => "MKV",
            Self::Webm => "WebM",
            Self::Avi => "AVI",
            Self::OtherVideo => "Video",
        }
    }
}

/// What a file's headers say, read without decoding the picture.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MediaInfo {
    /// As shown: after any EXIF or container rotation.
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub duration_ms: Option<u64>,
    /// When it was taken, in milliseconds since 1970 of the camera's own clock
    /// (no time zone applied: only ever compared between files).
    pub taken_ms: Option<i64>,
    /// The camera's make or model is recorded.
    pub has_camera: bool,
    /// A GPS position is recorded.
    pub has_location: bool,
}

impl MediaInfo {
    pub fn pixels(&self) -> Option<u64> {
        Some(u64::from(self.width?) * u64::from(self.height?))
    }
}

/// A photo or video found by a scan.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MediaFile {
    pub path: PathBuf,
    /// `path` relative to the scanned folder.
    pub rel: PathBuf,
    pub format: Format,
    pub size: u64,
    /// Last write time, in milliseconds since 1970 UTC.
    pub modified_ms: Option<i64>,
    pub info: MediaInfo,
}

impl MediaFile {
    pub fn kind(&self) -> MediaKind {
        self.format.kind()
    }

    /// The file's name with its extension.
    pub fn name(&self) -> String {
        self.path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    }

    /// The folder it is in, relative to the scanned folder; empty at the top.
    pub fn folder(&self) -> &Path {
        self.rel.parent().unwrap_or(Path::new(""))
    }
}

/// How far a scan goes to call two files copies. Each level includes the ones before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum MatchLevel {
    /// Every byte matches.
    Identical,
    /// The same picture or video at another size, format or quality.
    Resaved,
    /// Bursts and second tries.
    Similar,
}

/// Files that are copies of each other.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Group {
    /// The loosest link in the group. Rules never decide a [`MatchLevel::Similar`] group.
    pub level: MatchLevel,
    /// Two or more, all of one [`MediaKind`], ordered by relative path.
    pub files: Vec<FileId>,
}

/// Why a scan left a file out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SkipReason {
    /// It could not be opened or read.
    Unreadable,
    /// It lives in the cloud only (OneDrive Files On-Demand); reading it would download it.
    CloudOnly,
}

/// A photo or video that a scan left out, or a folder that it could not look in.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Skipped {
    /// That of a folder ends in a separator, as only [`Self::folder`] writes it.
    pub path: PathBuf,
    pub reason: SkipReason,
}

impl Skipped {
    /// A folder that could not be opened, with who knows what in it.
    pub fn folder(path: &Path) -> Self {
        Self {
            path: path.join(""),
            reason: SkipReason::Unreadable,
        }
    }

    pub fn is_folder(&self) -> bool {
        let path = self.path.as_os_str().as_encoded_bytes();
        path.last()
            .is_some_and(|&end| std::path::is_separator(end.into()))
    }
}

/// What a scan found.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ScanReport {
    pub root: PathBuf,
    /// The files that are in a group, and no others.
    pub files: Vec<MediaFile>,
    pub groups: Vec<Group>,
    /// Every photo and video looked at, duplicates or not.
    pub scanned: usize,
    pub skipped: Vec<Skipped>,
    /// Re-saved videos were asked for but not compared, because ffmpeg was not found.
    pub videos_need_ffmpeg: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_skipped_folder_is_not_a_file() {
        let path = Path::new("photos").join("2024");
        let folder = Skipped::folder(&path);
        assert!(folder.is_folder());
        assert_eq!(folder.path, path);
        assert!(Skipped::folder(&path.join("")).is_folder());
        let file = Skipped { path, ..folder };
        assert!(!file.is_folder());
    }
}
