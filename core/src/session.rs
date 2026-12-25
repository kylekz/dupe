//! A whole scan: list, match identical files, match by looks, with progress and cancelling.

use std::{path::PathBuf, sync::Arc};

use crate::{MatchLevel, ScanReport, scan::ScanOptions};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Stage {
    #[default]
    Listing,
    Identical,
    Photos,
    Videos,
    Done,
}

/// A group found so far, for the scanning screen.
#[derive(Debug, Clone, PartialEq)]
pub struct GroupPreview {
    /// One of its files.
    pub path: PathBuf,
    pub copies: usize,
    pub level: MatchLevel,
}

/// A moment of a running scan.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Snapshot {
    pub stage: Stage,
    /// Files read so far, of `total`. Never goes down; `total` is 0 until listing ends.
    pub done: usize,
    pub total: usize,
    /// The file being read, relative to the root.
    pub current: Option<PathBuf>,
    /// The last few files read, newest last.
    pub recent: Vec<PathBuf>,
    pub groups: Vec<GroupPreview>,
    pub skipped: usize,
}

/// Shared by the scan's threads and whoever watches it. Cheap to clone.
#[derive(Debug, Clone, Default)]
pub struct Progress(Arc<Inner>);

#[derive(Debug, Default)]
struct Inner {
    cancelled: std::sync::atomic::AtomicBool,
    snapshot: std::sync::Mutex<Snapshot>,
}

impl Progress {
    pub fn new() -> Self {
        Self::default()
    }

    /// Asks the scan to stop soon.
    pub fn cancel(&self) {
        self.0
            .cancelled
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.cancelled.load(std::sync::atomic::Ordering::Relaxed)
    }

    pub fn snapshot(&self) -> Snapshot {
        self.0
            .snapshot
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Changes what [`snapshot`](Self::snapshot) returns. Keep `change` short.
    pub fn update(&self, change: impl FnOnce(&mut Snapshot)) {
        change(&mut self.0.snapshot.lock().unwrap_or_else(|e| e.into_inner()));
    }
}

#[derive(Debug)]
pub enum ScanError {
    Cancelled,
    /// The folder itself could not be read.
    Root(std::io::Error),
}

/// Runs a scan to its end on this thread (and rayon's). Reads files only.
pub fn run_scan(options: &ScanOptions, progress: &Progress) -> Result<ScanReport, ScanError> {
    let _ = (options, progress);
    todo!()
}
