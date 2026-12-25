//! The trash folder: what is in it, and the ways out of it.

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};

use dupe_core::{
    rules::Outcome,
    trash::{Batch, Entry, EntryState, Report, Trouble},
};
use nsh_core::prelude::*;

use super::{
    Engine, Moved, Page, Returned, Shared, Store, Work, moving::Counter, recycle, returned,
};
use crate::format;

impl Store {
    /// Every clean-up with files still in a trash folder, newest first.
    pub fn batches(&self) -> Shared<Vec<Batch>> {
        self.batches.get()
    }

    pub(super) fn reload_batches(&self) {
        let engine = self.engine();
        let this = *self;
        self.task(async move {
            if let Ok(batches) = blocking(move || engine.batches()).await {
                batch(|| this.set_batches(batches));
            }
        });
    }

    pub(super) fn set_batches(&self, batches: Vec<Batch>) {
        if let Some(moved) = self.moved.get_untracked() {
            // Some of it may have gone back, or to the system's trash.
            match batches.iter().find(|b| b.id == moved.batch.id) {
                Some(now) if *now == moved.batch => {}
                Some(now) => {
                    let (files, bytes) = in_trash_size(now);
                    self.moved.set(Some(Shared::new(Moved {
                        batch: now.clone(),
                        files,
                        bytes,
                        ..(*moved).clone()
                    })));
                }
                None if moved.files > 0 => self.moved.set(None),
                None => {}
            }
        }
        // Set only when it says something new, so the page keeps its rows.
        if self.batches.with_untracked(|now| **now != batches) {
            self.batches.set(Shared::new(batches));
        }
    }

    /// Files going back now, or being sent to the system's trash.
    pub fn restoring(&self) -> Option<Work> {
        self.restoring.get()
    }

    /// Puts one file back where it came from. It is kept from then on: a file
    /// asked back by itself is not to go again with the next move.
    pub fn restore_file(&self, batch: &str, entry: &Entry) {
        self.restore_and(vec![(batch.to_owned(), vec![entry.trashed.clone()])], true);
    }

    /// Puts back every file of one clean-up.
    pub fn restore_batch(&self, batch: &Batch) {
        self.restore(vec![(batch.id.clone(), in_trash(batch))]);
    }

    /// Puts back every file in the trash folders.
    pub fn restore_all(&self) {
        let all = self
            .batches
            .with_untracked(|b| b.iter().map(|b| (b.id.clone(), in_trash(b))).collect());
        self.restore(all);
    }

    pub(super) fn restore(&self, asked: Vec<(String, Vec<PathBuf>)>) {
        self.restore_and(asked, false);
    }

    /// `keep`: the files that come back are the user's pick.
    fn restore_and(&self, asked: Vec<(String, Vec<PathBuf>)>, keep: bool) {
        let total = asked.iter().map(|(_, files)| files.len()).sum();
        if total == 0 || self.is_moving_untracked() {
            return;
        }
        let engine = self.engine();
        let recorded = self.batches.get_untracked();
        let work = Counter::start(self, self.restoring, total);
        let this = *self;
        self.notice.set(None);
        self.task(async move {
            this.previews.hold().await;
            let counted = work.count.clone();
            let result = blocking(move || {
                let mut all = Report::default();
                let mut returned = Vec::new();
                for (id, files) in &asked {
                    let report = restore_in_steps(&*engine, id, files, &counted);
                    all.done.extend(report.done.iter().cloned());
                    all.elsewhere.extend(report.elsewhere.iter().cloned());
                    if let Some(batch) = recorded.iter().find(|b| b.id == *id) {
                        returned.push(Returned::restored(batch, report));
                    }
                }
                engine.disk_changed();
                (all, returned, engine.batches())
            })
            .await;
            work.stop();
            batch(|| {
                this.restoring.set(None);
                let Ok((all, returned, batches)) = result else {
                    this.reload_batches();
                    this.say("Putting files back stopped because of a fault in Dupe. The trash folder shows what is left.");
                    return;
                };
                this.after_restore(&all, keep);
                this.set_batches(batches);
                // The trash folder's page says it beside each file.
                if this.page.get_untracked() != Page::Trash
                    && let Some(summary) = returned::summary(&returned)
                {
                    this.say(summary);
                }
                this.returned.set(Shared::new(returned));
            });
            this.previews.release();
            this.close_if_asked();
        });
    }

    fn after_restore(&self, all: &Report, keep: bool) {
        let Some(report) = self.report.get_untracked() else {
            return;
        };
        let before = self.done.get_untracked();
        let back = self.change_done(|done| done.take_back(&report, all));
        if back.is_empty() {
            return;
        }
        if keep {
            let mut picks = self.picks.with_untracked(|p| (**p).clone());
            for (id, group) in report.groups.iter().enumerate() {
                let returned = group.files.iter().filter(|f| back.contains(f)).copied();
                let returned: Vec<_> = returned.collect();
                if let (false, Some(Outcome::Keep { files, .. })) =
                    (returned.is_empty(), before.settled.get(&id))
                {
                    picks
                        .entry(id)
                        .or_insert_with(|| files.clone())
                        .extend(returned);
                }
            }
            self.picks.set(Shared::new(picks));
        }
        self.replan();
    }

    /// What the last restore or emptying left to explain, by clean-up.
    pub fn returned(&self) -> Shared<Vec<Returned>> {
        self.returned.get()
    }

    /// A question is open over the page: Escape is its answer.
    pub fn is_asking(&self) -> bool {
        self.asking.get()
    }

    /// Asks, then sends every file in the trash folders to the system's own trash.
    pub fn empty_trash(&self) {
        let batches = self.batches.get_untracked();
        let files: Vec<_> = batches.iter().flat_map(in_trash).collect();
        let total = files.len();
        if total == 0 || self.is_moving_untracked() || self.asking.get_untracked() {
            return;
        }
        let this = *self;
        self.task(async move {
            this.asking.set(true);
            let sure = crate::ui::confirm(
                format!("Send {} to {}?", format::plural(total, "file"), crate::format::SYSTEM_TRASH),
                if cfg!(windows) {
                    "Dupe can’t put them back after this, only the Recycle Bin can. Windows asks you first about any file it would have to delete instead."
                } else {
                    "Dupe can’t put them back after this, only the system trash can."
                },
                "Empty trash folder",
            )
            .await;
            this.asking.set(false);
            if !sure || this.is_moving_untracked() {
                return;
            }
            if this.batches.get_untracked() != batches {
                this.say("The trash folder changed in the meantime, so nothing was sent. Look at it again.");
                return;
            }
            this.notice.set(None);
            this.restoring.set(Some(Work { done: 0, total }));
            this.previews.hold().await;
            let sent = recycle::send(files, move |done| {
                this.restoring.set(Some(Work { done, total }));
            })
            .await;
            let returned = batches.iter().filter_map(|b| Returned::not_sent(b, &sent));
            let returned: Vec<_> = returned.collect();
            let engine = this.engine();
            let forgotten = blocking(move || {
                let sent: HashSet<_> = sent.gone.into_iter().collect();
                for batch in batches.iter() {
                    let mut gone = in_trash(batch);
                    gone.retain(|path| sent.contains(path));
                    if let Err(error) = engine.forget(&batch.id, &gone) {
                        log::error!("the record of moved files: {error}");
                    }
                }
                engine.batches()
            })
            .await;
            batch(|| {
                this.restoring.set(None);
                this.returned.set(Shared::new(returned));
                match forgotten {
                    Ok(batches) => this.set_batches(batches),
                    Err(_) => this.reload_batches(),
                }
            });
            this.previews.release();
            this.close_if_asked();
        });
    }

    /// Shows a path in Explorer, Finder or the file manager.
    pub fn reveal(&self, path: PathBuf) {
        let this = *self;
        let label = format::path(&path);
        // Explorer takes no path of 260 characters or more: show the folder it is deep in.
        let short = |p: &&Path| !cfg!(windows) || p.as_os_str().len() < 259;
        let shown = path.ancestors().find(short).unwrap_or(&path);
        let shown = reveal_path(shown.to_owned());
        self.task(async move {
            if let Err(error) = shown.await {
                log::error!("{label}: {error}");
                this.say(format!(
                    "{label} could not be shown. It may have been moved."
                ));
            }
        });
    }

    /// Opens a picture or a video in the program the system has for it, or a folder in Explorer.
    pub fn open(&self, path: PathBuf) {
        let this = *self;
        let label = format::name(&path);
        let opened = open_path(path);
        self.task(async move {
            if let Err(error) = opened.await {
                log::error!("{label}: {error}");
                this.say(format!(
                    "{label} could not be opened. It may have been moved, or no program is set to open it."
                ));
            }
        });
    }
}

/// Restores `files` of one clean-up and counts them. The engine tells how far
/// it is only by returning, and goes over its whole record each time: so few
/// files at once while they are slow, and more and more while they are quick.
fn restore_in_steps(
    engine: &dyn Engine,
    batch: &str,
    mut files: &[PathBuf],
    counted: &AtomicUsize,
) -> Report {
    let mut report = Report::default();
    let mut step = 4;
    while !files.is_empty() {
        let (now, later) = files.split_at(step.min(files.len()));
        let started = std::time::Instant::now();
        match engine.restore(batch, now) {
            Ok(part) => {
                report.done.extend(part.done);
                report.failed.extend(part.failed);
                report.elsewhere.extend(part.elsewhere);
            }
            Err(error) => {
                // It is about the record, not these files: the rest would fare no better.
                let why = Trouble::Other(error.to_string());
                let failed = files.iter().map(|file| (file.clone(), why.clone()));
                report.failed.extend(failed);
                counted.fetch_add(files.len(), Ordering::Relaxed);
                break;
            }
        }
        counted.fetch_add(now.len(), Ordering::Relaxed);
        files = later;
        if started.elapsed() < Duration::from_millis(500) {
            step *= 4;
        }
    }
    report
}

fn still_in_trash(batch: &Batch) -> impl Iterator<Item = &Entry> {
    let entries = batch.entries.iter();
    entries.filter(|e| e.state == EntryState::InTrash)
}

pub(super) fn in_trash(batch: &Batch) -> Vec<PathBuf> {
    still_in_trash(batch).map(|e| e.trashed.clone()).collect()
}

/// How many files, and how large together.
pub(super) fn in_trash_size(batch: &Batch) -> (usize, u64) {
    let size = still_in_trash(batch).map(|e| e.size).sum();
    (still_in_trash(batch).count(), size)
}
