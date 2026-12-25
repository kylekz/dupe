//! Whether a scan can start: its folder can be read, there is something to
//! look for, and the duplicates have a place to go.

use std::{
    io,
    path::{Path, PathBuf},
    time::Duration,
};

use dupe_core::trash::{PlaceProblem, TrashPlace};
use nsh_core::{element::desktop::current_window, prelude::*};

use super::Store;
use crate::format;

/// The name a trash folder starts with.
const TRASH_NAME: &str = "!trash";
/// How often a folder that has a problem is looked at again: a drive may be plugged in.
const AGAIN: Duration = Duration::from_secs(2);
/// How long a folder may take to answer before the page says that it waits.
const SLOW: Duration = Duration::from_millis(800);

/// Why a folder cannot be scanned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FolderProblem {
    /// Nothing is there, or its drive is not connected.
    Missing,
    NotAFolder,
    Unreadable,
}

/// What is known of the chosen folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FolderState {
    /// It was asked and has not answered; `slow` when it takes its time, as a
    /// network share can.
    Asked {
        slow: bool,
    },
    Ready,
    Problem(FolderProblem),
}

/// Whether `folder` can be scanned. A share that is gone can take half a
/// minute to say so: never on the UI's thread.
pub fn look_at_folder(folder: &Path) -> Result<(), FolderProblem> {
    match std::fs::read_dir(folder) {
        Ok(_) => Ok(()),
        // Windows has more than one error for listing a file.
        Err(_) if std::fs::metadata(folder).is_ok_and(|it| !it.is_dir()) => {
            Err(FolderProblem::NotAFolder)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Err(FolderProblem::Missing),
        Err(_) => Err(FolderProblem::Unreadable),
    }
}

/// How long the settings stay as they are before the folder is searched for
/// photos: not at each letter of a name.
const TYPED: Duration = Duration::from_millis(400);

/// Photos of the user's own in what is to be the trash folder of `place`.
#[derive(Clone, PartialEq)]
struct Hidden {
    folder: PathBuf,
    place: TrashPlace,
    photos: PathBuf,
}

/// What the disk last said, and about what.
#[derive(Clone, PartialEq)]
struct Seen {
    folder: PathBuf,
    folder_problem: Option<FolderProblem>,
    place: TrashPlace,
    place_problem: Option<PlaceProblem>,
}

#[derive(Clone, Copy)]
pub(super) struct Ready {
    seen: Signal<Option<Seen>>,
    slow: Signal<bool>,
    hidden: Signal<Option<Hidden>>,
    /// Counts the looks at the disk, and which of them answered last.
    asked: Stored<u64>,
    answered: Stored<u64>,
    /// A trash folder's name as it is typed for a folder, while it cannot be one.
    typed: Signal<Option<(PathBuf, SharedString)>>,
    ffmpeg: Signal<Option<bool>>,
    ffmpeg_asked: Stored<bool>,
}

impl Ready {
    pub(super) fn new() -> Self {
        Self {
            seen: signal(None),
            slow: signal(false),
            hidden: signal(None),
            asked: stored(0),
            answered: stored(0),
            typed: signal(None),
            ffmpeg: signal(None),
            ffmpeg_asked: stored(false),
        }
    }
}

impl Store {
    /// Whether the chosen folder is there and can be read.
    pub fn folder_state(&self) -> FolderState {
        let folder = self.folder.get();
        let problem = self.ready.seen.with(|seen| {
            let seen = seen.as_ref().filter(|seen| seen.folder == folder);
            seen.map(|seen| seen.folder_problem)
        });
        match problem {
            Some(None) => FolderState::Ready,
            Some(Some(problem)) => FolderState::Problem(problem),
            None => FolderState::Asked {
                slow: self.ready.slow.get(),
            },
        }
    }

    /// Why duplicates cannot go where the settings say, or to the name being typed.
    pub fn place_problem(&self) -> Option<SharedString> {
        let place = self.settings.with(|s| s.trash.clone());
        if !matches!(place, TrashPlace::Folder { .. })
            && let Some(problem) = self.name_problem(&self.trash_name())
        {
            return Some(problem);
        }
        let folder = self.folder.get();
        self.ready.seen.with(|seen| {
            let seen = seen
                .as_ref()
                .filter(|seen| seen.folder == folder && seen.place == place)?;
            Some(seen.place_problem?.to_string().into())
        })
    }

    /// What scans leave out besides duplicates while the trash place is as
    /// set: photos the user has there already.
    pub fn hidden_photos(&self) -> Option<SharedString> {
        let place = self.settings.with(|s| s.trash.clone());
        let folder = self.folder.get();
        self.ready.hidden.with(|hidden| {
            let hidden = hidden.as_ref();
            let hidden = hidden.filter(|h| h.folder == folder && h.place == place)?;
            Some(
                format!(
                    "{} already has photos or videos of yours. They won’t be scanned while it is the trash folder.",
                    format::path(&hidden.photos)
                )
                .into(),
            )
        })
    }

    /// Whether [`start_scan`](Self::start_scan) starts one.
    pub fn may_scan(&self) -> bool {
        self.folder_state() == FolderState::Ready
            && self.setting(|s| s.photos || s.videos)
            && self.place_problem().is_none()
    }

    /// The trash folder's name as its field shows it, which may not be a name yet.
    pub fn trash_name(&self) -> SharedString {
        let folder = self.folder.get();
        let typed = self.ready.typed.with(|typed| {
            let typed = typed.as_ref().filter(|(of, _)| *of == folder);
            typed.map(|(_, name)| name.clone())
        });
        typed.unwrap_or_else(|| {
            self.settings.with(|s| match &s.trash {
                TrashPlace::InScanned { name } | TrashPlace::NextToFile { name } => {
                    name.clone().into()
                }
                TrashPlace::Folder { .. } => TRASH_NAME.into(),
            })
        })
    }

    /// Takes what is typed as the trash folder's name. One that cannot be a
    /// name only shows in the field: the settings keep the last good one.
    pub fn name_trash(&self, typed: &str) {
        if self.name_problem(typed).is_some() {
            let folder = self.folder.get_untracked();
            self.ready
                .typed
                .set(Some((folder, typed.to_owned().into())));
            return;
        }
        batch(|| {
            self.ready.typed.set(None);
            self.change(|s| {
                if let TrashPlace::InScanned { name } | TrashPlace::NextToFile { name } =
                    &mut s.trash
                {
                    typed.clone_into(name);
                }
            });
        });
    }

    /// Whether ffmpeg is there to compare re-saved videos; `None` until that is known.
    pub fn has_ffmpeg(&self) -> Option<bool> {
        self.ready.ffmpeg.get()
    }

    /// Keeps [`folder_state`](Self::folder_state) and
    /// [`place_problem`](Self::place_problem) up to date for as long as the
    /// component lives that calls it in its body.
    pub fn keep_checking(&self) {
        let this = *self;
        let place = computed(move || this.setting(|s| s.trash.clone()));
        effect(move || {
            place.with(|_| ());
            this.folder.with(|_| ());
            untracked(|| this.check());
        });
        current_window().on_focus_change(move |focused| {
            if focused {
                this.check();
            }
        });
        set_interval(AGAIN, move || {
            let wrong = this.ready.seen.with_untracked(|seen| {
                let seen = seen.as_ref();
                seen.is_some_and(|s| s.folder_problem.is_some() || s.place_problem.is_some())
            });
            if wrong && this.ready.asked.get() == this.ready.answered.get() {
                this.check();
            }
        });
        this.look_for_ffmpeg();
    }

    /// Looks at the folder and the trash place in the background.
    fn check(&self) {
        let this = *self;
        let ready = self.ready;
        let asked = ready.asked.with(|n| {
            *n += 1;
            *n
        });
        let engine = self.engine();
        let folder = self.folder.get_untracked();
        let place = self.settings.with_untracked(|s| s.trash.clone());
        self.task(async move {
            let seen = blocking(move || Seen {
                folder_problem: engine.check_folder(&folder).err(),
                place_problem: engine.check_place(&folder, &place).err(),
                folder,
                place,
            })
            .await;
            // Another folder was chosen meanwhile.
            if ready.asked.get() != asked {
                return;
            }
            ready.answered.replace(asked);
            match seen {
                Ok(seen) => batch(|| {
                    ready.seen.set(Some(seen));
                    ready.slow.set(false);
                }),
                Err(error) => log::error!("the folder could not be looked at: {error}"),
            }
        });
        // By itself, as it can take longer and holds nothing up.
        self.task(async move {
            timer(TYPED).await;
            if ready.asked.get() != asked {
                return;
            }
            let engine = this.engine();
            let folder = this.folder.get_untracked();
            let place = this.settings.with_untracked(|s| s.trash.clone());
            let hidden = blocking(move || {
                let photos = engine.hidden_photos(&folder, &place)?;
                Some(Hidden {
                    folder,
                    place,
                    photos,
                })
            })
            .await;
            if ready.asked.get() == asked {
                ready.hidden.set(hidden.ok().flatten());
            }
        });
        self.task(async move {
            timer(SLOW).await;
            if ready.asked.get() == asked && ready.answered.get() != asked {
                this.ready.slow.set(true);
            }
        });
    }

    fn look_for_ffmpeg(&self) {
        if self.ready.ffmpeg_asked.replace(true) {
            return;
        }
        let ffmpeg = self.ready.ffmpeg;
        let engine = self.engine();
        self.task(async move {
            match blocking(move || engine.has_ffmpeg()).await {
                Ok(found) => ffmpeg.set(Some(found)),
                Err(error) => log::error!("ffmpeg could not be looked for: {error}"),
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_is_looked_at_before_it_is_scanned() {
        let dir = std::env::temp_dir().join(format!("dupe-ready-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.jpg");
        std::fs::write(&file, b"x").unwrap();
        assert_eq!(look_at_folder(&dir), Ok(()));
        assert_eq!(look_at_folder(&file), Err(FolderProblem::NotAFolder));
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(look_at_folder(&dir), Err(FolderProblem::Missing));
    }
}
