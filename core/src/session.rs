//! A whole scan: list, match identical files, match by looks, with progress and cancelling.

use std::{path::PathBuf, sync::Arc};

use crate::{MatchLevel, ScanReport, Skipped, scan::ScanOptions};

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
    /// How many files were left out: [`Progress::left_out`] has them.
    pub skipped: usize,
}

/// Shared by the scan's threads and whoever watches it. Cheap to clone.
#[derive(Debug, Clone, Default)]
pub struct Progress(Arc<Inner>);

#[derive(Debug, Default)]
struct Inner {
    cancelled: std::sync::atomic::AtomicBool,
    snapshot: std::sync::Mutex<Snapshot>,
    left_out: std::sync::Mutex<Vec<Skipped>>,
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

    /// Notes files as left out, and counts them in [`Snapshot::skipped`].
    pub fn leave_out(&self, files: impl IntoIterator<Item = Skipped>) {
        let count = {
            let mut left_out = self.0.left_out.lock().unwrap_or_else(|e| e.into_inner());
            left_out.extend(files);
            left_out.len()
        };
        self.update(|snapshot| snapshot.skipped = snapshot.skipped.max(count));
    }

    /// Reads the files left out so far. They are not in the snapshot: a folder
    /// kept in the cloud has thousands. Keep `read` short.
    pub fn left_out<T>(&self, read: impl FnOnce(&[Skipped]) -> T) -> T {
        read(&self.0.left_out.lock().unwrap_or_else(|e| e.into_inner()))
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SkipReason;

    #[test]
    fn files_left_out_are_kept_and_counted() {
        let progress = Progress::new();
        let skipped = |name: &str| Skipped {
            path: name.into(),
            reason: SkipReason::Unreadable,
        };
        progress.leave_out([skipped("a.jpg"), skipped("b.jpg")]);
        progress.leave_out([]);
        progress.leave_out([skipped("c.jpg")]);
        assert_eq!(progress.snapshot().skipped, 3);
        progress.left_out(|files| {
            assert_eq!(
                files,
                [skipped("a.jpg"), skipped("b.jpg"), skipped("c.jpg")]
            );
        });
    }
}
