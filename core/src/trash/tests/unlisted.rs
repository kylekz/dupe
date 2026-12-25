//! What the trash folder's page tells besides its clean-ups: records that
//! cannot be read, folders that are away, files that may be the last of their
//! kind, and photos that a trash folder would hide from scans.

use super::*;

#[test]
fn a_record_that_cannot_be_read_is_told() {
    let world = World::new();
    let kept = world.write("k.jpg", "one");
    let loser = world.write("a.jpg", "one");
    world.run(&in_scanned(), &[ask(&loser, &kept)]);
    assert_eq!(world.journal().unlisted(), Unlisted::default());
    let damaged = world.journal.path().join("1-9.json");
    fs::write(&damaged, r#"{"id":"1-9","ent"#).unwrap();
    let newer = world.journal.path().join("2-9.json");
    fs::write(&newer, r#"{"version":2,"moves":[]}"#).unwrap();
    let unlisted = world.journal().unlisted();
    assert_eq!(unlisted.unreadable, [damaged, newer]);
    assert_eq!(unlisted.away, []);
}

#[test]
fn a_folder_that_is_not_there_is_told_with_its_files() {
    let drive = tempfile::tempdir().unwrap();
    let world = World::on(drive.path());
    let kept = world.write("k.jpg", "one");
    for place in [in_scanned(), beside()] {
        let losers = ["a.jpg", "b.jpg"].map(|name| ask(&world.write(name, "one"), &kept));
        world.run(&place, &losers);
    }
    let elsewhere = drive.path().join("elsewhere");
    fs::rename(world.root(), &elsewhere).unwrap();
    let journal = world.journal();
    assert_eq!(journal.batches(), []);
    let away = [Away {
        folder: world.root().to_path_buf(),
        files: 4,
    }];
    assert_eq!(journal.unlisted().away, away);
    fs::rename(&elsewhere, world.root()).unwrap();
    assert_eq!(journal.batches().len(), 2);
    assert_eq!(journal.unlisted(), Unlisted::default());
}

#[test]
fn what_is_gone_for_good_is_not_missed() {
    let drive = tempfile::tempdir().unwrap();
    let trash = drive.path().join("stick").join("trash");
    let world = World::on(drive.path());
    let kept = world.write("k.jpg", "one");
    let (binned, _) = world.run(&in_scanned(), &[ask(&world.write("a.jpg", "one"), &kept)]);
    world.run(&folder(&trash), &[ask(&world.write("b.jpg", "one"), &kept)]);
    let journal = world.journal();

    // Sent to the recycle bin, and then the scanned folder went too.
    fs::remove_file(&binned.entries[0].trashed).unwrap();
    journal.forget(&binned.id, &trashed(&binned)).unwrap();
    fs::remove_dir_all(world.root()).unwrap();
    assert_eq!(journal.unlisted(), Unlisted::default());

    // The whole stick is away, or someone deleted the trash folder on it.
    let gone = drive.path().join("gone");
    fs::rename(trash.parent().unwrap(), &gone).unwrap();
    assert_eq!(journal.unlisted().away[0].folder, trash);
    fs::create_dir(trash.parent().unwrap()).unwrap();
    assert_eq!(journal.unlisted(), Unlisted::default());
    fs::create_dir(world.root()).unwrap();
}

#[test]
fn a_folder_deleted_on_purpose_can_be_forgotten() {
    let drive = tempfile::tempdir().unwrap();
    let world = World::on(drive.path());
    let (stick, trash) = (drive.path().join("stick"), drive.path().join("stick/trash"));
    let kept = world.write("k.jpg", "one");
    for place in [in_scanned(), beside(), folder(&trash)] {
        let loser = ask(&world.write("a.jpg", "one"), &kept);
        world.run(&place, &[loser]);
    }
    let journal = world.journal();
    let elsewhere = drive.path().join("elsewhere");
    fs::rename(world.root(), &elsewhere).unwrap();
    fs::rename(&stick, drive.path().join("unplugged")).unwrap();
    let away = || journal.unlisted().away;
    let counts: Vec<_> = away().iter().map(|away| away.files).collect();
    assert_eq!(counts, [1, 2]);

    journal.forget_away(world.root()).unwrap();
    assert_eq!(away().len(), 1);
    assert_eq!(away()[0].folder, trash);
    // It was somewhere else after all: its files are there, and dupe knows nothing of them.
    let before = files(&elsewhere);
    fs::rename(&elsewhere, world.root()).unwrap();
    assert_eq!(world.files(), before);
    assert_eq!(before.len(), 3);
    assert_eq!(journal.batches(), []);

    // One that is back in the meantime is not forgotten.
    fs::rename(drive.path().join("unplugged"), &stick).unwrap();
    journal.forget_away(&trash).unwrap();
    assert_eq!(journal.batches().len(), 1);
    assert_eq!(journal.unlisted(), Unlisted::default());
}

#[test]
fn a_file_is_the_last_one_when_every_copy_kept_since_is_gone() {
    let world = World::new();
    let journal = world.journal();
    let [a, b] = ["a.jpg", "b (1).jpg"].map(|name| world.write(name, "one"));
    let renames = [rename(&b, "b.jpg")];
    let (first, _) = world.run_all(&in_scanned(), &[ask(&a, &b)], &renames);
    // Kept under its new name.
    let b = world.path("b.jpg");
    assert!(b.exists());
    assert_eq!(journal.last_copies(), Vec::<PathBuf>::new());

    // The kept one goes in another clean-up, for a copy that stays.
    let c = world.write("c.jpg", "one");
    let (second, _) = world.run(&in_scanned(), &[ask(&b, &c)]);
    assert_eq!(journal.last_copies(), Vec::<PathBuf>::new());

    // Now that one is gone as well. An empty file is no copy.
    fs::write(&c, "").unwrap();
    let mut both = [trashed(&second), trashed(&first)].concat();
    assert_eq!(journal.last_copies(), both);
    fs::remove_file(&c).unwrap();
    assert_eq!(journal.last_copies(), both);

    // One that is back is the copy of the other.
    journal.restore(&second.id, &trashed(&second)).unwrap();
    assert_eq!(journal.last_copies(), Vec::<PathBuf>::new());
    fs::remove_file(&b).unwrap();
    both.remove(0);
    assert_eq!(journal.last_copies(), both);
}

#[test]
fn an_album_that_a_trash_folder_would_hide_is_found() {
    let world = World::new();
    let kept = world.write("k.jpg", "one");
    world.write("Trips/2019/beach.jpg", "a beach");
    world.write("Notes/2019/list.txt", "no photo");
    let journal = world.journal();
    let hidden = |place: &TrashPlace| journal.hidden_photos(world.root(), place);
    let inside = |name: &str| TrashPlace::InScanned { name: name.into() };
    let next_to = |name: &str| TrashPlace::NextToFile { name: name.into() };
    assert_eq!(hidden(&in_scanned()), None);
    assert_eq!(hidden(&inside("2019")), None);
    assert_eq!(hidden(&inside("Trips")), Some(world.path("Trips")));
    assert_eq!(hidden(&next_to("2019")), Some(world.path("Trips/2019")));
    assert_eq!(hidden(&next_to("2020")), None);
    let trips = folder(&world.path("Trips"));
    assert_eq!(hidden(&trips), Some(world.path("Trips")));

    // What dupe put there is not the person's own.
    world.run(&in_scanned(), &[ask(&world.write("a.jpg", "one"), &kept)]);
    assert_eq!(hidden(&in_scanned()), None);
    // Nor does a scan come by a folder somewhere else.
    let other = World::new();
    other.write("b.jpg", "one");
    assert_eq!(hidden(&folder(other.root())), None);
}
