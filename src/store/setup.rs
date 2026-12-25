//! The folder to scan, and what dupe remembers of it.

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use dupe_core::{
    settings::FolderSettings,
    trash::{NameProblem, TrashPlace},
};
use nsh_core::prelude::*;

use super::{Page, Store, place_label};
use crate::format;

/// Settings on their way to the disk: one write at a time, the newest of each
/// folder. One stays in `waiting` until it is written.
#[derive(Default)]
pub(super) struct Saving {
    running: bool,
    waiting: Vec<(PathBuf, FolderSettings)>,
}

impl Store {
    pub fn folder(&self) -> PathBuf {
        self.folder.get()
    }

    /// The folder as a person writes it.
    pub fn folder_label(&self) -> SharedString {
        self.folder.with(|f| format::path(f)).into()
    }

    /// Sets up a scan of `folder` with what dupe remembers of it. A running scan stops.
    pub fn choose(&self, folder: PathBuf) {
        if self.is_moving_untracked() {
            self.say("Wait until the files have moved, then choose the folder again.");
            return;
        }
        self.stop_scan();
        batch(|| {
            self.settings.set(self.settings_of(&folder));
            self.folder.set(folder);
            self.nothing.set(None);
            self.notice.set(None);
            self.page.set(Page::Start);
        });
    }

    pub(super) fn settings_of(&self, folder: &Path) -> FolderSettings {
        let waiting = self.saving.with(|s| {
            let mut waiting = s.waiting.iter();
            waiting.find(|(f, _)| f == folder).map(|(_, s)| s.clone())
        });
        waiting.unwrap_or_else(|| self.engine().settings_of(folder))
    }

    /// Asks for a folder in the system's dialog, then [`choose`](Self::choose)s it.
    pub fn browse(&self) {
        let this = *self;
        let dialog = file_dialog()
            .title("Choose a folder to scan")
            .directory(self.folder.get_untracked())
            .open_folder();
        self.task(async move {
            match dialog.await {
                Ok(Some(folder)) => this.choose(folder),
                Ok(None) => {}
                Err(error) => {
                    log::error!("no folder dialog: {error}");
                    this.say(
                        "The folder dialog did not open. Drop a folder on this window instead.",
                    );
                }
            }
        });
    }

    /// What was dropped on the window: a folder, or a file in one.
    pub fn dropped(&self, uris: &[String]) {
        let Some(path) = uris.iter().find_map(|u| nsh_core::access::file_url_path(u)) else {
            self.say(format!(
                "That is not a folder on this computer or its network. Drop one from {}.",
                format::FILE_MANAGER
            ));
            return;
        };
        let this = *self;
        self.task(async move {
            let folder = blocking(move || {
                if path.is_dir() {
                    Some(path)
                } else {
                    path.parent().map(Path::to_owned)
                }
            })
            .await;
            if let Ok(Some(folder)) = folder {
                this.choose(folder);
            }
        });
    }

    /// One value of the folder's settings (tracked).
    pub fn setting<T>(&self, read: impl FnOnce(&FolderSettings) -> T) -> T {
        self.settings.with(read)
    }

    /// Changes the folder's settings and remembers them.
    pub fn change(&self, change: impl FnOnce(&mut FolderSettings)) {
        let before = self.settings.get_untracked();
        let mut settings = before.clone();
        change(&mut settings);
        if settings == before {
            return;
        }
        let rules = settings.rules != before.rules;
        batch(|| {
            self.settings.set(settings);
            if rules {
                self.replan();
            }
        });
        self.save();
    }

    /// Writes the folder's settings in the background.
    pub(super) fn save(&self) {
        let folder = self.folder.get_untracked();
        let settings = self.settings.get_untracked();
        let running = self.saving.with(|s| {
            s.waiting.retain(|(f, _)| *f != folder);
            s.waiting.push((folder, settings));
            std::mem::replace(&mut s.running, true)
        });
        if running {
            return;
        }
        let this = *self;
        self.task(async move {
            loop {
                let next = this.saving.with(|s| {
                    s.running = !s.waiting.is_empty();
                    s.waiting.first().cloned()
                });
                let Some(next) = next else {
                    return;
                };
                let engine = this.engine();
                let (folder, settings) = next.clone();
                let written = blocking(move || engine.remember(&folder, &settings)).await;
                // Unless it changed again meanwhile.
                this.saving.with(|s| s.waiting.retain(|kept| *kept != next));
                if let Ok(Err(error)) = written {
                    log::error!("settings: {error}");
                    this.say(
                        "Your settings could not be saved. They still apply until you close Dupe.",
                    );
                }
            }
        });
    }

    /// Waits until no change is on its way to the disk.
    pub(super) fn saved(&self) -> impl Future<Output = ()> + use<> {
        let saving = self.saving;
        async move {
            while saving.with(|s| s.running) {
                timer(Duration::from_millis(5)).await;
            }
        }
    }

    /// Asks for the folder [`TrashPlace::Folder`] moves to.
    pub fn browse_trash(&self) {
        let this = *self;
        let dialog = file_dialog().title("Choose a trash folder").open_folder();
        self.task(async move {
            match dialog.await {
                Ok(Some(path)) => this.change(|s| s.trash = TrashPlace::Folder { path }),
                Ok(None) => {}
                Err(error) => {
                    log::error!("no folder dialog: {error}");
                    this.say("The folder dialog did not open.");
                }
            }
        });
    }

    /// Why `name` cannot be a trash folder's name, for the field it is typed in.
    pub fn name_problem(&self, name: &str) -> Option<SharedString> {
        let problem = self.engine().check_name(name).err()?;
        Some(match problem {
            NameProblem::Empty => "Type a folder name.".into(),
            NameProblem::Character(c) if c.is_control() => {
                "A folder name can’t hold that character.".into()
            }
            NameProblem::Character(c) => format!("A folder name can’t hold {c}").into(),
            NameProblem::Ending => "A folder name can’t end in a dot or a space.".into(),
            NameProblem::Reserved => "Windows keeps that name for itself. Pick another.".into(),
            NameProblem::TooLong => "That name is too long.".into(),
        })
    }

    /// Where `rel`, a file relative to the scanned folder, would go.
    pub fn destination(&self, rel: &Path) -> PathBuf {
        let folder = self.folder.get();
        self.settings
            .with(|s| self.engine().destination(&folder, &s.trash, rel))
    }

    /// The trash place in a few words: `~/Pictures/!trash`, `!trash next to each file`.
    pub fn trash_label(&self) -> SharedString {
        let folder = self.folder.get();
        self.settings.with(|s| place_label(&folder, &s.trash))
    }
}
