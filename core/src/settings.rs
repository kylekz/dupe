//! What dupe remembers, for each scanned folder.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use crate::{MatchLevel, rules::RuleSet, trash::TrashPlace};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FolderSettings {
    pub trash: TrashPlace,
    pub level: MatchLevel,
    pub photos: bool,
    pub videos: bool,
    pub subfolders: bool,
    pub skip_live_clips: bool,
    pub rules: RuleSet,
}

impl Default for FolderSettings {
    fn default() -> Self {
        Self {
            trash: TrashPlace::default(),
            level: MatchLevel::Resaved,
            photos: true,
            videos: true,
            subfolders: true,
            skip_live_clips: true,
            rules: RuleSet::default(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub last_folder: Option<PathBuf>,
    /// By folder, compared without case on Windows.
    folders: BTreeMap<String, FolderSettings>,
}

impl Settings {
    /// Reads `file`; the defaults when it is missing or damaged (a damaged one is
    /// kept beside it as `.bad`).
    pub fn load(file: &Path) -> Self {
        let _ = file;
        todo!()
    }

    /// Writes `file` whole or not at all.
    pub fn save(&self, file: &Path) -> std::io::Result<()> {
        let _ = file;
        todo!()
    }

    /// The folder's own settings, or those of the folder used last, or the defaults.
    pub fn of(&self, folder: &Path) -> FolderSettings {
        let _ = folder;
        todo!()
    }

    pub fn set(&mut self, folder: &Path, settings: FolderSettings) {
        let _ = (folder, settings);
        todo!()
    }
}
