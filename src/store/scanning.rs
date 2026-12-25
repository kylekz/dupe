//! One scan at a time: starting it, watching it, and taking in what it found.

use std::{io, path::PathBuf, time::Duration};

use dupe_core::{
    ScanReport, Skipped,
    scan::ScanOptions,
    session::{Progress, ScanError, Snapshot, Stage},
    settings::FolderSettings,
    trash::TrashPlace,
};
use nsh_core::{prelude::*, time::Instant};

use super::{Engine, Filter, Page, Shared, Store};
use crate::format;

/// The running scan: dropped from the store when it ends or is stopped.
#[derive(Clone)]
pub(super) struct Scan {
    progress: Progress,
    pace: Option<Pace>,
}

/// How fast a scan gets on.
#[derive(Clone, Copy)]
struct Pace {
    /// When files started to be read, and the share of the work done then.
    since: Instant,
    from: f32,
    /// The seconds left as last told, and when that was.
    left: Option<(f32, Instant)>,
}

/// The seconds left, when `measured` was told `passed` seconds after `told` was. A clock
/// that counts down and is put right little by little: the pace of a scan changes with
/// every large file, and nobody wants to see that.
fn steadied(told: Option<f32>, passed: f32, measured: f32) -> f32 {
    let Some(told) = told else {
        return measured;
    };
    let due = (told - passed).max(0.0);
    due + (measured - due) * (passed / 10.0).min(1.0)
}

/// What a scan is doing, in the order it does it.
pub const STAGES: [(Stage, &str); 4] = [
    (Stage::Listing, "List the files"),
    (Stage::Identical, "Match identical files"),
    (Stage::Photos, "Match pictures by how they look"),
    (Stage::Videos, "Match videos by sampled frames"),
];

impl Store {
    /// Scans the folder with its settings, and shows how it goes.
    pub fn start_scan(&self) {
        if self.is_moving_untracked() {
            self.say("Wait until the files have moved, then scan.");
            return;
        }
        if !untracked(|| self.may_scan()) {
            return;
        }
        self.stop_scan();
        self.scan_pressed.replace(Some(Instant::now()));
        let engine = self.engine();
        let root = self.folder.get_untracked();
        let settings = self.settings.get_untracked();
        let progress = Progress::new();
        self.scan.replace(Some(Scan {
            progress: progress.clone(),
            pace: None,
        }));
        batch(|| {
            self.snapshot.set(Snapshot::default());
            self.seconds_left.set(None);
            self.scanning.set(true);
            self.nothing.set(None);
            self.notice.set(None);
            self.page.set(Page::Scanning);
        });
        self.save();
        let this = *self;
        let watch = self
            .owner
            .run(|| set_interval(Duration::from_millis(200), move || this.poll()));
        self.task(async move {
            let watched = progress.clone();
            let result = blocking(move || {
                let options = scan_options(&*engine, root, &settings);
                let report = engine.scan(&options, &watched)?;
                // A drive that was pulled out leaves files that cannot be read and
                // no duplicates, which would look like a clean folder.
                if !report.skipped.is_empty() && engine.check_folder(&options.root).is_err() {
                    return Err(ScanError::Root(io::Error::other("it went away")));
                }
                Ok(report)
            })
            .await;
            watch.cancel();
            // Stopped, or another scan started: this one no longer counts.
            if progress.is_cancelled() {
                return;
            }
            this.poll();
            this.scan.replace(None);
            batch(|| {
                this.scanning.set(false);
                match result {
                    Ok(Ok(report)) => this.show(report),
                    Ok(Err(ScanError::Cancelled)) => this.page.set(Page::Start),
                    Ok(Err(ScanError::Root(error))) => {
                        log::error!("scan: {error}");
                        this.page.set(Page::Start);
                        this.say(if error.kind() == io::ErrorKind::InvalidInput {
                            // The engine's own words: it is not one to scan.
                            error.to_string()
                        } else {
                            format!(
                                "The scan stopped: {} can’t be read any more.",
                                this.folder_label()
                            )
                        });
                    }
                    Err(error) => {
                        log::error!("scan: {error}");
                        this.page.set(Page::Start);
                        this.say("The scan stopped because of a fault in Dupe. Nothing was moved.");
                    }
                }
            });
        });
    }

    /// Stops a running scan and forgets what it found.
    pub fn stop_scan(&self) {
        if let Some(scan) = self.scan.replace(None) {
            scan.progress.cancel();
            self.scanning.set(false);
            if self.page.get_untracked() == Page::Scanning {
                self.page.set(Page::Start);
            }
        }
    }

    fn poll(&self) {
        let snapshot = self.scan.with(|scan| {
            let scan = scan.as_mut()?;
            let snapshot = scan.progress.snapshot();
            let now = Instant::now();
            if snapshot.total > 0 && scan.pace.is_none() {
                scan.pace = Some(Pace {
                    since: now,
                    from: snapshot.share,
                    left: None,
                });
            }
            let left = scan.pace.as_mut().and_then(|pace| {
                let seconds = (now - pace.since).as_secs_f32();
                let done = snapshot.share - pace.from;
                // The first seconds say little about the rest.
                if seconds < 3.0 || done <= 0.0 {
                    return None;
                }
                let measured = seconds / done * (1.0 - snapshot.share);
                let (told, passed) = match pace.left {
                    Some((told, at)) => (Some(told), (now - at).as_secs_f32()),
                    None => (None, 0.0),
                };
                let left = steadied(told, passed, measured);
                pace.left = Some((left, now));
                Some(left as u64)
            });
            Some((snapshot, left))
        });
        let Some((snapshot, left)) = snapshot else {
            return;
        };
        batch(|| {
            self.seconds_left.set(left);
            self.snapshot.set(snapshot);
        });
    }

    /// Shows a scan that is not running, for a photograph of its page.
    #[cfg(debug_assertions)]
    pub(crate) fn pose_scan(&self, progress: Progress, seconds_left: u64) {
        let snapshot = progress.snapshot();
        self.scan.replace(Some(Scan {
            progress,
            pace: None,
        }));
        batch(|| {
            self.snapshot.set(snapshot);
            self.seconds_left.set(Some(seconds_left));
            self.scanning.set(true);
            self.page.set(Page::Scanning);
        });
    }

    pub fn is_scanning(&self) -> bool {
        self.scanning.get()
    }

    /// One value of the running scan (tracked; the scan is looked at five times a second).
    pub fn snapshot<T>(&self, read: impl FnOnce(&Snapshot) -> T) -> T {
        self.snapshot.with(read)
    }

    /// Reads the files left out by the running scan, or by the one that found
    /// nothing. Not tracked: their number is in the [`snapshot`](Self::snapshot).
    pub fn left_out<T>(&self, read: impl FnOnce(&[Skipped]) -> T) -> T {
        let running = self.scan.with(|s| s.as_ref().map(|s| s.progress.clone()));
        match running {
            Some(progress) => progress.left_out(read),
            None => self
                .nothing
                .with_untracked(|r| read(r.as_ref().map_or(&[], |r| &r.skipped))),
        }
    }

    /// One value of the last scan when it found no duplicates (tracked).
    pub fn found_nothing<T>(&self, read: impl FnOnce(&ScanReport) -> T) -> Option<T> {
        self.nothing.with(|r| r.as_deref().map(read))
    }

    /// `About 2 minutes left`, once that can be told.
    pub fn time_left(&self) -> Option<SharedString> {
        let seconds = self.seconds_left.get()?;
        Some(match seconds.div_ceil(60) {
            0 | 1 => "Less than a minute left".into(),
            m if m < 60 => format!("About {m} minutes left").into(),
            m => {
                let hours = (m + 30) / 60;
                format!("About {} left", format::plural(hours as usize, "hour")).into()
            }
        })
    }

    /// Takes in a finished scan and shows its review, or that it found nothing.
    pub fn show(&self, report: ScanReport) {
        self.engine().disk_changed();
        // A file may have changed since its preview was made.
        self.previews.clear();
        self.tidy_previews();
        let watching = matches!(self.page.get_untracked(), Page::Scanning | Page::Start);
        let next = if report.groups.is_empty() {
            Page::Scanning
        } else {
            Page::Review
        };
        let report = Some(Shared::new(report));
        let (report, nothing) = match next {
            Page::Review => (report, None),
            _ => (None, report),
        };
        batch(|| {
            self.scanned.replace(self.folder.get_untracked());
            self.report.set(report);
            self.nothing.set(nothing);
            self.picks.set(Shared::default());
            self.done.set(Shared::default());
            self.planned.set(Shared::default());
            self.moved.set(None);
            self.filter.set(Filter::All);
            if watching {
                self.page.set(next);
            } else {
                self.back.set(next);
            }
            self.replan();
        });
    }
}

fn scan_options(engine: &dyn Engine, root: PathBuf, settings: &FolderSettings) -> ScanOptions {
    let mut exclude = engine.trash_folders(&root);
    let mut exclude_names = Vec::new();
    match &settings.trash {
        TrashPlace::InScanned { name } => exclude.push(root.join(name)),
        TrashPlace::NextToFile { name } => exclude_names.push(name.clone()),
        TrashPlace::Folder { path } => exclude.push(path.clone()),
    }
    ScanOptions {
        root,
        level: settings.level,
        photos: settings.photos,
        videos: settings.videos,
        subfolders: settings.subfolders,
        skip_live_clips: settings.skip_live_clips,
        exclude,
        exclude_names,
    }
}

#[cfg(test)]
mod tests {
    use super::steadied;

    #[test]
    fn the_time_left_counts_down_and_is_put_right_slowly() {
        assert_eq!(steadied(None, 0.0, 50.0), 50.0);
        assert_eq!(steadied(Some(50.0), 5.0, 45.0), 45.0);
        // One slow file makes it look like four minutes for a moment.
        let mut left = 50.0;
        for _ in 0..5 {
            left = steadied(Some(left), 0.2, 240.0);
        }
        assert!(left < 75.0, "{left}");
        // When it does take four minutes, that is told before long.
        for _ in 0..150 {
            left = steadied(Some(left), 0.2, 240.0);
        }
        assert!((220.0..=240.0).contains(&left), "{left}");
    }
}
