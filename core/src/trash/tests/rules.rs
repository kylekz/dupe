//! Names, places and what does not need a move.

use super::*;

#[test]
fn names_follow_windows_rules() {
    for name in [
        "!trash",
        "Dupe trash",
        " leading",
        ".hidden",
        "COM",
        "COM10",
        "console",
        "nul-1",
        "LPTX",
        "Abfall für später",
        "ごみ箱",
        &"x".repeat(255),
    ] {
        assert_eq!(check_name(name), Ok(()), "{name}");
    }
    let table = [
        ("", NameProblem::Empty),
        (".", NameProblem::Reserved),
        ("..", NameProblem::Reserved),
        ("nul", NameProblem::Reserved),
        ("CON.txt", NameProblem::Reserved),
        ("aux .photos", NameProblem::Reserved),
        ("Com1", NameProblem::Reserved),
        ("lpt9.a.b", NameProblem::Reserved),
        ("COM²", NameProblem::Reserved),
        ("a/b", NameProblem::Character('/')),
        (r"..\up", NameProblem::Character('\\')),
        ("what?", NameProblem::Character('?')),
        ("C:", NameProblem::Character(':')),
        ("tab\there", NameProblem::Character('\t')),
        ("nul\0l", NameProblem::Character('\0')),
        ("trash.", NameProblem::Ending),
        ("trash ", NameProblem::Ending),
        ("...", NameProblem::Ending),
        ("   ", NameProblem::Ending),
    ];
    for (name, problem) in table {
        assert_eq!(check_name(name), Err(problem), "{name:?}");
    }
    assert_eq!(check_name(&"x".repeat(256)), Err(NameProblem::TooLong));
    // One such letter is two UTF-16 units.
    assert_eq!(check_name(&"𝄞".repeat(127)), Ok(()));
    assert_eq!(check_name(&"𝄞".repeat(128)), Err(NameProblem::TooLong));
}

#[test]
fn destinations() {
    let root = Path::new("root");
    let rel: PathBuf = ["2024", "May", "a.jpg"].iter().collect();
    let at = |place: &TrashPlace, rel: &Path| destination(root, place, rel);
    assert_eq!(
        at(&in_scanned(), &rel),
        root.join("!trash").join("2024").join("May").join("a.jpg")
    );
    assert_eq!(
        at(&beside(), &rel),
        root.join("2024").join("May").join("!trash").join("a.jpg")
    );
    assert_eq!(
        at(&beside(), Path::new("a.jpg")),
        root.join("!trash").join("a.jpg")
    );
    let bin = Path::new("bin");
    assert_eq!(at(&folder(bin), &rel), bin.join(&rel));
}

#[test]
fn no_relative_path_leads_out_of_the_trash_folder() {
    let root = Path::new("root");
    for place in [in_scanned(), beside(), folder(Path::new("bin"))] {
        for rel in ["../../a.jpg", "/a.jpg", "./a.jpg"] {
            let path = destination(root, &place, Path::new(rel));
            assert_eq!(path, destination(root, &place, Path::new("a.jpg")), "{rel}");
        }
    }
}

#[test]
fn a_trash_folder_cannot_hold_the_scanned_one() {
    let world = World::new();
    let root = world.path("Pictures");
    fs::create_dir_all(&root).unwrap();
    let check = |path: &Path| check_place(&root, &folder(path));

    assert_eq!(check(&root), Err(PlaceProblem::HoldsScanned));
    assert_eq!(check(&root.join("")), Err(PlaceProblem::HoldsScanned));
    assert_eq!(check(world.root()), Err(PlaceProblem::HoldsScanned));
    assert_eq!(check(Path::new("bin")), Err(PlaceProblem::NotFull));
    assert_eq!(check(Path::new("")), Err(PlaceProblem::NotFull));
    let around = world.path("new").join("..").join("Pictures");
    assert_eq!(check(&around), Err(PlaceProblem::NotFull));
    assert_eq!(check(&root.join("sorted out")), Ok(()));
    assert_eq!(check(&world.path("Pictures 2")), Ok(()));
    assert_eq!(check(&world.path("not there/yet")), Ok(()));
    assert_eq!(
        check_place(&root, &TrashPlace::InScanned { name: "a/b".into() }),
        Err(PlaceProblem::Name(NameProblem::Character('/')))
    );

    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(world.root(), world.path("link")).unwrap();
        assert_eq!(
            check(&world.path("link/Pictures")),
            Err(PlaceProblem::HoldsScanned)
        );
        assert_eq!(check(&world.path("link/Pictures/bin")), Ok(()));
        // A trash folder that is a link back up.
        std::os::unix::fs::symlink(&root, root.join("!trash")).unwrap();
        let problem = check_place(&root, &in_scanned());
        assert_eq!(problem, Err(PlaceProblem::HoldsScanned));
        fs::remove_file(root.join("!trash")).unwrap();
    }
    #[cfg(windows)]
    {
        let upper = root.to_str().unwrap().to_uppercase();
        assert_eq!(check(Path::new(&upper)), Err(PlaceProblem::HoldsScanned));
        assert_eq!(
            check(Path::new(r"D:\nul\trash")),
            Err(PlaceProblem::Name(NameProblem::Reserved))
        );
        assert_eq!(
            check(Path::new(r"D:\trash.")),
            Err(PlaceProblem::Name(NameProblem::Ending))
        );
        assert_eq!(check(Path::new(r"\trash")), Err(PlaceProblem::NotFull));
        assert_eq!(check(Path::new(r"\\nas\photos\trash")), Ok(()));
    }

    // And a clean-up asks before it touches anything.
    let a = world.write("Pictures/a.jpg", "same");
    let b = world.write("Pictures/b.jpg", "same");
    let error = world
        .journal()
        .execute(&root, &folder(&root), &[ask(&a, &b)], &[], &mut |_| {})
        .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    assert!(a.exists());
    assert!(world.journal().batches().is_empty());
}

#[test]
fn marks_go_before_the_extension_and_never_make_a_name_too_long() {
    let mark = |name: &str, mark: &str| {
        let path = marked(&Path::new("d").join(name), mark);
        assert_eq!(path.parent(), Some(Path::new("d")));
        path.file_name().unwrap().to_str().unwrap().to_owned()
    };
    assert_eq!(mark("photo.jpg", " (2)"), "photo (2).jpg");
    assert_eq!(mark("photo", " (2)"), "photo (2)");
    assert_eq!(mark(".jpg", " (2)"), ".jpg (2)");
    assert_eq!(mark("a.b.jpg", " (restored)"), "a.b (restored).jpg");
    let long = mark(&format!("{}é.jpg", "x".repeat(249)), " (10)");
    assert_eq!(units(long.as_ref()), 255);
    assert!(long.ends_with("x (10).jpg"), "{long}");
}

#[test]
fn paths_compare_as_the_system_compares_them() {
    use paths::{below, key, same};
    let base = Path::new("/a/b");
    assert!(same(base, Path::new("/a/b/")));
    assert_eq!(below(base, Path::new("/a/b/c/d")), Some("c/d".into()));
    assert_eq!(below(base, Path::new("/a/b")), Some("".into()));
    assert_eq!(below(base, Path::new("/a/bc")), None);
    assert_eq!(key(Path::new("/a/b/")), key(base));
    if cfg!(windows) {
        let base = Path::new(r"C:\Users\Zoë\Pictures");
        assert!(same(base, Path::new(r"\\?\c:\users\ZOË\pictures")));
        assert!(same(base, Path::new("c:/Users/zoë/Pictures/")));
        assert!(!same(base, Path::new(r"D:\Users\Zoë\Pictures")));
        assert_eq!(
            below(base, Path::new(r"c:\USERS\zoë\pictures\Trip\a.jpg")),
            Some(r"Trip\a.jpg".into())
        );
        let share = Path::new(r"\\nas\photos");
        assert!(same(share, Path::new(r"\\?\UNC\NAS\Photos\")));
        assert_eq!(below(share, Path::new(r"\\NAS\photos\a")), Some("a".into()));
        assert_eq!(key(Path::new(r"C:\")), r"C:\");
    } else {
        assert!(!same(base, Path::new("/A/b")));
    }
}

#[cfg(windows)]
#[test]
fn windows_paths_are_taken_as_written() {
    let real = |path: &str| sys::real(Path::new(path)).to_str().unwrap().to_owned();
    assert_eq!(real(r"C:\a\b.jpg"), r"\\?\C:\a\b.jpg");
    assert_eq!(real("C:/a/./b.jpg."), r"\\?\C:\a\b.jpg.");
    assert_eq!(real(r"C:\"), r"\\?\C:\");
    assert_eq!(real(r"\\nas\photos\a"), r"\\?\UNC\nas\photos\a");
    assert_eq!(real(r"\\?\C:\a "), r"\\?\C:\a ");
    assert_eq!(real(r"C:\a\..\b"), r"\\?\C:\b");
}
