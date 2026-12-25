//! Clean-ups and restores as they should go, and everything that can be in the way.

use std::{cell::Cell, rc::Rc};

use super::*;

/// Two sets of copies in folders, and the requests for them.
fn library(world: &World) -> Vec<MoveRequest> {
    let kept = world.write("a.jpg", "one");
    let loser = world.write("2024/May/a.jpg", "one");
    let other = world.write("2024/a.jpg", "one");
    let video = world.write("clips/v.mp4", "a longer video");
    let copy = world.write("clips/v - Copy.mp4", "a longer video");
    world.write("alone.jpg", "nothing like it");
    vec![ask(&loser, &kept), ask(&other, &kept), ask(&copy, &video)]
}

pub(super) fn there_and_back(world: &World, place: &TrashPlace, trash: &Path) {
    let moves = library(world);
    let before = world.files();
    let folders_before = folders(world.root());
    let time = modified(&moves[0].path);

    let calls = Rc::new(Cell::new(0));
    let counted = calls.clone();
    let (batch, report) = world
        .journal()
        .execute(world.root(), place, &moves, &[], &mut |n| {
            assert_eq!(n, counted.replace(n) + 1);
        })
        .unwrap();
    assert_eq!(calls.get(), moves.len());
    assert_eq!(report.failed, []);
    let originals: Vec<_> = moves.iter().map(|m| m.path.clone()).collect();
    assert_eq!(report.done, originals);

    assert_eq!(world.journal().batches(), std::slice::from_ref(&batch));
    for (entry, request) in batch.entries.iter().zip(&moves) {
        assert_eq!(entry.state, EntryState::InTrash);
        assert_eq!(entry.original, request.path);
        assert_eq!(entry.kept, request.kept);
        assert_eq!(entry.size, request.size);
        assert!(!request.path.exists());
        assert!(
            paths::below(trash, &entry.trashed).is_some()
                || matches!(place, TrashPlace::NextToFile { .. })
        );
    }
    assert_eq!(
        fs::read_to_string(&batch.entries[2].trashed).unwrap(),
        "a longer video"
    );
    assert_eq!(modified(&batch.entries[0].trashed), time);
    world.assert_journal_is_clean();

    let all = trashed(&batch);
    let report = world.journal().restore(&batch.id, &all).unwrap();
    assert_eq!((report.done, report.failed), (all, vec![]));
    assert_eq!(report.elsewhere, []);
    assert_eq!(world.files(), before);
    assert_eq!(folders(world.root()), folders_before);
    assert_eq!(modified(&moves[0].path), time);
    assert_eq!(world.journal().batches(), []);
    world.assert_journal_is_clean();
}

#[test]
fn there_and_back_in_every_place() {
    let world = World::new();
    there_and_back(&world, &in_scanned(), &world.path("!trash"));
    let world = World::new();
    there_and_back(&world, &beside(), world.root());
    let world = World::new();
    let inside = world.path("sorted/out");
    there_and_back(&world, &folder(&inside), &inside);
    let world = World::new();
    let elsewhere = tempfile::tempdir().unwrap();
    there_and_back(&world, &folder(elsewhere.path()), elsewhere.path());
    assert!(elsewhere.path().exists(), "dupe did not make this folder");
}

#[test]
fn there_and_back_on_another_drive() {
    let Some(drive) = other_drive() else {
        eprintln!("skipped: this machine has one file system");
        return;
    };
    let world = World::new();
    let trash = drive.path().join("Dupe trash");
    there_and_back(&world, &folder(&trash), &trash);
    assert!(!trash.exists(), "dupe made this folder");
}

#[test]
fn a_copy_to_another_drive_keeps_times_and_attributes() {
    let world = World::new();
    let kept = world.write("a.jpg", "one");
    let loser = world.write("b.jpg", "one");
    let mut read_only = fs::metadata(&loser).unwrap().permissions();
    read_only.set_readonly(true);
    fs::set_permissions(&loser, read_only).unwrap();
    let before = fs::metadata(&loser).unwrap();
    let request = ask(&loser, &kept);
    // Big enough for more than one read, and not a whole number of them.
    let big: String = "0123456789abcde\n".repeat(200_000);
    let big_kept = world.write("big.mp4", &big);
    let big_loser = world.write("big (1).mp4", &big);
    let moves = [request, ask(&big_loser, &big_kept)];

    let (batch, report) = fault::with(apart, || world.run(&in_scanned(), &moves));
    assert_eq!(report.failed, []);
    let after = fs::metadata(&batch.entries[0].trashed).unwrap();
    assert!(after.permissions().readonly());
    assert_eq!(after.modified().unwrap(), before.modified().unwrap());
    if cfg!(windows) {
        assert_eq!(after.created().unwrap(), before.created().unwrap());
    }
    assert_eq!(fs::read_to_string(&batch.entries[1].trashed).unwrap(), big);
    assert!(!loser.exists() && !big_loser.exists());

    let report = fault::with(apart, || {
        world
            .journal()
            .restore(&batch.id, &trashed(&batch))
            .unwrap()
    });
    assert_eq!(report.failed, []);
    assert!(fs::metadata(&loser).unwrap().permissions().readonly());
    assert_eq!(fs::read_to_string(&big_loser).unwrap(), big);
    assert!(!world.path("!trash").exists());
    world.assert_journal_is_clean();
}

#[test]
fn a_taken_name_gets_a_number() {
    let world = World::new();
    let kept = world.write("k.jpg", "one");
    for n in 0..3 {
        let loser = world.write("a.jpg", "one");
        let (batch, _) = world.run(&in_scanned(), &[ask(&loser, &kept)]);
        let name = ["a.jpg", "a (2).jpg", "a (3).jpg"][n];
        assert_eq!(batch.entries[0].trashed, world.path("!trash").join(name));
    }
    world.write("!trash/b.jpg", "the user's own");
    let loser = world.write("b.jpg", "one");
    world.run(&in_scanned(), &[ask(&loser, &kept)]);
    let files = world.files();
    assert_eq!(files["!trash/b.jpg"], "the user's own");
    assert_eq!(files["!trash/b (2).jpg"], "one");
}

#[test]
fn a_name_taken_at_the_last_moment_is_not_replaced() {
    for on_other_drive in [false, true] {
        let world = World::new();
        let kept = world.write("k.jpg", "one");
        let loser = world.write("a.jpg", "one");
        let taken = world.path("!trash/a.jpg");
        let file = taken.clone();
        let step = if on_other_drive { "place copy" } else { "move" };
        let hook = move |name: &str| {
            if name == step && !file.exists() {
                fs::write(&file, "just saved here").unwrap();
            }
            if on_other_drive { apart(name) } else { Ok(()) }
        };
        let (batch, report) = fault::with(hook, || world.run(&in_scanned(), &[ask(&loser, &kept)]));
        assert_eq!(report.failed, []);
        assert_eq!(batch.entries[0].trashed, world.path("!trash/a (2).jpg"));
        assert_eq!(fs::read_to_string(taken).unwrap(), "just saved here");
        assert_eq!(world.files()["!trash/a (2).jpg"], "one");
        assert_eq!(world.journal().batches(), [batch]);
        world.assert_journal_is_clean();
    }
}

/// The same for the names that kept and restored files get.
#[test]
fn no_rename_replaces_a_file_that_came_a_moment_ago() {
    let world = World::new();
    let photo = world.write("photo.jpg", "one");
    let kept = world.write("photo (1).jpg", "one, but better");
    let moves = [ask(&photo, &kept)];
    let renames = [rename(&kept, "photo.jpg")];
    // Whatever name is about to be given, someone saves a file there first.
    let saves = |step: &'static str, path: &Path| {
        let path = path.to_path_buf();
        move |name: &str| {
            if name == step && !path.exists() {
                fs::write(&path, "just saved here")?;
            }
            Ok(())
        }
    };
    let (batch, report) = fault::with(saves("rename", &photo), || {
        world.run_all(&in_scanned(), &moves, &renames)
    });
    assert_eq!(report.failed.len(), 1);
    assert_eq!(world.files()["photo.jpg"], "just saved here");
    assert_eq!(world.files()["photo (1).jpg"], "one, but better");
    fs::remove_file(&photo).unwrap();
    let journal = world.journal();
    journal.restore(&batch.id, &trashed(&batch)).unwrap();

    let (batch, report) = world.run_all(&in_scanned(), &moves, &renames);
    assert_eq!(report.failed, []);
    let report = fault::with(saves("rename", &kept), || {
        journal.restore(&batch.id, &trashed(&batch)).unwrap()
    });
    assert_eq!(report.elsewhere[0].to, world.path("photo (restored).jpg"));
    let expected = [
        ("photo (1).jpg", "just saved here"),
        ("photo (restored).jpg", "one"),
        ("photo.jpg", "one, but better"),
    ];
    assert_eq!(
        world.files(),
        expected.map(|(a, b)| (a.into(), b.into())).into()
    );

    let away = world.write("b.jpg", "two");
    let (batch, _) = world.run(&in_scanned(), &[ask(&away, &photo)]);
    let report = fault::with(saves("move", &away), || {
        journal.restore(&batch.id, &trashed(&batch)).unwrap()
    });
    assert_eq!(report.elsewhere[0].to, world.path("b (restored).jpg"));
    assert_eq!(world.files()["b.jpg"], "just saved here");
}

#[cfg(unix)]
#[test]
fn the_fallback_for_old_file_systems_does_not_replace_either() {
    let world = World::new();
    let a = world.write("a", "a");
    let b = world.write("b", "b");
    let error = sys::rename_by_link(&a, &b).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
    assert_eq!(world.files().len(), 2);
    sys::rename_by_link(&a, &world.path("c")).unwrap();
    assert_eq!(
        world.files(),
        [("b", "b"), ("c", "a")]
            .map(|(a, b)| (a.into(), b.into()))
            .into()
    );
}

#[test]
fn a_file_that_changed_since_the_scan_stays() {
    let world = World::new();
    let kept = world.write("k.jpg", "one");
    let mut moves = Vec::new();
    for name in ["edited", "same size", "gone", "folder", "fine"] {
        moves.push(ask(&world.write(&format!("{name}.jpg"), "one"), &kept));
    }
    world.write("edited.jpg", "one more");
    fs::write(&moves[1].path, "two").unwrap();
    fs::remove_file(&moves[2].path).unwrap();
    fs::remove_file(&moves[3].path).unwrap();
    fs::create_dir(&moves[3].path).unwrap();
    #[cfg(unix)]
    {
        let real = world.write("real.jpg", "one");
        let mut link = ask(&real, &kept);
        link.path = world.path("link.jpg");
        std::os::unix::fs::symlink(&real, &link.path).unwrap();
        moves.push(link);
    }
    let (batch, report) = world.run(&in_scanned(), &moves);
    assert_eq!(report.done, [moves[4].path.clone()]);
    assert_eq!(report.failed.len(), moves.len() - 1);
    assert!(
        report
            .failed
            .iter()
            .all(|(_, why)| *why == Trouble::Changed)
    );
    assert_eq!(batch.entries.len(), 1);
    let files = world.files();
    assert_eq!(files["edited.jpg"], "one more");
    assert_eq!(files["same size.jpg"], "two");
}

#[test]
fn a_file_that_changes_during_the_clean_up_stays() {
    let world = World::new();
    let kept = world.write("k.jpg", "one");
    let moves = ["a.jpg", "b.jpg"].map(|name| ask(&world.write(name, "one"), &kept));
    let second = moves[1].path.clone();
    let journal = world.journal();
    let (_, report) = journal
        .execute(world.root(), &in_scanned(), &moves, &[], &mut |n| {
            if n == 1 {
                put(&second, "edited");
            }
        })
        .unwrap();
    assert_eq!(report.failed, [(moves[1].path.clone(), Trouble::Changed)]);
    assert_eq!(world.files()["b.jpg"], "edited");
}

#[test]
fn nothing_moves_without_the_copy_that_stays() {
    let world = World::new();
    let gone = world.path("gone.jpg");
    fs::create_dir(world.path("folder.jpg")).unwrap();
    #[cfg_attr(windows, allow(unused_mut, clippy::useless_vec))]
    let mut kept = vec![gone, world.path("folder.jpg")];
    #[cfg(unix)]
    {
        let link = world.path("link.jpg");
        std::os::unix::fs::symlink(world.write("target.jpg", "one"), &link).unwrap();
        kept.push(link);
    }
    let moves: Vec<_> = (kept.iter().enumerate())
        .map(|(n, kept)| ask(&world.write(&format!("{n}.jpg"), "one"), kept))
        .collect();
    let before = world.files();
    let (batch, report) = world.run(&in_scanned(), &moves);
    assert_eq!(batch.entries, []);
    assert_eq!(report.failed.len(), moves.len());
    for (path, why) in &report.failed {
        assert_eq!(*why, Trouble::KeptMissing, "{path:?}");
    }
    assert_eq!(world.files(), before);
    assert!(!world.path("!trash").exists());
    assert!(world.journal().batches().is_empty());
}

/// Whatever the kept file has become, it is no longer known to be a copy.
#[test]
fn nothing_moves_when_the_copy_that_stays_has_changed() {
    let world = World::new();
    let touch = |path: &Path, seconds| {
        let file = fs::File::options().write(true).open(path).unwrap();
        file.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(seconds))
            .unwrap();
    };
    let names = ["emptied", "longer", "same size", "touched"];
    let moves = names.map(|name| {
        let kept = world.write(&format!("kept {name}.jpg"), "one");
        ask(&world.write(&format!("{name}.jpg"), "one"), &kept)
    });
    fs::write(&moves[0].kept, "").unwrap();
    fs::write(&moves[1].kept, "one and more").unwrap();
    fs::write(&moves[2].kept, "two").unwrap();
    touch(&moves[3].kept, 1_600_000_000);
    let before = world.files();
    let (batch, report) = world.run(&in_scanned(), &moves);
    assert_eq!(batch.entries, []);
    let expected = moves
        .each_ref()
        .map(|m| (m.path.clone(), Trouble::KeptChanged));
    assert_eq!(report.failed, expected);
    assert_eq!(world.files(), before);

    // During the clean-up too, and a time the scan could not tell counts for nothing.
    let mut moves = moves.map(|m| ask(&m.path, &m.kept));
    moves[0].kept_modified_ms = None;
    touch(&moves[0].kept, 1_600_000_000);
    let last = moves[3].kept.clone();
    let (_, report) = world
        .journal()
        .execute(world.root(), &in_scanned(), &moves, &[], &mut |done| {
            if done == 3 {
                fs::write(&last, "edited").unwrap();
            }
        })
        .unwrap();
    assert_eq!(report.done.len(), 3);
    assert_eq!(
        report.failed,
        [(moves[3].path.clone(), Trouble::KeptChanged)]
    );
}

#[test]
fn the_last_copy_stays_whatever_is_asked() {
    let world = World::new();
    let a = world.write("a.jpg", "one");
    let b = world.write("b.jpg", "one");
    let c = world.write("c.jpg", "one");
    // Around in a circle, and then the same file twice.
    let moves = [ask(&a, &b), ask(&b, &c), ask(&c, &a), ask(&a, &b)];
    let (_, report) = world.run(&in_scanned(), &moves);
    assert_eq!(report.done, [a.clone(), b]);
    assert_eq!(
        report.failed,
        [(c.clone(), Trouble::KeptMissing), (a, Trouble::Changed)]
    );
    assert!(c.exists());
}

#[test]
fn one_file_under_two_names_is_not_two_copies() {
    let world = World::new();
    let a = world.write("a.jpg", "one");
    let hard = world.path("hard.jpg");
    fs::hard_link(&a, &hard).unwrap();
    let mut moves = vec![ask(&a, &a), ask(&hard, &a), ask(&a, &hard)];
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(world.root(), world.path("alias")).unwrap();
        moves.push(ask(&a, &world.path("alias/a.jpg")));
        moves.push(ask(&world.path("alias/a.jpg"), &a));
    }
    #[cfg(windows)]
    moves.push(ask(&a, &world.path("A.JPG")));
    let (batch, report) = world.run(&in_scanned(), &moves);
    assert_eq!(batch.entries, []);
    assert_eq!(report.failed.len(), moves.len());
    for (_, why) in &report.failed {
        assert!(
            matches!(why, Trouble::Other(why) if why.contains("same file")),
            "{why:?}"
        );
    }
    assert!(a.exists() && hard.exists());
}

#[test]
fn a_copy_that_vanishes_with_the_move_brings_the_file_back() {
    let world = World::new();
    let kept = world.write("k.jpg", "one");
    let loser = world.write("a.jpg", "one");
    let gone = kept.clone();
    let hook = move |name: &str| {
        if name == "renamed" && gone.exists() {
            fs::remove_file(&gone)?;
        }
        Ok(())
    };
    let (batch, report) = fault::with(hook, || world.run(&in_scanned(), &[ask(&loser, &kept)]));
    assert_eq!(report.failed, [(loser.clone(), Trouble::KeptMissing)]);
    assert_eq!(batch.entries, []);
    assert!(loser.exists());
    assert!(world.journal().batches().is_empty());
}

#[test]
fn files_already_in_the_trash_folder_stay_there() {
    let world = World::new();
    for place in [in_scanned(), beside(), folder(&world.path("bin"))] {
        let inside = match &place {
            TrashPlace::InScanned { .. } => "!trash/a.jpg",
            TrashPlace::NextToFile { .. } => "2024/!trash/a.jpg",
            TrashPlace::Folder { .. } => "bin/a.jpg",
        };
        let inside = world.write(inside, "one");
        let out = world.write("a.jpg", "one");
        let (_, report) = world.run(&place, &[ask(&inside, &out), ask(&out, &inside)]);
        assert_eq!(report.done, Vec::<PathBuf>::new());
        assert_eq!(report.failed.len(), 2);
        assert!(inside.exists() && out.exists());
    }
}

/// The error a program that has the file open causes.
fn busy() -> io::Error {
    if cfg!(windows) {
        io::Error::from_raw_os_error(32)
    } else {
        io::ErrorKind::ResourceBusy.into()
    }
}

#[test]
fn a_file_in_use_is_tried_again_and_then_left() {
    let world = World::new();
    let kept = world.write("k.jpg", "one");
    let moves = ["a.jpg", "b.jpg", "c.jpg"].map(|name| ask(&world.write(name, "one"), &kept));

    let mut tries = 0;
    let hook = move |name: &str| {
        if name == "move" {
            tries += 1;
            // The first file is free at the third try; the second never is.
            if tries <= 2 || (4..=8).contains(&tries) {
                return Err(busy());
            }
        }
        Ok(())
    };
    let (batch, report) = fault::with(hook, || world.run(&in_scanned(), &moves));
    assert_eq!(report.done, [moves[0].path.clone(), moves[2].path.clone()]);
    assert_eq!(report.failed, [(moves[1].path.clone(), Trouble::InUse)]);
    assert!(moves[1].path.exists());
    assert_eq!(world.journal().batches(), [batch]);
}

#[cfg(windows)]
#[test]
fn a_file_open_elsewhere_stays() {
    use std::os::windows::fs::OpenOptionsExt;
    for on_other_drive in [false, true] {
        let world = World::new();
        let kept = world.write("k.jpg", "one");
        let open = ask(&world.write("open.jpg", "one"), &kept);
        let free = ask(&world.write("free.jpg", "one"), &kept);
        let handle = fs::File::options()
            .read(true)
            .share_mode(1)
            .open(&open.path)
            .unwrap();
        let hook = move |name: &str| if on_other_drive { apart(name) } else { Ok(()) };
        let (_, report) = fault::with(hook, || {
            world.run(&in_scanned(), &[open.clone(), free.clone()])
        });
        assert_eq!(report.failed, [(open.path.clone(), Trouble::InUse)]);
        assert_eq!(report.done, [free.path]);
        drop(handle);
        assert_eq!(fs::read_to_string(&open.path).unwrap(), "one");
        world.assert_journal_is_clean();
    }
}

/// Run by hand with `DUPE_SMALL_DRIVE` set to a folder on a file system of 1 MB.
#[test]
fn a_really_full_disk() {
    let Some(small) = std::env::var_os("DUPE_SMALL_DRIVE") else {
        return;
    };
    let trash = Path::new(&small).join("trash");
    let world = World::new();
    let big = "x".repeat(400_000);
    let kept = world.write("k.jpg", &big);
    let moves: Vec<_> = (0..5)
        .map(|n| ask(&world.write(&format!("{n}.jpg"), &big), &kept))
        .collect();
    let (batch, report) = world.run(&folder(&trash), &moves);
    assert_eq!(report.done.len(), 2);
    assert_eq!(report.failed.len(), 3);
    assert!(
        report
            .failed
            .iter()
            .all(|(path, why)| path.exists() && *why == Trouble::DiskFull)
    );
    assert_eq!(files(&trash).len(), 2);
    let report = world
        .journal()
        .restore(&batch.id, &trashed(&batch))
        .unwrap();
    assert_eq!(report.failed, []);
    assert_eq!(world.files().len(), 6);
    assert!(!trash.exists());
}

#[test]
fn a_trash_folder_that_cannot_be_made() {
    let world = World::new();
    let moves = library(&world);
    let before = world.files();
    // A file has the name.
    let file = tempfile::NamedTempFile::new().unwrap();
    let mut places = vec![folder(&file.path().join("trash"))];
    if cfg!(windows) {
        places.push(folder(Path::new(r"Q:\not\there")));
    }
    for place in places {
        let (batch, report) = world.run(&place, &moves);
        assert_eq!(batch.entries, []);
        assert_eq!(report.failed.len(), moves.len());
        for (_, why) in &report.failed {
            assert!(
                matches!(why, Trouble::Other(why) if why.contains("could not be made")),
                "{why:?}"
            );
        }
        assert_eq!(world.files(), before);
        assert!(world.journal().batches().is_empty());
    }

    // No right to write there: asked once, not for every file.
    let asked = Rc::new(Cell::new(0));
    let count = asked.clone();
    let hook = move |name: &str| {
        if name == "make folder" {
            count.set(count.get() + 1);
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(())
    };
    let (_, report) = fault::with(hook, || world.run(&in_scanned(), &moves));
    assert!(
        report
            .failed
            .iter()
            .all(|(_, why)| *why == Trouble::NoPermission)
    );
    assert_eq!(report.failed.len(), moves.len());
    assert_eq!(asked.get(), 1);
    assert_eq!(world.files(), before);
}

/// Needs a user who is not the administrator.
#[cfg(unix)]
#[test]
fn folders_without_the_right_to_write() {
    use std::os::unix::fs::PermissionsExt;
    let world = World::new();
    let away = other_drive();
    let set = |path: &Path, mode| {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    };
    let kept = world.write("k.jpg", "one");
    let moves = [
        ask(&world.write("locked/a.jpg", "one"), &kept),
        ask(&world.write("open/b.jpg", "one"), &kept),
    ];
    let locked = world.path("locked");
    set(&locked, 0o555);
    if fs::write(locked.join("probe"), "").is_ok() {
        fs::remove_file(locked.join("probe")).unwrap();
        eprintln!("skipped: this user may write anywhere");
        return;
    }
    let mut places = vec![in_scanned()];
    places.extend(away.as_ref().map(|away| folder(&away.path().join("trash"))));
    for place in places {
        let (batch, report) = world.run(&place, &moves);
        assert_eq!(
            report.failed,
            [(moves[0].path.clone(), Trouble::NoPermission)]
        );
        assert_eq!(report.done, [moves[1].path.clone()]);

        // Nor back to where they may not be.
        set(&world.path("open"), 0o555);
        let report = world
            .journal()
            .restore(&batch.id, &trashed(&batch))
            .unwrap();
        assert_eq!(
            report.failed,
            [(trashed(&batch)[0].clone(), Trouble::NoPermission)]
        );
        assert!(batch.entries[0].trashed.exists());
        set(&world.path("open"), 0o755);
        let report = world
            .journal()
            .restore(&batch.id, &trashed(&batch))
            .unwrap();
        assert_eq!(report.failed, []);
        world.assert_journal_is_clean();
    }

    // A trash folder on a read-only drive.
    let bin = tempfile::tempdir().unwrap();
    set(bin.path(), 0o555);
    let before = world.files();
    let (_, report) = world.run(&folder(&bin.path().join("trash")), &moves);
    assert_eq!(report.failed.len(), 2);
    assert!(
        report
            .failed
            .iter()
            .all(|(_, why)| *why == Trouble::NoPermission)
    );
    assert_eq!(world.files(), before);
    set(bin.path(), 0o755);
    set(&locked, 0o755);
}

#[test]
fn nothing_moves_when_the_plan_cannot_be_written() {
    let world = World::new();
    let moves = library(&world);
    let before = world.files();
    let journal = world.journal();
    for step in ["record: create", "record: write", "record: replace"] {
        let hook = move |name: &str| {
            if name == step {
                return Err(io::ErrorKind::StorageFull.into());
            }
            Ok(())
        };
        let result = fault::with(hook, || {
            journal.execute(world.root(), &in_scanned(), &moves, &[], &mut |_| {})
        });
        assert!(result.is_err());
        assert_eq!(world.files(), before);
        assert!(
            folders(world.root())
                .iter()
                .all(|path| !path.ends_with("!trash"))
        );
        world.assert_journal_is_clean();
    }
}

#[test]
fn the_journal_need_not_be_written_again_for_the_truth() {
    let world = World::new();
    let moves = library(&world);
    let mut writes = 0;
    let hook = move |name: &str| {
        if name == "record: write" {
            writes += 1;
            if writes > 1 {
                return Err(io::ErrorKind::StorageFull.into());
            }
        }
        Ok(())
    };
    let (batch, report) = fault::with(hook, || world.run(&beside(), &moves));
    assert_eq!(report.failed, []);
    assert_eq!(
        world.untouched_journal().batches(),
        std::slice::from_ref(&batch)
    );
    assert_eq!(world.journal().batches(), [batch]);
}

#[test]
fn a_kept_file_takes_the_plain_name_and_gives_it_back() {
    let world = World::new();
    let plain = world.write("photo.jpg", "small");
    let marked = world.write("photo (1).jpg", "the larger one");
    let other = world.write("holiday - Copy.png", "png");
    let gone = world.write("x/holiday.png", "png");
    let before = world.files();
    let moves = [ask(&plain, &marked), ask(&gone, &other)];
    let renames = [rename(&marked, "photo.jpg"), rename(&other, "holiday.png")];

    let (batch, report) = world.run_all(&in_scanned(), &moves, &renames);
    assert_eq!(report.failed, []);
    assert_eq!(batch.renamed.len(), 2);
    assert_eq!(
        batch.renamed[0],
        Renamed {
            from: marked.clone(),
            to: plain.clone()
        }
    );
    assert_eq!(world.files()["photo.jpg"], "the larger one");
    assert_eq!(world.journal().batches(), std::slice::from_ref(&batch));

    // The other kept file keeps its new name while its copy is gone.
    let report = world
        .journal()
        .restore(&batch.id, &trashed(&batch)[..1])
        .unwrap();
    assert_eq!((report.failed.len(), report.elsewhere.len()), (0, 0));
    let files = world.files();
    assert_eq!(files["photo.jpg"], "small");
    assert_eq!(files["photo (1).jpg"], "the larger one");
    assert_eq!(files["holiday.png"], "png");
    let left = world.journal().batches().remove(0);
    assert_eq!(left.renamed, batch.renamed[1..]);
    assert_eq!(left.entries, batch.entries[1..]);

    let report = world.journal().restore(&batch.id, &trashed(&left)).unwrap();
    assert_eq!(report.failed, []);
    let own = Renamed {
        from: other.with_file_name("holiday.png"),
        to: other,
    };
    assert_eq!(report.own_names, [own]);
    assert_eq!(world.files(), before, "all is as it was");
}

#[test]
fn a_kept_file_has_its_own_name_again_only_when_all_its_copies_are_back() {
    let world = World::new();
    let kept = world.write("Camera/a (1).heic", "the original");
    let copies = [world.write("x/a.jpg", "one"), world.write("y/a.jpg", "two")];
    let before = world.files();
    let moves = copies.each_ref().map(|copy| ask(copy, &kept));
    let renames = [rename(&kept, "a.heic")];
    let (batch, _) = world.run_all(&in_scanned(), &moves, &renames);
    let all = trashed(&batch);

    let first = world.journal().restore(&batch.id, &all[..1]).unwrap();
    assert_eq!((first.failed, first.own_names), (vec![], vec![]));
    assert!(world.files().contains_key("Camera/a.heic"));

    // Something else took the name meanwhile: the kept file is safe as it is.
    let taken = world.write("Camera/a (1).heic", "another picture");
    let second = world.journal().restore(&batch.id, &all[1..]).unwrap();
    assert_eq!((second.failed, second.own_names), (vec![], vec![]));
    assert_eq!(world.files()["Camera/a.heic"], "the original");
    assert_eq!(world.files()["Camera/a (1).heic"], "another picture");

    // Done again without that, the folder is as it was.
    fs::remove_file(taken).unwrap();
    fs::rename(world.root.path().join("Camera/a.heic"), &kept).unwrap();
    assert_eq!(world.files(), before);
    let (batch, _) = world.run_all(&in_scanned(), &moves, &renames);
    let report = world
        .journal()
        .restore(&batch.id, &trashed(&batch))
        .unwrap();
    assert_eq!((report.failed.len(), report.own_names.len()), (0, 1));
    assert_eq!(world.files(), before);
}

#[test]
fn a_kept_file_edited_since_still_gives_the_name_back() {
    if !knows_edited_files() {
        return;
    }
    let world = World::new();
    let plain = world.write("photo.jpg", "small");
    let marked = world.write("photo (1).jpg", "the larger one");
    let (batch, _) = world.run_all(
        &in_scanned(),
        &[ask(&plain, &marked)],
        &[rename(&marked, "photo.jpg")],
    );
    put(&plain, "turned the right way up");
    let report = world
        .journal()
        .restore(&batch.id, &trashed(&batch))
        .unwrap();
    assert_eq!(report.elsewhere, []);
    let files = world.files();
    assert_eq!(files["photo.jpg"], "small");
    assert_eq!(files["photo (1).jpg"], "turned the right way up");
}

#[test]
fn a_name_taken_by_something_else_gives_restored() {
    let world = World::new();
    let plain = world.write("photo.jpg", "small");
    let marked = world.write("photo (1).jpg", "the larger one");
    let twin = world.write("a.jpg", "small");
    let moves = [ask(&plain, &marked), ask(&twin, &marked)];
    let (batch, _) = world.run_all(&in_scanned(), &moves, &[rename(&marked, "photo.jpg")]);

    // The kept file moved on, and others have both names.
    fs::rename(&plain, world.path("best.jpg")).unwrap();
    put(&plain, "a new photo");
    put(&twin, "a new one here too");
    put(&world.path("a (restored).jpg"), "and here");
    let report = world
        .journal()
        .restore(&batch.id, &trashed(&batch))
        .unwrap();
    assert_eq!(report.failed, []);
    let names = [
        (&plain, "photo (restored).jpg"),
        (&twin, "a (restored 2).jpg"),
    ];
    let expected = names.map(|(from, to)| Renamed {
        from: from.clone(),
        to: world.path(to),
    });
    assert_eq!(report.elsewhere, expected);
    let files = world.files();
    assert_eq!(files.len(), 6);
    assert_eq!(files["photo.jpg"], "a new photo");
    assert_eq!(files["photo (restored).jpg"], "small");
    assert_eq!(files["a.jpg"], "a new one here too");
    assert_eq!(files["a (restored 2).jpg"], "small");
    assert_eq!(files["best.jpg"], "the larger one");
}

#[test]
fn a_kept_file_whose_own_name_is_taken_stays() {
    let world = World::new();
    let plain = world.write("photo.jpg", "small");
    let marked = world.write("photo (1).jpg", "the larger one");
    let (batch, _) = world.run_all(
        &in_scanned(),
        &[ask(&plain, &marked)],
        &[rename(&marked, "photo.jpg")],
    );
    put(&marked, "new");
    let report = world
        .journal()
        .restore(&batch.id, &trashed(&batch))
        .unwrap();
    assert_eq!(report.elsewhere.len(), 1);
    let files = world.files();
    assert_eq!(files["photo.jpg"], "the larger one");
    assert_eq!(files["photo (1).jpg"], "new");
    assert_eq!(files["photo (restored).jpg"], "small");
}

#[test]
fn renames_that_cannot_be() {
    let world = World::new();
    let kept = world.write("a (1).jpg", "one");
    let stuck = world.write("a.jpg", "one");
    let taken = world.write("b (1).jpg", "two");
    world.write("b.jpg", "someone else's");
    let bad = world.write("c (1).jpg", "three");
    let mut request = ask(&stuck, &kept);
    request.size += 1;
    let renames = [
        rename(&kept, "a.jpg"),
        rename(&taken, "b.jpg"),
        rename(&bad, "../c.jpg"),
        rename(&world.path("gone (1).jpg"), "gone.jpg"),
    ];
    let before = world.files();
    let (batch, report) = world.run_all(&in_scanned(), &[request], &renames);
    assert_eq!(world.files(), before);
    assert_eq!((batch.entries.len(), batch.renamed.len()), (0, 0));
    let failed: HashSet<_> = report.failed.iter().map(|(path, _)| path.clone()).collect();
    // `a (1).jpg` is not listed: that `a.jpg` could not leave says it all.
    let expected = [stuck, taken, bad, world.path("gone (1).jpg")];
    assert_eq!(failed, HashSet::from(expected));
    assert_eq!(report.failed.len(), 4);
}

#[test]
fn restoring_makes_missing_folders_again() {
    let world = World::new();
    let kept = world.write("k.jpg", "one");
    let loser = world.write("2024/May/a.jpg", "one");
    let (batch, _) = world.run(&in_scanned(), &[ask(&loser, &kept)]);
    fs::remove_dir_all(world.path("2024")).unwrap();
    let report = world
        .journal()
        .restore(&batch.id, &trashed(&batch))
        .unwrap();
    assert_eq!(report.failed, []);
    assert_eq!(fs::read_to_string(loser).unwrap(), "one");
    assert!(!world.path("!trash").exists());
}

#[test]
fn only_empty_folders_that_dupe_made_go() {
    let world = World::new();
    fs::create_dir_all(world.path("!trash/mine")).unwrap();
    let kept = world.write("k.jpg", "one");
    let moves =
        ["mine/a.jpg", "x/y/a.jpg", "x/z/a.jpg"].map(|name| ask(&world.write(name, "one"), &kept));
    let (batch, _) = world.run(&in_scanned(), &moves);
    world.write("!trash/x/z/note.txt", "the user's");
    // A second clean-up uses folders the first one made.
    let again = world.write("x/y/b.jpg", "one");
    let (second, _) = world.run(&in_scanned(), &[ask(&again, &kept)]);

    let journal = world.journal();
    journal.restore(&batch.id, &trashed(&batch)).unwrap();
    assert!(world.path("!trash/mine").exists());
    assert!(world.path("!trash/x/y").exists());
    journal.restore(&second.id, &trashed(&second)).unwrap();
    assert!(!world.path("!trash/x/y").exists());
    assert!(world.path("!trash/x/z/note.txt").exists());
    assert!(world.path("!trash/mine").exists());
}

#[test]
fn restoring_what_is_not_there() {
    let world = World::new();
    let kept = world.write("k.jpg", "one");
    let moves = ["a.jpg", "b.jpg"].map(|name| ask(&world.write(name, "one"), &kept));
    let (batch, _) = world.run(&in_scanned(), &moves);
    let all = trashed(&batch);
    fs::remove_file(&all[0]).unwrap();
    let journal = world.journal();
    let report = journal.restore(&batch.id, &all).unwrap();
    assert_eq!(report.failed, [(all[0].clone(), Trouble::Changed)]);
    assert_eq!(report.done, all[1..]);
    // Twice, and one that never was.
    let report = journal
        .restore(&batch.id, &[all[1].clone(), world.path("k.jpg")])
        .unwrap();
    assert_eq!(report.failed.len(), 2);
    assert!(kept.exists());
    let error = journal.restore("nothing", &all).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::NotFound);
}

#[test]
fn batches_are_newest_first_and_a_reused_name_is_the_newer_ones() {
    let world = World::new();
    let kept = world.write("k.jpg", "one");
    let run = |name: &str| {
        let loser = world.write(name, "one");
        world.run(&in_scanned(), &[ask(&loser, &kept)]).0
    };
    let first = run("a.jpg");
    let second = run("b.jpg");
    assert!(first.id != second.id);
    assert_eq!(world.journal().batches(), [second.clone(), first.clone()]);

    // The user deletes one by hand, and its name in the trash folder is used again.
    fs::remove_file(&first.entries[0].trashed).unwrap();
    assert_eq!(world.journal().batches(), std::slice::from_ref(&second));
    let third = run("a.jpg");
    assert_eq!(third.entries[0].trashed, first.entries[0].trashed);
    assert_eq!(world.journal().batches(), [third.clone(), second]);
    let report = world
        .journal()
        .restore(&first.id, &trashed(&first))
        .unwrap();
    assert_eq!(report.failed.len(), 1);
    assert_eq!(world.journal().batches()[0], third);
}

#[test]
fn a_damaged_record_does_not_hide_the_others() {
    let world = World::new();
    let kept = world.write("k.jpg", "one");
    let loser = world.write("a.jpg", "one");
    let (batch, _) = world.run(&in_scanned(), &[ask(&loser, &kept)]);
    let damaged = world.journal.path().join("1-9.json");
    fs::write(&damaged, r#"{"id":"1-9","ent"#).unwrap();
    assert_eq!(world.journal().batches(), [batch]);
    assert!(damaged.exists());
}

#[test]
fn forgetting_what_went_to_the_recycle_bin() {
    let world = World::new();
    let moves = library(&world);
    let (batch, _) = world.run(&in_scanned(), &moves);
    let all = trashed(&batch);
    let journal = world.journal();
    for path in &all[..2] {
        fs::remove_file(path).unwrap();
    }
    // The third could not be sent there, so it stays on record.
    journal.forget(&batch.id, &all).unwrap();
    assert_eq!(trashed(&journal.batches()[0]), all[2..]);
    assert!(!world.path("!trash/2024").exists());
    fs::remove_file(&all[2]).unwrap();
    journal.forget(&batch.id, &all[2..]).unwrap();
    assert!(journal.batches().is_empty());
    assert!(!world.path("!trash").exists());
    // Nothing of dupe's is left there: what the person makes of that name is theirs.
    assert_eq!(journal.trash_folders(world.root()), Vec::<PathBuf>::new());
}

#[test]
fn trash_folders_for_a_scan() {
    let world = World::new();
    let kept = world.write("2024/k.jpg", "one");
    let away = tempfile::tempdir().unwrap();
    let run = |place: &TrashPlace| {
        let loser = world.write("2024/a.jpg", "one");
        world.run(place, &[ask(&loser, &kept)]);
    };
    run(&in_scanned());
    run(&in_scanned());
    run(&beside());
    run(&folder(away.path()));
    let journal = world.journal();
    // The one outside is nowhere a scan could come upon it.
    let expected = [world.path("2024/!trash"), world.path("!trash")];
    assert_eq!(journal.trash_folders(world.root()), expected);
    // Of a folder further down, only what is in it.
    let inner = world.path("2024");
    assert_eq!(journal.trash_folders(&inner), [inner.join("!trash")]);
    // Scanning the trash folder itself must find something.
    assert_eq!(
        journal.trash_folders(&world.path("!trash")),
        Vec::<PathBuf>::new()
    );
    let other = tempfile::tempdir().unwrap();
    assert_eq!(journal.trash_folders(other.path()), Vec::<PathBuf>::new());

    // A photo of the person's own in one of them is looked at, and the copies are not.
    world.write("!trash/2024/mine.jpg", "mine");
    let expected = [
        world.path("2024/!trash"),
        world.path("!trash/2024/a (2).jpg"),
        world.path("!trash/2024/a.jpg"),
    ];
    assert_eq!(journal.trash_folders(world.root()), expected);
}

#[test]
fn two_windows_do_not_work_at_once() {
    let world = World::new();
    let kept = world.write("k.jpg", "one");
    let loser = world.write("a.jpg", "one");
    let folder = world.journal.path().to_path_buf();
    let root = world.root().to_path_buf();
    let looked = Rc::new(Cell::new(0));
    let looks = looked.clone();
    let original = loser.clone();
    let hook = move |name: &str| {
        if name == "remove original" {
            // The copy is in place and the original still there: the moment
            // that a crash would have to be cleared up from. This is no crash.
            let other = Journal::open(&folder)?;
            assert!(original.exists() && root.join("!trash/a.jpg").exists());
            let error = other
                .execute(&root, &in_scanned(), &[], &[], &mut |_| {})
                .unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
            looks.set(looks.get() + 1);
        }
        apart(name)
    };
    let (batch, report) = fault::with(hook, || world.run(&in_scanned(), &[ask(&loser, &kept)]));
    assert_eq!(looked.get(), 1);
    assert_eq!(report.failed, []);
    assert!(!loser.exists());
    assert_eq!(world.files()["!trash/a.jpg"], "one");
    assert_eq!(world.journal().batches(), [batch]);
}

#[cfg(target_os = "linux")]
#[test]
fn names_that_are_not_unicode() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
    let world = World::new();
    let kept = world.write("k.jpg", "one");
    let name = OsStr::from_bytes(b"caf\xe9.jpg");
    let loser = world.root().join(name);
    put(&loser, "one");
    let taken = world.root().join("!trash").join(name);
    put(&taken, "taken");
    let (batch, report) = world.run(&in_scanned(), &[ask(&loser, &kept)]);
    assert_eq!(report.failed, []);
    let numbered = OsStr::from_bytes(b"caf\xe9 (2).jpg");
    assert_eq!(batch.entries[0].trashed.file_name(), Some(numbered));
    assert_eq!(world.journal().batches(), std::slice::from_ref(&batch));
    world
        .journal()
        .restore(&batch.id, &trashed(&batch))
        .unwrap();
    assert_eq!(fs::read_to_string(&loser).unwrap(), "one");
}

#[cfg(windows)]
#[test]
fn names_that_are_not_unicode() {
    use std::os::windows::ffi::OsStringExt;
    let world = World::new();
    let kept = world.write("k.jpg", "one");
    let name = std::ffi::OsString::from_wide(&[0x61, 0xd800, 0x62, 0x2e, 0x6a, 0x70, 0x67]);
    let loser = world.root().join(name);
    if fs::write(&loser, "one").is_err() {
        eprintln!("skipped: no such names here");
        return;
    }
    let (batch, report) = world.run(&in_scanned(), &[ask(&loser, &kept)]);
    assert_eq!(report.failed, []);
    assert_eq!(world.journal().batches(), std::slice::from_ref(&batch));
    world
        .journal()
        .restore(&batch.id, &trashed(&batch))
        .unwrap();
    assert!(loser.exists());
}

#[test]
fn long_paths() {
    let world = World::new();
    let deep = ["a long folder name of forty-one characters"; 7].join("/");
    let kept = sys::real(&world.path(&deep)).join("k.jpg");
    put(&kept, "one");
    let loser = world.path(&deep).join(format!("{}.jpg", "x".repeat(120)));
    put(&sys::real(&loser), "one");
    let kept = world.path(&deep).join("k.jpg");
    assert!(loser.as_os_str().len() > 400);
    let mut request = ask(&sys::real(&loser), &kept);
    request.path = loser.clone();
    for hook in [|_: &str| Ok(()), apart] {
        let (batch, report) = fault::with(hook, || {
            world.run(&in_scanned(), std::slice::from_ref(&request))
        });
        assert_eq!(report.failed, []);
        assert!(!disk::is_there(&loser));
        let report = world
            .journal()
            .restore(&batch.id, &trashed(&batch))
            .unwrap();
        assert_eq!(report.failed, []);
        assert!(disk::is_there(&loser));
    }
}

#[test]
fn the_longest_names_still_get_a_number() {
    let world = World::new();
    let kept = world.write("k.jpg", "one");
    let name = format!("{}.jpg", "x".repeat(251));
    world.write(&format!("!trash/{name}"), "taken");
    let loser = world.write(&name, "one");
    let (batch, report) = world.run(&in_scanned(), &[ask(&loser, &kept)]);
    assert_eq!(report.failed, []);
    let report = world
        .journal()
        .restore(&batch.id, &trashed(&batch))
        .unwrap();
    assert_eq!(report.failed, []);
    assert!(loser.exists());
}

#[cfg(windows)]
#[test]
fn folders_in_another_case_are_the_same() {
    let world = World::new();
    let kept = world.write("Trip/k.jpg", "one");
    let loser = world.write("Trip/a.jpg", "one");
    let mut request = ask(&loser, &kept);
    request.path = world.root().join("TRIP").join("a.jpg");
    let upper = PathBuf::from(world.root().to_str().unwrap().to_uppercase());
    let (batch, report) = world
        .journal()
        .execute(&upper, &in_scanned(), &[request], &[], &mut |_| {})
        .unwrap();
    assert_eq!(report.failed, []);
    assert!(world.path("!trash/Trip/a.jpg").exists());
    let lower = world.root().to_str().unwrap().to_lowercase();
    let journal = world.journal();
    assert_eq!(journal.trash_folders(Path::new(&lower)).len(), 1);
    let asked = batch.entries[0].trashed.to_str().unwrap().to_lowercase();
    let report = journal.restore(&batch.id, &[asked.into()]).unwrap();
    assert_eq!(report.failed, []);
    assert!(loser.exists());
}
