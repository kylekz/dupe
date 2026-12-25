//! Keeps the folder of previews small: every picture looked at leaves files in it.

use std::{
    fs,
    path::Path,
    time::{Duration, SystemTime},
};

/// How much of the drive previews may take, in bytes.
pub const LIMIT: u64 = 512 * 1024 * 1024;
/// A preview used this recently may be on screen: it stays, whatever the limit.
const IN_USE: Duration = Duration::from_secs(60 * 60);

/// Removes the previews that were used longest ago until the rest fit in
/// `limit`, and what a crash left half written. Only files right in `folder`
/// that dupe could have made there.
pub fn tidy(folder: &Path, limit: u64) {
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    let mut files: Vec<_> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let whole = match path.extension()?.to_str()? {
                "jpg" => true,
                "part" => false,
                _ => return None,
            };
            // Of the entry itself: a link is not a file.
            let metadata = entry.metadata().ok().filter(fs::Metadata::is_file)?;
            Some((metadata.modified().ok()?, metadata.len(), whole, path))
        })
        .collect();
    files.sort_by_key(|(used, ..)| std::cmp::Reverse(*used));
    let mut size = 0_u64;
    for (_, length, whole, path) in files {
        size = size.saturating_add(length);
        if (whole && size <= limit) || is_in_use(&path) {
            continue;
        }
        match fs::remove_file(&path) {
            Ok(()) => size -= length,
            // Next time, then.
            Err(error) => log::warn!("{}: {error}", path.display()),
        }
    }
}

/// Asked right before a file would go, as it may have been used since it was listed.
fn is_in_use(path: &Path) -> bool {
    age(path).is_none_or(|age| age < IN_USE)
}

/// How long ago it was used. A time to come is a clock that was set back: as far off, so as old.
fn age(path: &Path) -> Option<Duration> {
    let used = fs::metadata(path).and_then(|metadata| metadata.modified());
    let since = SystemTime::now().duration_since(used.ok()?);
    Some(since.unwrap_or_else(|ahead| ahead.duration()))
}

/// Notes that a preview is used: its write time says when.
pub fn used(path: &Path) {
    if age(path).is_some_and(|age| age > IN_USE / 2) {
        let now = SystemTime::now();
        let _ = fs::File::options()
            .write(true)
            .open(path)
            .and_then(|file| file.set_modified(now));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(folder: &Path, name: &str, size: usize, hours: u64) {
        let path = folder.join(name);
        fs::write(&path, vec![0; size]).unwrap();
        let used = SystemTime::now() - Duration::from_secs(hours * 3600);
        let file = fs::File::options().write(true).open(&path).unwrap();
        file.set_modified(used).unwrap();
    }

    fn names(folder: &Path) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(folder)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn what_was_used_longest_ago_goes_first() {
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path();
        file(folder, "today.jpg", 40, 3);
        file(folder, "yesterday.jpg", 40, 30);
        file(folder, "last-week.jpg", 40, 200);
        file(folder, "older.jpg", 10, 300);
        tidy(folder, 1000);
        assert_eq!(names(folder).len(), 4);
        tidy(folder, 100);
        assert_eq!(names(folder), ["older.jpg", "today.jpg", "yesterday.jpg"]);
        used(&folder.join("older.jpg"));
        tidy(folder, 50);
        assert_eq!(names(folder), ["older.jpg", "today.jpg"]);
    }

    #[test]
    fn a_preview_on_screen_and_what_is_not_a_preview_stay() {
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path();
        file(folder, "now.jpg", 40, 0);
        file(folder, "writing.part", 40, 0);
        file(folder, "left.part", 40, 5);
        file(folder, "notes.txt", 40, 500);
        fs::create_dir(folder.join("folder.jpg")).unwrap();
        tidy(folder, 0);
        assert_eq!(
            names(folder),
            ["folder.jpg", "notes.txt", "now.jpg", "writing.part"]
        );
        tidy(&folder.join("missing"), 0);
    }
}
