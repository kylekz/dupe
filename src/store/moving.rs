//! Moving files to the trash folder.

use std::{
    collections::HashMap,
    io,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use dupe_core::{
    FileId, ScanReport,
    trash::{Batch, MoveRequest, RenameRequest, Report, Trouble},
};
use nsh_core::prelude::*;

use super::{
    Done, Moved, Planned, Shared, Store, Work,
    trash::{in_trash, in_trash_size},
};

/// Two presses closer than this are one double press.
const DOUBLE_PRESS: Duration = Duration::from_secs(1);

impl Store {
    /// Files moving now.
    pub fn moving(&self) -> Option<Work> {
        self.moving.get()
    }

    pub(super) fn is_moving_untracked(&self) -> bool {
        self.moving.with_untracked(Option::is_some)
            || self.restoring.with_untracked(Option::is_some)
    }

    /// The last clean-up, to say what it did and to undo it.
    pub fn moved(&self) -> Option<Shared<Moved>> {
        self.moved.get()
    }

    /// Why the last clean-up left `file` where it was, or a kept one under its old name.
    pub fn stayed(&self, file: FileId) -> Option<Trouble> {
        self.moved.with(|moved| {
            let moved = moved.as_ref()?;
            let why = moved.stayed.get(&file).or_else(|| moved.unnamed.get(&file));
            why.cloned()
        })
    }

    /// Moves what the plan says, in the background. Nothing while the plan
    /// on screen is not the one of the current rules, or not of the folder on screen.
    pub fn move_files(&self) {
        let Some(report) = self.report.get_untracked() else {
            return;
        };
        let planned = self.planned.get_untracked();
        let scanned = self.scanned.get();
        if self.scanning.get_untracked() {
            self.say("Wait until the scan is done, or stop it, before files move.");
            return;
        }
        if self.is_moving_untracked()
            || self.folder.with_untracked(|f| *f != scanned)
            || !untracked(|| self.is_planned())
            || planned.plan.moves.is_empty()
        {
            return;
        }
        // A quick scan ends before the second press of a double press on its
        // button, and the button that moves files is in the same place, with
        // the same keys.
        if (self.scan_pressed.get()).is_some_and(|at| at.elapsed() < DOUBLE_PRESS) {
            return;
        }
        let path = |id: FileId| {
            untracked(|| self.path_of(id)).unwrap_or_else(|| report.files[id].path.clone())
        };
        let moves: Vec<_> = planned
            .plan
            .moves
            .iter()
            .map(|m| MoveRequest {
                path: path(m.file),
                size: report.files[m.file].size,
                modified_ms: report.files[m.file].modified_ms,
                kept: path(m.kept),
                kept_size: report.files[m.kept].size,
                kept_modified_ms: report.files[m.kept].modified_ms,
            })
            .collect();
        let renames: Vec<_> = planned
            .plan
            .renames
            .iter()
            .map(|r| RenameRequest {
                path: path(r.file),
                new_name: r.new_name.clone(),
            })
            .collect();
        let engine = self.engine();
        let root = report.root.clone();
        let place = self.settings.with_untracked(|s| s.trash.clone());
        let work = Counter::start(self, self.moving, moves.len());
        let this = *self;
        self.notice.set(None);
        self.task(async move {
            this.previews.hold().await;
            let counted = work.count.clone();
            let mover = engine.clone();
            let result = blocking(move || {
                let mut on_file = |done: usize| counted.store(done, Ordering::Relaxed);
                mover.execute(&root, &place, &moves, &renames, &mut on_file)
            })
            .await;
            // Read by itself, so that a fault in the move does not hide what moved.
            let batches = blocking(move || {
                engine.disk_changed();
                engine.batches()
            })
            .await;
            work.stop();
            batch(|| {
                this.moving.set(None);
                match result {
                    Ok(Ok((moved, outcome))) => {
                        this.after_move(&report, &planned, moved, outcome);
                    }
                    Ok(Err(error)) => {
                        log::error!("moving: {error}");
                        this.say(not_moved(&error));
                    }
                    Err(error) => {
                        log::error!("moving: {error}");
                        let known = this.batches.get_untracked();
                        let mut new = batches.iter().flatten();
                        let new = new.find(|b| !known.iter().any(|k| k.id == b.id));
                        if let Some(moved) = new.filter(|b| b.root == report.root) {
                            this.after_move(&report, &planned, moved.clone(), Report::default());
                        }
                        this.say("The move stopped because of a fault in Dupe. The trash folder shows what moved.");
                    }
                }
                if let Ok(batches) = batches {
                    this.set_batches(batches);
                }
            });
            // Now they are asked for where the files are.
            this.previews.release();
            this.close_if_asked();
        });
    }

    fn after_move(
        &self,
        report: &Shared<ScanReport>,
        planned: &Planned,
        moved: Batch,
        outcome: Report,
    ) {
        if self.report.get_untracked().as_ref() != Some(report) {
            // Another scan's review took its place.
            return;
        }
        // By the paths that were asked for: before `done` takes in the new names.
        let trouble = |files: &mut dyn Iterator<Item = FileId>| -> HashMap<FileId, Trouble> {
            if outcome.failed.is_empty() {
                return HashMap::new();
            }
            let why: HashMap<_, _> = outcome.failed.iter().map(|(p, t)| (p, t)).collect();
            files
                .filter_map(|id| {
                    let path = untracked(|| self.path_of(id))?;
                    Some((id, (*why.get(&path)?).clone()))
                })
                .collect()
        };
        let stayed = trouble(&mut planned.plan.moves.iter().map(|m| m.file));
        let unnamed = trouble(&mut planned.plan.renames.iter().map(|r| r.file));
        self.change_done(|done| done.add(report, &planned.plan, &moved));
        let (mut files, mut bytes) = in_trash_size(&moved);
        let mut batch = moved;
        if files == 0
            && let Some(last) = self.moved.get_untracked()
        {
            // A try that moved nothing leaves the last clean-up to be undone.
            (files, bytes, batch) = (last.files, last.bytes, last.batch.clone());
        }
        self.moved.set(Some(Shared::new(Moved {
            batch,
            files,
            bytes,
            failed: outcome.failed,
            stayed,
            unnamed,
        })));
        self.replan();
    }

    pub(super) fn change_done<T>(&self, change: impl FnOnce(&mut Done) -> T) -> T {
        let mut done = self.done.with_untracked(|d| (**d).clone());
        let answer = change(&mut done);
        self.previews.follow(done.moved());
        self.done.set(Shared::new(done));
        answer
    }

    /// Puts back every file of the last clean-up.
    pub fn undo(&self) {
        if let Some(moved) = self.moved.get_untracked() {
            self.restore(vec![(moved.batch.id.clone(), in_trash(&moved.batch))]);
        }
    }
}

/// Shows how many files a background thread is through, ten times a second.
pub(super) struct Counter {
    pub(super) count: Arc<AtomicUsize>,
    watch: Spawned<()>,
}

impl Counter {
    pub(super) fn start(store: &Store, shown: Signal<Option<Work>>, total: usize) -> Self {
        let count = Arc::new(AtomicUsize::new(0));
        shown.set(Some(Work { done: 0, total }));
        let watched = count.clone();
        let watch = store.owner.run(|| {
            set_interval(Duration::from_millis(100), move || {
                shown.set(Some(Work {
                    done: watched.load(Ordering::Relaxed).min(total),
                    total,
                }));
            })
        });
        Self { count, watch }
    }

    pub(super) fn stop(self) {
        self.watch.cancel();
    }
}

/// Why a whole move did not begin.
fn not_moved(error: &io::Error) -> String {
    match error.kind() {
        io::ErrorKind::WouldBlock => {
            "Nothing was moved. Dupe is moving files in another window: wait until it is done, then try again.".into()
        }
        // The trash place was turned down.
        io::ErrorKind::InvalidInput => format!("Nothing was moved. {error}"),
        _ => "Nothing was moved: Dupe could not write its own record of the move first.".into(),
    }
}
