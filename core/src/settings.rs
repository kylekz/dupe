//! What dupe remembers, for each scanned folder.

use std::{
    collections::BTreeMap,
    io,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Map, Value};

use crate::{
    MatchLevel,
    rules::{Rule, RuleSet},
    trash::{TrashPlace, paths, read_whole, set_aside, write_whole},
};

#[cfg(test)]
mod tests;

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
    #[serde(with = "paths::text::option")]
    pub last_folder: Option<PathBuf>,
    /// By folder, compared without case on Windows.
    folders: BTreeMap<String, FolderSettings>,
    /// The folder in `folders` that was changed last.
    recent: Option<String>,
}

impl Settings {
    /// Reads `file`; the defaults when it is missing or damaged (a damaged one is
    /// kept beside it as `.bad`). What another version wrote and this one does
    /// not know falls back to its default, field by field.
    pub fn load(file: &Path) -> Self {
        let text = match read_whole(file) {
            Ok(text) => text,
            Err(error) => {
                if error.kind() != io::ErrorKind::NotFound {
                    set_aside(file);
                }
                return Self::default();
            }
        };
        // Notepad puts a byte order mark in front.
        let text = text.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&text);
        let Ok(mut fields) = serde_json::from_slice::<Map<String, Value>>(text) else {
            set_aside(file);
            return Self::default();
        };
        let folders = match fields.remove("folders") {
            Some(Value::Object(folders)) => folders,
            _ => Map::new(),
        };
        let mut settings: Self = known_fields(fields);
        for (folder, value) in folders {
            if let Value::Object(value) = value {
                let folder = paths::key(Path::new(&folder));
                settings.folders.insert(folder, folder_settings(value));
            }
        }
        settings
    }

    /// Writes `file` whole or not at all.
    pub fn save(&self, file: &Path) -> io::Result<()> {
        let mut settings = self.clone();
        for folder in settings.folders.values_mut() {
            // JSON has no way to write these, and one must not keep the rest from being saved.
            (folder.rules.preferred_folders).retain(|folder| folder.to_str().is_some());
        }
        if let Some(folder) = file.parent() {
            std::fs::create_dir_all(folder)?;
        }
        write_whole(file, &serde_json::to_vec_pretty(&settings)?)
    }

    /// The folder's own settings, or those of the folder used last, or the defaults.
    /// Preferred folders are the scanned folder's own, so another folder does not get them.
    pub fn of(&self, folder: &Path) -> FolderSettings {
        if let Some(own) = self.folders.get(&paths::key(folder)) {
            return own.clone();
        }
        let last = self.last_folder.as_deref().map(paths::key);
        let mut settings = last
            .and_then(|last| self.folders.get(&last))
            .or_else(|| self.folders.get(self.recent.as_ref()?))
            .cloned()
            .unwrap_or_default();
        settings.rules.preferred_folders.clear();
        settings
    }

    pub fn set(&mut self, folder: &Path, settings: FolderSettings) {
        let folder = paths::key(folder);
        self.folders.insert(folder.clone(), settings);
        self.recent = Some(folder);
    }
}

fn folder_settings(mut fields: Map<String, Value>) -> FolderSettings {
    if let Some(Value::Object(mut rules)) = fields.remove("rules") {
        if let Some(Value::Array(order)) = rules.get_mut("order") {
            let mut known = Vec::new();
            order.retain(|rule| match Rule::deserialize(rule) {
                Ok(rule) if !known.contains(&rule) => {
                    known.push(rule);
                    true
                }
                _ => false,
            });
        }
        let rules: RuleSet = known_fields(rules);
        if let Ok(rules) = serde_json::to_value(rules) {
            fields.insert("rules".into(), rules);
        }
    }
    known_fields(fields)
}

/// `T` with each of `fields` that it can read, and its default for the others.
fn known_fields<T: Default + Serialize + DeserializeOwned>(fields: Map<String, Value>) -> T {
    let Ok(Value::Object(mut whole)) = serde_json::to_value(T::default()) else {
        return T::default();
    };
    for (name, value) in fields {
        let Some(default) = whole.get(&name).cloned() else {
            continue;
        };
        whole.insert(name.clone(), value);
        if T::deserialize(&whole).is_err() {
            whole.insert(name, default);
        }
    }
    T::deserialize(whole).unwrap_or_default()
}
