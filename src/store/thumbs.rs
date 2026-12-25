//! Previews made in the background, the newest request first, so what just
//! scrolled into view does not wait for what scrolled out.

use std::{collections::HashMap, path::PathBuf, sync::Arc, time::Duration};

use dupe_core::FileId;
use nsh_core::prelude::*;

use super::Engine;

/// A preview's state.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum Preview {
    #[default]
    Pending,
    /// A file in the app's cache folder: never the original.
    Ready(SharedString),
    /// dupe cannot show this file.
    Failed,
}

impl Preview {
    pub fn src(&self) -> Option<SharedString> {
        match self {
            Self::Ready(path) => Some(path.clone()),
            _ => None,
        }
    }

    pub fn failed(&self) -> bool {
        *self == Self::Failed
    }
}

/// What a preview is of.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum Picture {
    /// A file of the report, and where the scan found it.
    Scanned(FileId, PathBuf),
    At(PathBuf),
}

type Key = (Picture, u32);

#[derive(Default)]
struct Queue {
    previews: HashMap<Key, Signal<Preview>>,
    waiting: Vec<Key>,
    running: usize,
    held: bool,
    /// Counts the times everything was forgotten.
    round: u64,
    /// Files of the report that are not where the scan found them any more.
    moved: HashMap<FileId, PathBuf>,
}

#[derive(Clone, Copy)]
pub(super) struct Previews {
    engine: Stored<Arc<dyn Engine>>,
    queue: Stored<Queue>,
    owner: Owner,
}

impl Previews {
    pub(super) fn new(engine: Stored<Arc<dyn Engine>>) -> Self {
        Self {
            engine,
            queue: stored(Queue::default()),
            owner: Owner::current(),
        }
    }

    /// The preview of `picture` (tracked), asked for the first time it is read.
    pub(super) fn get(&self, picture: Picture, max_side: u32) -> Preview {
        let key = (picture, max_side);
        let known = self.queue.with(|q| q.previews.get(&key).copied());
        if let Some(preview) = known {
            return preview.get();
        }
        let preview = self.owner.run(|| signal(Preview::Pending));
        self.queue.with(|q| {
            q.previews.insert(key.clone(), preview);
            q.waiting.push(key);
        });
        self.start();
        preview.get()
    }

    /// Forgets every preview: each is asked for again when it is next read.
    pub(super) fn clear(&self) {
        self.queue.with(|q| {
            q.previews.clear();
            q.waiting.clear();
            q.moved.clear();
            q.round += 1;
        });
    }

    /// Where files of the report are now, those the scan would not find where they were.
    pub(super) fn follow(&self, moved: HashMap<FileId, PathBuf>) {
        self.queue.with(|q| q.moved = moved);
    }

    /// Starts no more until [`release`](Self::release), and waits for those
    /// being made: they hold their file open, and Windows does not move an
    /// open file.
    pub(super) async fn hold(&self) {
        self.queue.with(|q| q.held = true);
        // A long video on a slow drive must not hold the move up for ever: a
        // file still open then stays where it is, and is reported.
        for _ in 0..250 {
            if self.queue.with(|q| q.running == 0) {
                break;
            }
            timer(Duration::from_millis(20)).await;
        }
    }

    pub(super) fn release(&self) {
        self.queue.with(|q| q.held = false);
        self.start();
    }

    /// Makes what waits, as many at once as the machine has room for.
    fn start(&self) {
        // Decoding is heavy: leave cores to the scan and to the UI.
        let most = std::thread::available_parallelism().map_or(2, |n| (n.get() / 2).clamp(1, 4));
        while let Some((key, path, round)) = self.queue.with(|q| {
            if q.held || q.running >= most {
                return None;
            }
            let key = q.waiting.pop()?;
            q.running += 1;
            let path = match &key.0 {
                Picture::Scanned(file, found) => q.moved.get(file).unwrap_or(found),
                Picture::At(path) => path,
            };
            Some((key.clone(), path.clone(), q.round))
        }) {
            let this = *self;
            self.owner.run(|| {
                spawn(async move {
                    let preview = this.make(path, key.1).await;
                    let shown = this.queue.with(|q| {
                        q.running -= 1;
                        // Forgotten since: the file may have changed.
                        let current = q.round == round;
                        current.then(|| q.previews.get(&key).copied()).flatten()
                    });
                    if let Some(shown) = shown {
                        shown.set(preview);
                    }
                    this.start();
                });
            });
        }
    }

    async fn make(&self, path: PathBuf, max_side: u32) -> Preview {
        let engine = self.engine.get();
        match blocking(move || engine.preview(&path, max_side)).await {
            Ok(Some(file)) => Preview::Ready(file.to_string_lossy().into_owned().into()),
            Ok(None) => Preview::Failed,
            Err(error) => {
                log::error!("a preview could not be made: {error}");
                Preview::Failed
            }
        }
    }
}
