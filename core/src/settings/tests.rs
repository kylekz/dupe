use std::fs;

use super::*;

fn settings(name: &str) -> FolderSettings {
    FolderSettings {
        trash: TrashPlace::NextToFile { name: name.into() },
        level: MatchLevel::Identical,
        videos: false,
        rules: RuleSet {
            order: vec![Rule::Older, Rule::Size],
            preferred_folders: vec!["Trips".into()],
            tidy_names: false,
        },
        ..FolderSettings::default()
    }
}

#[test]
fn saved_and_read_again() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("not there yet").join("settings.json");
    assert_eq!(Settings::load(&file), Settings::default());

    let mut saved = Settings {
        last_folder: Some("/photos/2024".into()),
        ..Settings::default()
    };
    saved.set(Path::new("/photos"), settings("bin"));
    saved.set(Path::new("/other"), FolderSettings::default());
    saved.save(&file).unwrap();
    assert_eq!(Settings::load(&file), saved);
    saved.set(Path::new("/photos"), settings("another"));
    saved.save(&file).unwrap();
    assert_eq!(Settings::load(&file), saved);
    let names: Vec<_> = fs::read_dir(file.parent().unwrap()).unwrap().collect();
    assert_eq!(names.len(), 1, "{names:?}");
}

#[test]
fn a_folder_without_settings_gets_those_used_last() {
    let mut all = Settings::default();
    let new = Path::new("/new");
    assert_eq!(all.of(new), FolderSettings::default());

    all.set(Path::new("/a"), settings("a"));
    all.set(Path::new("/b"), settings("b"));
    let mut expected = settings("b");
    // Those are folders of the other one.
    expected.rules.preferred_folders.clear();
    assert_eq!(all.of(new), expected);
    all.last_folder = Some("/a".into());
    expected.trash = TrashPlace::NextToFile { name: "a".into() };
    assert_eq!(all.of(new), expected);
    // The new folder may be the last one already.
    all.last_folder = Some(new.into());
    expected.trash = TrashPlace::NextToFile { name: "b".into() };
    assert_eq!(all.of(new), expected);
    assert_eq!(all.of(Path::new("/a")), settings("a"));
}

#[test]
fn a_folder_is_the_same_with_a_separator_at_the_end() {
    let mut all = Settings::default();
    all.set(Path::new("/photos/"), settings("bin"));
    all.set(Path::new("/other"), FolderSettings::default());
    assert_eq!(all.of(Path::new("/photos")), settings("bin"));
    assert_eq!(all.of(Path::new("/photos//")), settings("bin"));
    if cfg!(windows) {
        all.set(Path::new(r"D:\Fotos Zoë\"), settings("d"));
        assert_eq!(all.of(Path::new("d:/FOTOS ZOË")), settings("d"));
        assert_eq!(all.of(Path::new(r"\\?\D:\fotos zoë")), settings("d"));
        all.set(Path::new(r"D:\"), settings("drive"));
        assert_eq!(all.of(Path::new(r"d:\")), settings("drive"));
    } else {
        assert_ne!(all.of(Path::new("/Photos")), settings("bin"));
    }
}

#[test]
fn a_damaged_file_is_kept() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("settings.json");
    let at = |name: &str| fs::read_to_string(folder.path().join(name)).unwrap();
    for text in [r#"{"last_folder": "C:"#, "", "[]"] {
        fs::write(&file, text).unwrap();
        // One copy, however often the app starts before it saves.
        for _ in 0..3 {
            assert_eq!(Settings::load(&file), Settings::default());
        }
    }
    assert_eq!(at("settings.json.bad"), r#"{"last_folder": "C:"#);
    assert_eq!(at("settings.json.bad2"), "");
    assert_eq!(at("settings.json.bad3"), "[]");
    Settings::default().save(&file).unwrap();
    assert_eq!(Settings::load(&file), Settings::default());
    assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 4);
}

#[test]
fn other_versions_are_read_field_by_field() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("settings.json");
    let text = r#"{
        "last_folder": "/photos",
        "theme": "dark",
        "folders": {
            "/photos/": {
                "trash": { "Folder": { "path": "/bin" } },
                "level": "Telepathic",
                "videos": false,
                "sound": true,
                "rules": {
                    "order": ["Size", "Sharpness", "Older", "Size"],
                    "tidy_names": "maybe",
                    "seed": 4
                }
            },
            "/a": { "trash": { "Moon": {} }, "photos": false },
            "/b": 7
        }
    }"#;
    // As Notepad saves it.
    fs::write(&file, format!("\u{feff}{text}")).unwrap();
    let read = Settings::load(&file);
    assert_eq!(read.last_folder, Some("/photos".into()));
    let expected = FolderSettings {
        trash: TrashPlace::Folder {
            path: "/bin".into(),
        },
        videos: false,
        rules: RuleSet {
            order: vec![Rule::Size, Rule::Older],
            ..RuleSet::default()
        },
        ..FolderSettings::default()
    };
    assert_eq!(read.of(Path::new("/photos")), expected);
    let expected = FolderSettings {
        photos: false,
        ..FolderSettings::default()
    };
    assert_eq!(read.of(Path::new("/a")), expected);
    // The next save drops what this version does not know, so there is a copy.
    read.save(&file).unwrap();
    assert_eq!(Settings::load(&file), read);
    let kept = fs::read_to_string(folder.path().join("settings.json.bad")).unwrap();
    assert_eq!(kept, format!("\u{feff}{text}"));
    assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 2);
}

#[cfg(unix)]
#[test]
fn folders_that_are_not_unicode() {
    use std::os::unix::ffi::OsStrExt;
    let odd = Path::new(std::ffi::OsStr::from_bytes(b"/caf\xe9"));
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("settings.json");
    let mut own = settings("bin");
    own.trash = TrashPlace::Folder { path: odd.into() };
    let mut all = Settings {
        last_folder: Some(odd.into()),
        ..Settings::default()
    };
    all.set(odd, own.clone());
    let mut saved = all.clone();
    let mut with_odd = own.clone();
    with_odd.rules.preferred_folders.push(odd.into());
    saved.set(odd, with_odd);
    saved.save(&file).unwrap();
    assert_eq!(Settings::load(&file), all);
    assert_eq!(all.of(odd), own);
}
