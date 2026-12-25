//! Previews made in the background, the newest request first, so what just
//! scrolled into view does not wait for what scrolled out.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
};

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

type Key = (PathBuf, u32);

#[derive(Default)]
struct Queue {
    previews: HashMap<Key, Signal<Preview>>,
    waiting: Vec<Key>,
    running: usize,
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

    /// The preview of `path` (tracked), asked for the first time it is read.
    pub(super) fn get(&self, path: &Path, max_side: u32) -> Preview {
        let key = (path.to_owned(), max_side);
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
        });
    }

    fn start(&self) {
        // Decoding is heavy: leave cores to the scan and to the UI.
        let most = std::thread::available_parallelism().map_or(2, |n| (n.get() / 2).clamp(1, 4));
        let next = self.queue.with(|q| {
            if q.running >= most {
                return None;
            }
            let key = q.waiting.pop()?;
            q.running += 1;
            Some(key)
        });
        let Some(key) = next else { return };
        let this = *self;
        self.owner.run(|| {
            spawn(async move {
                let engine = this.engine.get();
                let (path, side) = key.clone();
                let made = blocking(move || engine.preview(&path, side)).await;
                let preview = match made {
                    Ok(Some(file)) => Preview::Ready(file.to_string_lossy().into_owned().into()),
                    Ok(None) => Preview::Failed,
                    Err(error) => {
                        log::error!("a preview could not be made: {error}");
                        Preview::Failed
                    }
                };
                let shown = this.queue.with(|q| {
                    q.running -= 1;
                    q.previews.get(&key).copied()
                });
                if let Some(shown) = shown {
                    shown.set(preview);
                }
                this.start();
            });
        });
    }
}
