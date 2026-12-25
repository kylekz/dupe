//! What a person, another program or another drive can do between one step and
//! the next, and what one clean-up means for another.

use super::*;

/// The error of a drive without room.
fn no_space() -> io::Error {
    io::ErrorKind::StorageFull.into()
}

fn restore(world: &World, batch: &Batch) -> Report {
    world.journal().restore(&batch.id, &trashed(batch)).unwrap()
}

/// The records deleted by hand while files move: they are written again.
#[test]
fn records_deleted_in_the_middle_come_back() {
    let world = World::new();
    let kept = world.write("k.jpg", "one");
    let moves = ["a.jpg", "b.jpg", "c.jpg"].map(|name| ask(&world.write(name, "one"), &kept));
    let before = world.files();
    let (batch, report) = world
        .journal()
        .execute(world.root(), &in_scanned(), &moves, &[], &mut |done| {
            if done == 2 {
                if cfg!(unix) {
                    fs::remove_dir_all(world.journal.path()).unwrap();
                } else {
                    for name in files(world.journal.path()).into_keys() {
                        if name != "lock" {
                            fs::remove_file(world.journal.path().join(name)).unwrap();
                        }
                    }
                }
            }
        })
        .unwrap();
    assert_eq!(report.failed, []);
    assert_eq!(world.journal().batches(), std::slice::from_ref(&batch));
    assert_eq!(restore(&world, &batch).failed, []);
    assert_eq!(world.files(), before);
}

/// And when they cannot be written again, nothing more moves.
#[test]
fn nothing_moves_without_a_record() {
    let world = World::new();
    let kept = world.write("k.jpg", "one");
    let moves = ["a.jpg", "b.jpg", "c.jpg"].map(|name| ask(&world.write(name, "one"), &kept));
    let folder = world.journal.path().to_path_buf();
    let mut gone = false;
    let hook = move |name: &str| {
        if name == "renamed" && !gone {
            gone = true;
            for name in files(&folder).into_keys().filter(|name| name != "lock") {
                fs::remove_file(folder.join(name))?;
            }
        }
        if gone && name.starts_with("record: ") {
            return Err(no_space());
        }
        Ok(())
    };
    let (_, report) = fault::with(hook, || world.run(&in_scanned(), &moves));
    assert_eq!(report.done, [moves[0].path.clone()]);
    for (path, why) in &report.failed {
        assert!(matches!(why, Trouble::Other(why) if why.contains("record")));
        assert!(path.exists());
    }
    assert_eq!(report.failed.len(), 2);
}

/// A scan can come upon the trash folder of an earlier clean-up. A copy in
/// there is no reason to let the last one outside go too.
#[test]
fn a_copy_in_an_earlier_trash_folder_does_not_count() {
    let world = World::new();
    let kept = world.write("k.jpg", "one");
    let loser = world.write("a.jpg", "one");
    let (first, _) = world.run(&in_scanned(), &[ask(&loser, &kept)]);
    let in_trash = &first.entries[0].trashed;
    let other = tempfile::tempdir().unwrap();
    for place in [folder(other.path()), beside(), folder(&world.path("bin"))] {
        let moves = [ask(&kept, in_trash), ask(in_trash, &kept)];
        let (_, report) = world.run(&place, &moves);
        assert_eq!(report.done, Vec::<PathBuf>::new(), "{place:?}");
        assert!(kept.exists() && in_trash.exists());
        for (_, why) in &report.failed {
            assert!(matches!(why, Trouble::Other(why) if why.contains("trash folder")));
        }
    }
}

/// One video larger than what is left does not mean that no photo fits.
#[test]
fn a_file_that_does_not_fit_does_not_stop_the_others() {
    let world = World::new();
    let kept = world.write("k.jpg", "one");
    let moves = ["a.jpg", "b.jpg", "c.jpg"].map(|name| ask(&world.write(name, "one"), &kept));
    let before = world.files();
    let too_large_at = |nth: usize| {
        let mut copies = 0;
        move |name: &str| {
            copies += usize::from(name == "create copy");
            if name == "flush copy" && copies == nth {
                return Err(no_space());
            }
            apart(name)
        }
    };
    let (batch, report) = fault::with(too_large_at(1), || world.run(&in_scanned(), &moves));
    assert_eq!(report.failed, [(moves[0].path.clone(), Trouble::DiskFull)]);
    assert_eq!(batch.entries.len(), 2);
    assert!(!world.files().keys().any(|name| name.contains(".part")));
    assert_eq!(world.journal().batches(), std::slice::from_ref(&batch));
    world.assert_journal_is_clean();

    let report = fault::with(too_large_at(1), || restore(&world, &batch));
    assert_eq!(
        report.failed,
        [(batch.entries[0].trashed.clone(), Trouble::DiskFull)]
    );
    assert_eq!(report.done.len(), 1);
    restore(&world, &batch);
    assert_eq!(world.files(), before);
}

/// The drive the photos came from is away, or another one has its letter. The
/// scanned folder must not be made again there, with a few files in it.
#[test]
fn nothing_comes_back_to_a_scanned_folder_that_is_not_there() {
    let world = World::new();
    let bin = tempfile::tempdir().unwrap();
    let photos = world.path("photos");
    let kept = world.write("photos/k.jpg", "one");
    let loser = world.write("photos/2024/a.jpg", "one");
    let (batch, _) = world
        .journal()
        .execute(
            &photos,
            &folder(bin.path()),
            &[ask(&loser, &kept)],
            &[],
            &mut |_| {},
        )
        .unwrap();
    fs::rename(&photos, world.path("away")).unwrap();
    let report = restore(&world, &batch);
    assert!(!photos.exists());
    assert_eq!(report.done, Vec::<PathBuf>::new());
    assert!(matches!(&report.failed[0].1, Trouble::Other(why) if why.contains("photos")));
    assert!(batch.entries[0].trashed.exists());

    fs::rename(world.path("away"), &photos).unwrap();
    assert_eq!(restore(&world, &batch).failed, []);
    assert!(loser.exists());
}

/// Keep and rename, then a second clean-up takes the kept file, then the first
/// one is restored: the file now under that name is not the kept one.
#[test]
fn a_restored_file_does_not_pass_for_the_kept_one() {
    let world = World::new();
    let photo = world.write("photo.jpg", "one");
    let kept = world.write("photo (1).jpg", "one, but better");
    let other = world.write("other.jpg", "another");
    let (first, _) = world.run_all(
        &in_scanned(),
        &[ask(&photo, &kept), ask(&other, &kept)],
        &[rename(&kept, "photo.jpg")],
    );
    assert_eq!(first.renamed.len(), 1);
    let best = world.write("best.jpg", "one, the best");
    let (second, _) = world.run(&in_scanned(), &[ask(&photo, &best)]);

    let journal = world.journal();
    journal
        .restore(&first.id, &[first.entries[0].trashed.clone()])
        .unwrap();
    assert_eq!(fs::read_to_string(&photo).unwrap(), "one");
    let now = journal.batches();
    let now = now.iter().find(|batch| batch.id == first.id).unwrap();
    assert_eq!(now.renamed, [], "that is the restored file");

    let report = restore(&world, &second);
    assert_eq!(report.elsewhere[0].to, world.path("photo (restored).jpg"));
    let rest = &first.entries[1].trashed;
    let report = journal.restore(&first.id, std::slice::from_ref(rest));
    assert_eq!(report.unwrap().failed, []);
    assert_eq!(world.files().len(), 4);
}

/// Another photo has the kept file's new name now: it is not renamed for it.
#[test]
fn a_stranger_does_not_pass_for_the_kept_file() {
    let world = World::new();
    let photo = world.write("photo.jpg", "one");
    let kept = world.write("photo (1).jpg", "one, but better");
    let (batch, _) = world.run_all(
        &in_scanned(),
        &[ask(&photo, &kept)],
        &[rename(&kept, "photo.jpg")],
    );
    fs::remove_file(&photo).unwrap();
    world.write("photo.jpg", "a stranger");
    let report = restore(&world, &batch);
    assert_eq!(report.elsewhere[0].to, world.path("photo (restored).jpg"));
    assert_eq!(world.files()["photo.jpg"], "a stranger");
}

/// The kept file made way for one that then could not come back.
#[test]
fn a_kept_file_keeps_its_new_name_when_nothing_comes_back() {
    let world = World::new();
    let photo = world.write("photo.jpg", "one");
    let kept = world.write("photo (1).jpg", "one, but better");
    let (batch, _) = world.run_all(
        &in_scanned(),
        &[ask(&photo, &kept)],
        &[rename(&kept, "photo.jpg")],
    );
    let after = world.files();
    let hook = |name: &str| match name {
        "create copy" => Err(no_space()),
        _ => apart(name),
    };
    let report = fault::with(hook, || restore(&world, &batch));
    assert_eq!(report.failed.len(), 1);
    assert_eq!(world.files(), after);
    assert_eq!(world.journal().batches(), std::slice::from_ref(&batch));

    assert_eq!(restore(&world, &batch).failed, []);
    assert_eq!(world.files()["photo (1).jpg"], "one, but better");
    assert_eq!(world.files()["photo.jpg"], "one");
}

/// A crash, and before the next start a copy takes the old name while the
/// drive with the trash folder is away. The entry must outlive that.
#[test]
fn a_look_alike_does_not_strike_a_file_off_the_record() {
    let world = World::new();
    let bin = world.path("drive");
    let kept = world.write("k.jpg", "one");
    let loser = world.write("a.jpg", "one");
    let hook = |name: &str| {
        if name == "renamed" {
            fault::crash();
        }
        Ok(())
    };
    let moves = [ask(&loser, &kept)];
    let run = || fault::with(hook, || world.run(&folder(&bin.join("trash")), &moves));
    assert!(fault::until_crash(run).is_none());
    assert!(!loser.exists());

    fs::rename(&bin, world.path("away")).unwrap();
    world.write("a.jpg", "one");
    assert_eq!(world.journal().batches(), []);
    fs::rename(world.path("away"), &bin).unwrap();
    assert_eq!(world.journal().batches().len(), 1);
}

/// The clock was put back to the moment of a record that cannot be read.
#[test]
fn no_record_takes_the_file_of_another() {
    let world = World::new();
    let journal = world.journal();
    for name in ["5-1.json", "5-2.json"] {
        fs::write(world.journal.path().join(name), "of a newer version").unwrap();
    }
    let record = journal.new_record(5, &[], world.root(), &in_scanned());
    assert_eq!(record.id, "5-3");
    // One that can be read keeps the clean-ups in order, whatever the clock says.
    record.write(world.journal.path()).unwrap();
    let next = journal.new_record(1, &[record], world.root(), &in_scanned());
    assert_eq!((next.id.as_str(), next.order), ("1-4", 4));
}

/// The trash folder turns into a link to the photos themselves, after it was
/// checked: files get another name at worst, and still come back.
#[cfg(unix)]
#[test]
fn a_trash_folder_that_becomes_a_link_to_the_photos() {
    let world = World::new();
    let kept = world.write("k.jpg", "one");
    let moves = ["a.jpg", "b.jpg"].map(|name| ask(&world.write(name, name), &kept));
    let before = world.files();
    let (root, trash) = (world.root().to_path_buf(), world.path("!trash"));
    let hook = move |name: &str| {
        if name == "planned" {
            std::os::unix::fs::symlink(&root, &trash)?;
        }
        Ok(())
    };
    let (batch, _) = fault::with(hook, || world.run(&in_scanned(), &moves));
    fs::remove_file(world.path("!trash")).unwrap();
    assert_eq!(world.files().len(), before.len());
    std::os::unix::fs::symlink(world.root(), world.path("!trash")).unwrap();
    assert_eq!(restore(&world, &batch).failed, []);
    fs::remove_file(world.path("!trash")).unwrap();
    assert_eq!(world.files(), before);
}

/// Another photo has the name in the trash folder now: it was never in `original`'s place.
#[test]
fn another_file_in_the_trash_folder_is_not_the_one_that_moved() {
    let world = World::new();
    let kept = world.write("k.jpg", "one");
    let loser = world.write("a.jpg", "one");
    let (batch, _) = world.run(&in_scanned(), &[ask(&loser, &kept)]);
    let place = &batch.entries[0].trashed;
    fs::remove_file(place).unwrap();
    put(place, "a stranger");
    assert_eq!(world.journal().batches(), []);
    let report = restore(&world, &batch);
    assert_eq!(report.failed, [(place.clone(), Trouble::Changed)]);
    assert!(place.exists() && !loser.exists());
}

/// Turned or tagged where it lies, it is still that file.
#[test]
fn a_file_edited_in_the_trash_folder_comes_back() {
    let world = World::new();
    let kept = world.write("k.jpg", "one");
    let loser = world.write("a.jpg", "one");
    let (batch, _) = world.run(&in_scanned(), &[ask(&loser, &kept)]);
    put(&batch.entries[0].trashed, "one, and a caption");
    if !knows_edited_files() {
        return;
    }
    assert_eq!(world.journal().batches().len(), 1);
    assert_eq!(restore(&world, &batch).failed, []);
    assert_eq!(fs::read_to_string(&loser).unwrap(), "one, and a caption");
}

/// A person's own photos never vanish from scans, whatever a folder was used for.
#[test]
fn photos_of_the_persons_own_are_not_left_out_of_scans() {
    let world = World::new();
    let kept = world.write("k.jpg", "one");
    let own = world.write("holiday/beach.jpg", "beach");
    let run = |place: &TrashPlace| {
        let loser = world.write("a.jpg", "one");
        world.run(place, &[ask(&loser, &kept)]).0
    };
    let journal = world.journal();
    let none = Vec::<PathBuf>::new();
    let named = TrashPlace::InScanned {
        name: "holiday".into(),
    };
    for place in [named, folder(&world.path("holiday"))] {
        let batch = run(&place);
        // Only the file that dupe put there.
        let left_out = journal.trash_folders(world.root());
        assert_eq!(left_out, trashed(&batch), "{place:?}");
        restore(&world, &batch);
    }
    assert!(own.exists());

    // One dupe made, put to another use since: first beside a trashed file, then alone.
    let batch = run(&folder(&world.path("old")));
    assert_eq!(journal.trash_folders(world.root()), [world.path("old")]);
    world.write("old/2025/lake.JPG", "lake");
    assert_eq!(journal.trash_folders(world.root()), trashed(&batch));
    restore(&world, &batch);
    assert_eq!(journal.trash_folders(world.root()), none);
}

/// Sent to the recycle bin and brought back from there by the system.
#[test]
fn a_file_back_from_the_recycle_bin_can_still_be_restored() {
    let world = World::new();
    let kept = world.write("k.jpg", "one");
    let loser = world.write("a.jpg", "one");
    let (batch, _) = world.run(&in_scanned(), &[ask(&loser, &kept)]);
    let place = &batch.entries[0].trashed;
    let bin = world.path("recycled");
    fs::rename(place, &bin).unwrap();
    world.journal().forget(&batch.id, &trashed(&batch)).unwrap();
    assert!(!world.path("!trash").exists());
    assert_eq!(world.journal().batches(), []);

    fs::create_dir(world.path("!trash")).unwrap();
    fs::rename(&bin, place).unwrap();
    assert_eq!(
        world.journal().trash_folders(world.root()),
        [world.path("!trash")]
    );
    assert_eq!(restore(&world, &batch).failed, []);
    assert!(loser.exists());
}

/// A drive under two letters, a share under two names: the same folder.
#[cfg(unix)]
#[test]
fn trash_folders_are_known_by_every_path_to_them() {
    let world = World::new();
    let other = tempfile::tempdir().unwrap();
    let alias = other.path().join("alias");
    std::os::unix::fs::symlink(world.root(), &alias).unwrap();
    let kept = world.write("k.jpg", "one");
    let loser = world.write("a.jpg", "one");
    world.run(&in_scanned(), &[ask(&loser, &kept)]);
    assert_eq!(
        world.journal().trash_folders(&alias),
        [world.path("!trash")]
    );
    assert_eq!(
        world.journal().trash_folders(&alias.join("!trash")),
        Vec::<PathBuf>::new(),
        "scanning the trash folder itself must find something"
    );
}
