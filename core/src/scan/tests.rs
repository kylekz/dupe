use std::{fs::File, time::Duration};

use tempfile::TempDir;

use super::*;

/// A folder with these files in it, each with something inside.
fn folder(files: &[&str]) -> TempDir {
    let root = tempfile::tempdir().unwrap();
    for name in files {
        write(root.path(), name, b"something");
    }
    root
}

fn write(root: &Path, name: &str, bytes: &[u8]) {
    let path = root.join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

fn options(root: &Path) -> ScanOptions {
    ScanOptions {
        root: root.to_owned(),
        level: MatchLevel::Resaved,
        photos: true,
        videos: true,
        subfolders: true,
        skip_live_clips: true,
        exclude: Vec::new(),
        exclude_names: Vec::new(),
    }
}

fn list(options: &ScanOptions) -> Listing {
    list_media(options, &Progress::new()).unwrap()
}

/// The files' paths from the root, with `/` on every system.
fn names(listing: &Listing) -> Vec<String> {
    let name = |file: &MediaFile| file.rel.to_str().unwrap().replace('\\', "/");
    listing.files.iter().map(name).collect()
}

#[test]
fn photos_and_videos_are_listed_in_order() {
    let root = folder(&[
        "b.jpg",
        "a/z.MOV",
        "a/B/c.HeiC",
        "notes.txt",
        "c.d/photo",
        "z.mkv",
    ]);
    write(root.path(), "a/empty.jpg", b"");
    let modified = UNIX_EPOCH + Duration::from_millis(1_556_714_096_250);
    let file = File::options().write(true).open(root.path().join("b.jpg"));
    file.unwrap().set_modified(modified).unwrap();

    let progress = Progress::new();
    let listing = list_media(&options(root.path()), &progress).unwrap();
    assert_eq!(names(&listing), ["a/B/c.HeiC", "a/z.MOV", "b.jpg", "z.mkv"]);
    assert_eq!(listing.skipped, []);
    let b = &listing.files[2];
    assert_eq!(b.path, root.path().join("b.jpg"));
    assert_eq!((b.format, b.size), (Format::Jpeg, 9));
    assert_eq!(b.modified_ms, Some(1_556_714_096_250));
    assert_eq!(b.info, MediaInfo::default());
    let snapshot = progress.snapshot();
    assert_eq!(snapshot.current, Some(PathBuf::from("a").join("B")));
    assert_eq!((snapshot.done, snapshot.total), (0, 0));
}

#[test]
fn only_what_was_asked_for_is_listed() {
    let root = folder(&["a.jpg", "b.mp4", "in/c.jpg"]);
    let all = options(root.path());
    let photos = ScanOptions {
        videos: false,
        ..all.clone()
    };
    assert_eq!(names(&list(&photos)), ["a.jpg", "in/c.jpg"]);
    let videos = ScanOptions {
        photos: false,
        ..all.clone()
    };
    assert_eq!(names(&list(&videos)), ["b.mp4"]);
    let top = ScanOptions {
        subfolders: false,
        ..all
    };
    assert_eq!(names(&list(&top)), ["a.jpg", "b.mp4"]);
}

#[test]
fn folders_of_the_system_and_of_other_programs_are_left_alone() {
    let root = folder(&[
        "$RECYCLE.BIN/S-1-5/a.jpg",
        "System Volume Information/a.jpg",
        ".thumbnails/a.jpg",
        "nas/@eaDir/a.jpg/SYNOPHOTO_THUMB_XL.jpg",
        "nas/#recycle/a.jpg",
        "Photos Library.photoslibrary/originals/0/a.heic",
        "in/Old.APLIBRARY/Masters/a.jpg",
        "in/Catalog Previews.lrdata/a.jpg",
        "._a.jpg",
        ".trashed-1700000000-a.jpg",
        "kept/a.jpg",
    ]);
    let listing = list(&options(root.path()));
    assert_eq!(names(&listing), ["kept/a.jpg"]);
    assert_eq!(listing.skipped, []);
}

#[test]
fn trash_folders_are_never_entered() {
    let root = folder(&[
        "a.jpg",
        "Dupe trash/a.jpg",
        "2019/!trash/a.jpg",
        "2019/deep/!trash/in/a.jpg",
        "2019/a.jpg",
        "other/Dupe trash/a.jpg",
        "other/one of ours.jpg",
        "!trash.jpg",
    ]);
    let options = ScanOptions {
        exclude: vec![
            root.path().join("Dupe trash"),
            root.path().join("other/one of ours.jpg"),
            "missing".into(),
            "".into(),
        ],
        exclude_names: vec!["!trash".into()],
        ..options(root.path())
    };
    let expected = [
        "!trash.jpg",
        "2019/a.jpg",
        "a.jpg",
        "other/Dupe trash/a.jpg",
    ];
    assert_eq!(names(&list(&options)), expected);

    // Whoever picks the trash, or a folder in it, is told why nothing is found.
    let as_root = |root: PathBuf| {
        let options = ScanOptions {
            root,
            ..options.clone()
        };
        list_media(&options, &Progress::new()).map(|listing| names(&listing))
    };
    for inside in ["Dupe trash", "2019/!trash", "2019/deep/!trash/in"] {
        assert!(as_root(root.path().join(inside)).is_err(), "{inside}");
    }
    assert_eq!(as_root(root.path().join("2019")).unwrap(), ["a.jpg"]);
}

#[cfg(windows)]
#[test]
fn trash_folders_are_known_in_any_case() {
    let root = folder(&["Dupe Trash/a.jpg", "in/!TRASH/a.jpg", "a.jpg"]);
    let options = ScanOptions {
        exclude: vec![root.path().join("dupe trash")],
        exclude_names: vec!["!trash".into()],
        ..options(root.path())
    };
    assert_eq!(names(&list(&options)), ["a.jpg"]);
}

#[cfg(unix)]
#[test]
fn links_are_not_followed() {
    use std::os::unix::fs::symlink;
    let root = folder(&["real/a.jpg"]);
    let elsewhere = folder(&["b.jpg"]);
    symlink(elsewhere.path(), root.path().join("folder link")).unwrap();
    symlink(root.path(), root.path().join("real/loop")).unwrap();
    symlink(elsewhere.path().join("b.jpg"), root.path().join("link.jpg")).unwrap();
    symlink("nowhere", root.path().join("broken.jpg")).unwrap();
    let listing = list(&options(root.path()));
    assert_eq!(names(&listing), ["real/a.jpg"]);
    assert_eq!(listing.skipped, []);

    // The scanned folder itself may be one, and the trash be known by its real path.
    let link = elsewhere.path().join("pictures");
    symlink(root.path(), &link).unwrap();
    let mut options = options(&link);
    assert_eq!(names(&list(&options)), ["real/a.jpg"]);
    options.exclude = vec![root.path().join("real")];
    assert_eq!(names(&list(&options)), [""; 0]);
}

#[cfg(unix)]
#[test]
fn names_that_are_not_unicode_are_listed() {
    use std::os::unix::ffi::OsStrExt;
    let root = folder(&[]);
    let name = OsStr::from_bytes(b"caf\xE9.jpg");
    // Some file systems refuse such a name.
    if fs::write(root.path().join(name), b"something").is_ok() {
        assert_eq!(list(&options(root.path())).files[0].rel, Path::new(name));
    }
}

#[cfg(unix)]
#[test]
fn a_folder_that_cannot_be_read_is_reported_and_the_rest_is_listed() {
    use std::os::unix::fs::PermissionsExt;
    let root = folder(&["a.jpg", "locked/b.jpg", "open/c.jpg"]);
    let locked = root.path().join("locked");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    // An administrator reads it all the same.
    let is_locked = fs::read_dir(&locked).is_err();
    let progress = Progress::new();
    let listing = list_media(&options(root.path()), &progress).unwrap();
    let as_root = list_media(&options(&locked), &progress);
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).unwrap();
    if is_locked {
        assert_eq!(names(&listing), ["a.jpg", "open/c.jpg"]);
        let reason = SkipReason::UnreadableFolder;
        assert_eq!(
            listing.skipped,
            [Skipped {
                path: locked,
                reason
            }]
        );
        assert_eq!(progress.snapshot().skipped, 1);
        progress.left_out(|files| assert_eq!(files, listing.skipped));
        assert!(as_root.is_err());
    }
}

#[test]
fn a_file_with_two_names_is_listed_once() {
    let root = folder(&["b/photo.jpg", "c/copy.jpg", "d.jpg"]);
    let path = |name: &str| root.path().join(name);
    // Copies keep the time, as in Explorer.
    let time = fs::metadata(path("b/photo.jpg")).unwrap().modified();
    for name in ["c/copy.jpg", "d.jpg"] {
        let file = File::options().write(true).open(path(name)).unwrap();
        file.set_modified(*time.as_ref().unwrap()).unwrap();
    }
    fs::create_dir(path("a")).unwrap();
    for (of, link) in [
        ("b/photo.jpg", "b/link.jpg"),
        ("b/photo.jpg", "z.jpg"),
        ("d.jpg", "a/d.jpg"),
    ] {
        fs::hard_link(path(of), path(link)).unwrap();
    }
    let listing = list(&options(root.path()));
    assert_eq!(names(&listing), ["a/d.jpg", "b/link.jpg", "c/copy.jpg"]);
    assert_eq!(listing.skipped, []);
}

#[test]
fn a_root_that_is_not_a_folder_is_an_error() {
    let root = folder(&["a.jpg"]);
    for name in ["missing", "a.jpg"] {
        assert!(list_media(&options(&root.path().join(name)), &Progress::new()).is_err());
    }
}

#[test]
fn cancelling_cuts_the_listing_short() {
    let root = folder(&["a.jpg", "in/b.jpg"]);
    let progress = Progress::new();
    progress.cancel();
    let listing = list_media(&options(root.path()), &progress).unwrap();
    assert_eq!(names(&listing), [""; 0]);
}

/// A real video of a second and a half, or one that says it runs for longer.
fn clip(seconds: Option<u32>) -> Vec<u8> {
    let mut bytes = include_bytes!("../probe/samples/turned.mov").to_vec();
    if let Some(seconds) = seconds {
        let header = bytes.windows(4).position(|kind| kind == b"mvhd").unwrap() + 4;
        bytes[header + 12..header + 16].copy_from_slice(&1u32.to_be_bytes());
        bytes[header + 16..header + 20].copy_from_slice(&seconds.to_be_bytes());
    }
    bytes
}

#[test]
fn clips_of_live_photos_are_left_out() {
    let root = folder(&["1.HEIC", "2.jpg", "3.jpeg", "4.HEIC", "5.png", "in/6.HEIC"]);
    for name in ["1.MOV", "2.MOV", "5.MOV", "6.MOV"] {
        write(root.path(), name, &clip(None));
    }
    write(root.path(), "3.MOV", &clip(Some(60)));
    write(root.path(), "4.MOV", b"no telling how long this is");
    write(root.path(), "1.mp4", &clip(None));

    let all = options(root.path());
    let videos = ["1.mp4", "3.MOV", "4.MOV", "5.MOV", "6.MOV"];
    let videos_only = ScanOptions {
        photos: false,
        ..all.clone()
    };
    assert_eq!(names(&list(&videos_only)), videos);
    let photos = 6;
    assert_eq!(list(&all).files.len(), videos.len() + photos);
    let with_clips = ScanOptions {
        skip_live_clips: false,
        ..all
    };
    assert_eq!(list(&with_clips).files.len(), videos.len() + photos + 2);
}

#[cfg(windows)]
mod on_windows {
    use std::os::windows::{ffi::OsStrExt, fs::MetadataExt};

    use super::*;

    fn set_attributes(path: &Path, attributes: u32) {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn SetFileAttributesW(name: *const u16, attributes: u32) -> i32;
        }
        let name: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: `name` ends in a NUL and lives through the call.
        assert_ne!(unsafe { SetFileAttributesW(name.as_ptr(), attributes) }, 0);
    }

    #[test]
    fn what_explorer_hides_is_left_out() {
        const HIDDEN: u32 = 2;
        const SYSTEM: u32 = 4;
        let root = folder(&["a.jpg", "hidden.jpg", "hidden/b.jpg", "own icon/c.jpg"]);
        for (name, attributes) in [
            ("hidden.jpg", HIDDEN),
            ("hidden", HIDDEN | SYSTEM),
            ("own icon", SYSTEM),
        ] {
            set_attributes(&root.path().join(name), attributes);
        }
        let listing = list(&options(root.path()));
        assert_eq!(names(&listing), ["a.jpg", "own icon/c.jpg"]);
        assert_eq!(listing.skipped, []);
    }

    #[test]
    fn files_in_the_cloud_only_are_reported_and_never_opened() {
        const OFFLINE: u32 = 0x1000;
        let root = folder(&["a.jpg", "b.jpg", "b.MOV"]);
        write(root.path(), "b.MOV", &clip(None));
        let cloud = root.path().join("b.jpg");
        set_attributes(&cloud, OFFLINE);
        // Wine does not keep the attribute.
        if fs::metadata(&cloud).unwrap().file_attributes() & OFFLINE == 0 {
            return;
        }
        let listing = list(&options(root.path()));
        // Its clip is left out all the same.
        assert_eq!(names(&listing), ["a.jpg"]);
        let reason = SkipReason::CloudOnly;
        assert_eq!(
            listing.skipped,
            [Skipped {
                path: cloud.clone(),
                reason
            }]
        );
        assert!(probe::probe(&cloud).is_err());
    }

    #[test]
    fn junctions_are_not_followed() {
        let root = folder(&["real/a.jpg"]);
        let link = root.path().join("junction");
        let made = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(&link)
            .arg(root.path().join("real"))
            .status();
        assert!(made.unwrap().success());
        assert_eq!(names(&list(&options(root.path()))), ["real/a.jpg"]);
    }

    #[test]
    fn long_paths_are_listed() {
        let root = folder(&[]);
        let deep: PathBuf = std::iter::repeat_n("a folder with a rather long name", 12).collect();
        let deep = fs::canonicalize(root.path()).unwrap().join(deep);
        fs::create_dir_all(&deep).unwrap();
        fs::write(deep.join("a.jpg"), b"something").unwrap();
        let listing = list(&options(root.path()));
        assert_eq!(listing.files.len(), 1);
        assert!(listing.files[0].path.as_os_str().len() > 260);
        assert!(probe::probe(&listing.files[0].path).is_ok());
    }

    #[test]
    fn a_folder_that_windows_would_mistake_for_another_is_reported() {
        let root = folder(&["trip/a.jpg"]);
        let verbatim = fs::canonicalize(root.path()).unwrap();
        fs::create_dir(verbatim.join("trip.")).unwrap();
        fs::write(verbatim.join("trip.").join("b.jpg"), b"something").unwrap();
        let listing = list(&options(root.path()));
        assert_eq!(names(&listing), ["trip/a.jpg"]);
        assert_eq!(listing.skipped.len(), 1);
    }

    #[test]
    fn paths_compare_however_they_are_written() {
        let same = |a: &str, b: &str| key(Path::new(a)) == key(Path::new(b));
        assert!(same(r"C:\Users\Me\Pictures", r"c:/users/me/PICTURES\"));
        assert!(same(r"D:\", r"\\?\d:\"));
        assert!(same(r"\\?\C:\Pictures", r"C:\pictures"));
        assert!(same(r"\\?\UNC\Server\Share\a", r"\\server\share\A"));
        assert!(same(r"C:\Fotos\Ärger", r"C:\fotos\ärger"));
        assert!(!same(r"C:\Pictures", r"D:\Pictures"));
        assert!(!same(r"C:\Pictures", r"C:\Pictures 2"));
    }
}
