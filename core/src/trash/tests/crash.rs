//! Stopping dead at every step, and copies to another drive that go wrong at every step.

use super::*;

/// Files with clashing names, a rename, and the requests.
fn scene(world: &World) -> (Vec<MoveRequest>, Vec<RenameRequest>) {
    let kept = world.write("photo (1).jpg", "one");
    let plain = world.write("photo.jpg", "one");
    let deep = world.write("2024/photo.jpg", "one");
    world.write("!trash/photo.jpg", "in the way");
    world.write("alone.jpg", "alone");
    let moves = vec![ask(&plain, &kept), ask(&deep, &kept)];
    (moves, vec![rename(&kept, "photo.jpg")])
}

/// Every content, and how often it is there.
fn contents(world: &World) -> BTreeMap<String, usize> {
    let mut count = BTreeMap::new();
    for (name, content) in world.files() {
        assert!(!name.contains(".part"), "left {name}");
        *count.entry(content).or_default() += 1;
    }
    count
}

/// The record says of each file in the trash folder what is so, and of no other.
fn assert_true(world: &World, journal: &Journal) {
    let listed: HashSet<PathBuf> = journal.batches().iter().flat_map(trashed).collect();
    for path in &listed {
        assert_eq!(fs::read_to_string(path).unwrap(), "one");
    }
    let mut original_there = 0;
    for name in ["photo.jpg", "2024/photo.jpg"] {
        original_there += usize::from(world.path(name).exists());
    }
    for batch in journal.batches() {
        for renamed in &batch.renamed {
            assert!(renamed.to.exists() && !renamed.from.exists());
            // That one is the kept file.
            original_there -= 1;
        }
    }
    assert_eq!(original_there + listed.len(), 2, "{:?}", world.files());
}

/// Runs `body` with `hook`, and crashes when `steps` steps are done.
fn crash_after<T>(
    steps: usize,
    mut hook: impl FnMut(&str) -> io::Result<()> + 'static,
    body: impl FnOnce() -> T,
) -> Option<T> {
    let mut step = 0;
    let hook = move |name: &str| {
        step += 1;
        if step > steps {
            fault::crash();
        }
        hook(name)
    };
    fault::until_crash(|| fault::with(hook, body))
}

pub(super) fn crash_everywhere(drive: &Path, hook: fn(&str) -> io::Result<()>) {
    let mut steps = 0;
    loop {
        let world = World::on(drive);
        let (moves, renames) = scene(&world);
        let before = contents(&world);
        let finished = crash_after(steps, hook, || {
            world.run_all(&in_scanned(), &moves, &renames)
        });
        // As it was found, then with the next start's clearing up.
        assert_true(&world, &world.untouched_journal());
        let journal = world.journal();
        assert_eq!(contents(&world), before, "after step {steps}");
        assert_true(&world, &journal);
        for name in files(world.journal.path()).keys() {
            assert!(!name.ends_with(".copying"), "left {name}");
        }

        // Whatever happened, everything can go back.
        for batch in journal.batches() {
            let report = journal.restore(&batch.id, &trashed(&batch)).unwrap();
            assert_eq!((report.failed, report.elsewhere), (vec![], vec![]));
        }
        assert_eq!(contents(&world), before);
        assert!(world.path("photo.jpg").exists() && world.path("2024/photo.jpg").exists());
        assert!(!world.path("!trash/2024").exists(), "after step {steps}");
        assert!(world.path("!trash/photo.jpg").exists());
        if finished.is_some() {
            break;
        }
        steps += 1;
    }
    eprintln!("crashed at {steps} steps");
    assert!(steps > 15);
}

#[test]
fn a_crash_at_any_step_of_a_clean_up() {
    crash_everywhere(&std::env::temp_dir(), |_| Ok(()));
}

#[test]
fn a_crash_at_any_step_of_a_clean_up_to_another_drive() {
    crash_everywhere(&std::env::temp_dir(), apart);
}

#[test]
fn a_crash_on_a_drive_without_file_numbers() {
    fault::without_numbers(|| crash_everywhere(&std::env::temp_dir(), |_| Ok(())));
}

/// Without numbers dupe cannot be sure which copy is spare, so both may stay.
#[test]
fn a_crash_between_drives_without_file_numbers() {
    fault::without_numbers(|| {
        for step in 0.. {
            let world = World::new();
            let (moves, renames) = scene(&world);
            let before = contents(&world);
            let finished = crash_after(step, apart, || {
                world.run_all(&in_scanned(), &moves, &renames)
            });
            world.journal();
            for (content, count) in &before {
                assert!(contents(&world)[content] >= *count, "after step {step}");
            }
            if finished.is_some() {
                break;
            }
        }
    });
}

#[test]
fn a_crash_after_the_name_was_taken_at_the_last_moment() {
    for between_drives in [false, true] {
        for step in 0.. {
            let world = World::new();
            let kept = world.write("k.jpg", "one");
            let loser = world.write("a.jpg", "one");
            let taken = world.path("!trash/a.jpg");
            let hook = move |name: &str| {
                if name == "move" && !taken.exists() {
                    fs::write(&taken, "just saved here")?;
                }
                if between_drives { apart(name) } else { Ok(()) }
            };
            let moves = [ask(&loser, &kept)];
            let finished = crash_after(step, hook, || world.run(&in_scanned(), &moves));
            for journal in [world.untouched_journal(), world.journal()] {
                let listed: Vec<PathBuf> = journal.batches().iter().flat_map(trashed).collect();
                if loser.exists() {
                    assert_eq!(listed, Vec::<PathBuf>::new(), "after step {step}");
                } else {
                    assert_eq!(
                        listed,
                        [world.path("!trash/a (2).jpg")],
                        "after step {step}"
                    );
                }
            }
            assert_eq!(contents(&world)["one"], 2, "after step {step}");
            if finished.is_some() {
                break;
            }
        }
    }
}

#[test]
fn a_crash_at_any_step_of_a_restore() {
    for hook in [|_: &str| Ok(()), apart] {
        let mut steps = 0;
        loop {
            let world = World::new();
            let (moves, renames) = scene(&world);
            let before = contents(&world);
            let (batch, _) = world.run_all(&in_scanned(), &moves, &renames);
            let journal = world.journal();
            let finished = crash_after(steps, hook, || {
                journal.restore(&batch.id, &trashed(&batch)).unwrap()
            });
            drop(journal);
            let journal = world.journal();
            assert_eq!(contents(&world), before, "after step {steps}");
            assert_true(&world, &journal);
            for batch in journal.batches() {
                let report = journal.restore(&batch.id, &trashed(&batch)).unwrap();
                assert_eq!((report.failed, report.elsewhere), (vec![], vec![]));
            }
            assert_eq!(contents(&world), before);
            for name in ["photo.jpg", "photo (1).jpg", "2024/photo.jpg"] {
                assert!(world.path(name).exists(), "{name} after step {steps}");
            }
            world.journal();
            assert!(!world.path("!trash/2024").exists(), "after step {steps}");
            if finished.is_some() {
                break;
            }
            steps += 1;
        }
        eprintln!("crashed at {steps} steps");
        assert!(steps > 5);
    }
}

#[test]
fn a_crash_while_clearing_up_after_a_crash() {
    let mut most = 0;
    for first in 0.. {
        let mut finished = false;
        for second in 0.. {
            let world = World::new();
            let (moves, renames) = scene(&world);
            let before = contents(&world);
            finished = crash_after(first, apart, || {
                world.run_all(&in_scanned(), &moves, &renames)
            })
            .is_some();
            let cleared = crash_after(second, |_| Ok(()), || world.journal()).is_some();
            let journal = world.journal();
            assert_eq!(contents(&world), before, "after steps {first}, {second}");
            assert_true(&world, &journal);
            if cleared {
                most = most.max(second);
                break;
            }
        }
        if finished {
            break;
        }
    }
    assert!(most >= 1, "clearing up has steps to crash at");
}

/// One failure at one step: that file stays or moves, the others move, and nothing is left behind.
#[test]
fn an_error_at_any_step_of_a_copy_to_another_drive() {
    let kinds = [
        io::ErrorKind::Other,
        io::ErrorKind::PermissionDenied,
        io::ErrorKind::StorageFull,
        io::ErrorKind::NotFound,
    ];
    let mut failures = 0;
    for kind in kinds {
        for steps in 1.. {
            let world = World::new();
            let kept = world.write("k.jpg", "one");
            let moves =
                ["a.jpg", "b.jpg", "c.jpg"].map(|name| ask(&world.write(name, "one"), &kept));
            let before = contents(&world);
            let hit = std::rc::Rc::new(std::cell::Cell::new(None));
            let what = hit.clone();
            let mut step = 0;
            let hook = move |name: &str| {
                apart(name)?;
                step += 1;
                if step == steps {
                    what.set(Some(name.to_owned()));
                    return Err(kind.into());
                }
                Ok(())
            };
            let journal = world.journal();
            let result = fault::with(hook, || {
                journal.execute(world.root(), &in_scanned(), &moves, &[], &mut |_| {})
            });
            let Some(hit) = hit.take() else {
                break;
            };
            assert_eq!(contents(&world), before, "{kind:?} at {hit}");
            world.assert_journal_is_clean();
            let Ok((batch, report)) = result else {
                assert!(moves.iter().all(|request| request.path.exists()));
                continue;
            };
            assert_eq!(report.done.len() + report.failed.len(), 3);
            for (path, _) in &report.failed {
                assert!(path.exists(), "{kind:?} at {hit}");
            }
            for path in &report.done {
                assert!(!path.exists(), "{kind:?} at {hit}");
            }
            if kind != io::ErrorKind::StorageFull {
                assert!(
                    report.failed.len() <= 1 || hit == "make folder",
                    "{kind:?} at {hit}"
                );
            }
            failures += report.failed.len();
            let listed: Vec<Batch> = if batch.entries.is_empty() {
                vec![]
            } else {
                vec![batch]
            };
            assert_eq!(journal.batches(), listed);
        }
    }
    assert!(failures > 20, "{failures}");
}

#[test]
fn a_copy_that_differs_is_not_trusted() {
    let world = World::new();
    let kept = world.write("k.jpg", "one");
    let loser = world.write("a.jpg", "one");
    let trash = world.path("!trash");
    for damage in ["onf", "on", "one and more"] {
        let trash = trash.clone();
        let hook = move |name: &str| {
            if name == "compare" {
                let part = fs::read_dir(&trash)?.next().unwrap()?.path();
                assert!(part.extension().unwrap() == "part");
                fs::write(part, damage)?;
            }
            apart(name)
        };
        let (batch, report) = fault::with(hook, || world.run(&in_scanned(), &[ask(&loser, &kept)]));
        assert_eq!(batch.entries, []);
        assert!(
            matches!(&report.failed[0].1, Trouble::Other(why) if why.contains("did not match"))
        );
        assert_eq!(fs::read_to_string(&loser).unwrap(), "one");
        assert!(!trash_exists(&world));
        world.assert_journal_is_clean();
    }
}

fn trash_exists(world: &World) -> bool {
    world.path("!trash").exists()
}

/// Windows keeps others from writing while the copy is made.
#[cfg(unix)]
#[test]
fn an_original_that_changes_while_it_is_copied_stays() {
    for step in ["copy", "compare", "remove original"] {
        let world = World::new();
        let kept = world.write("k.jpg", "one");
        let loser = world.write("a.jpg", "one");
        let original = loser.clone();
        let mut done = false;
        let hook = move |name: &str| {
            if name == step && !std::mem::replace(&mut done, true) {
                put(&original, "edited");
            }
            apart(name)
        };
        let (batch, report) = fault::with(hook, || world.run(&in_scanned(), &[ask(&loser, &kept)]));
        assert_eq!(report.done, Vec::<PathBuf>::new(), "{step}");
        assert_eq!(fs::read_to_string(&loser).unwrap(), "edited");
        // If the old content is in the trash folder already, it stays there and is listed.
        let left = world.files().get("!trash/a.jpg").cloned();
        assert_eq!(left.is_some(), batch.entries.len() == 1, "{step}");
        assert_eq!(world.journal().batches().len(), batch.entries.len());
    }
}

/// The removal of the original was on its drive when the power went, and the
/// copy's last rename was not yet on the other one.
#[test]
fn a_copy_that_a_power_cut_put_back_under_its_temporary_name() {
    for restoring in [false, true] {
        let world = World::new();
        let kept = world.write("k.jpg", "one");
        let loser = world.write("a.jpg", "one");
        let moves = [ask(&loser, &kept)];
        let batch = restoring.then(|| world.run(&in_scanned(), &moves).0);
        let to = if restoring {
            loser.clone()
        } else {
            world.path("!trash/a.jpg")
        };
        let notes = world.journal.path().to_path_buf();
        let hook = move |name: &str| {
            if name == "original removed" {
                let note = files(&notes)
                    .into_keys()
                    .find_map(|name| Some(name.strip_suffix(".copying")?.to_owned()));
                let part = to.with_file_name(format!(".dupe-{}.part", note.unwrap()));
                fs::rename(&to, part)?;
                fault::crash();
            }
            apart(name)
        };
        let journal = world.journal();
        let finished = fault::until_crash(|| {
            fault::with(hook, || match &batch {
                Some(batch) => drop(journal.restore(&batch.id, &trashed(batch))),
                None => drop(world.run(&in_scanned(), &moves)),
            })
        });
        assert!(finished.is_none());
        assert!(!loser.exists());

        let listed: Vec<PathBuf> = world.journal().batches().iter().flat_map(trashed).collect();
        assert_eq!(loser.exists(), restoring);
        if !restoring {
            assert_eq!(listed, [world.path("!trash/a.jpg")]);
        }
        assert_eq!(contents(&world)["one"], 2);
        world.assert_journal_is_clean();
    }
}

/// The temporary name is taken: that is no reason to go through other names for the file.
#[test]
fn a_temporary_copy_in_the_way() {
    let world = World::new();
    let kept = world.write("k.jpg", "one");
    let loser = world.write("a.jpg", "one");
    let journal = world.journal.path().to_path_buf();
    let trash = world.path("!trash");
    let mut tries = 0;
    let hook = move |name: &str| {
        if name == "create copy" {
            tries += 1;
            assert_eq!(tries, 1);
            let notes = files(&journal).into_keys();
            let name = notes.filter_map(|name| Some(name.strip_suffix(".copying")?.to_owned()));
            for name in name {
                fs::write(trash.join(format!(".dupe-{name}.part")), "in the way")?;
            }
        }
        apart(name)
    };
    let (_, report) = fault::with(hook, || world.run(&in_scanned(), &[ask(&loser, &kept)]));
    assert!(matches!(&report.failed[0].1, Trouble::Other(why) if why.contains("temporary copy")));
    assert!(loser.exists() && !trash_exists(&world));
    world.assert_journal_is_clean();
}

/// The original cannot be removed: the copy goes again, and the file counts as not moved.
#[test]
fn an_original_that_cannot_be_removed_leaves_no_second_copy() {
    let world = World::new();
    let kept = world.write("k.jpg", "one");
    let loser = world.write("a.jpg", "one");
    let hook = |name: &str| match name {
        "remove original" => Err(io::ErrorKind::PermissionDenied.into()),
        _ => apart(name),
    };
    let (_, report) = fault::with(hook, || world.run(&in_scanned(), &[ask(&loser, &kept)]));
    assert_eq!(report.failed, [(loser.clone(), Trouble::NoPermission)]);
    assert!(loser.exists() && !trash_exists(&world));

    // And when even that fails, the next start sees to it.
    let hook = |name: &str| match name {
        "remove original" | "remove copy" => Err(io::ErrorKind::PermissionDenied.into()),
        _ => apart(name),
    };
    let journal = world.journal();
    let (batch, report) = fault::with(hook, || {
        journal
            .execute(
                world.root(),
                &in_scanned(),
                &[ask(&loser, &kept)],
                &[],
                &mut |_| {},
            )
            .unwrap()
    });
    assert_eq!(report.failed.len(), 1);
    assert_eq!(batch.entries, []);
    assert!(loser.exists() && world.path("!trash/a.jpg").exists());
    assert!(journal.batches().is_empty(), "the file is where it was");
    assert!(world.journal().batches().is_empty());
    assert!(loser.exists() && !world.path("!trash/a.jpg").exists());
    world.assert_journal_is_clean();
}

/// A kept copy that took the old name has the same size, time and content as
/// the file in the trash folder. That must never pass for a move cut short.
#[test]
fn a_kept_copy_under_the_old_name_is_not_the_original() {
    let world = World::new();
    let (moves, renames) = scene(&world);
    let folder = world.journal.path().to_path_buf();
    // The note of the first copy comes back, as after a power cut.
    let hook = move |name: &str| {
        if name == "original removed" {
            for (note, text) in files(&folder) {
                if note.ends_with(".copying") {
                    fs::write(folder.join("again.copying"), text)?;
                }
            }
        }
        apart(name)
    };
    let (batch, report) = fault::with(hook, || world.run_all(&in_scanned(), &moves[..1], &renames));
    assert_eq!(report.failed, []);
    assert!(world.journal.path().join("again.copying").exists());
    let before = contents(&world);
    assert_eq!(world.journal().batches(), [batch]);
    assert_eq!(contents(&world), before);
}

/// A network drive can do as asked and lose the answer. The copy must never
/// go on the word of an error alone. (On Windows the open original keeps the
/// test from removing it.)
#[cfg(unix)]
#[test]
fn an_original_that_went_although_the_drive_says_not() {
    for whole_folder in [false, true] {
        let world = World::new();
        let kept = world.write("k.jpg", "one");
        let loser = world.write("2024/a.jpg", "one");
        let original = loser.clone();
        let hook = move |name: &str| {
            if name == "remove original" {
                fs::remove_file(&original)?;
                if whole_folder {
                    fs::remove_dir(original.parent().unwrap())?;
                }
                return Err(io::Error::other("the network went away"));
            }
            apart(name)
        };
        let (batch, report) = fault::with(hook, || world.run(&in_scanned(), &[ask(&loser, &kept)]));
        assert_eq!(report.done.len(), usize::from(!whole_folder));
        assert_eq!(world.files()["!trash/2024/a.jpg"], "one");
        assert_eq!(
            batch.entries.len(),
            1,
            "it is in the trash folder, so it is listed"
        );
        assert_eq!(world.journal().batches(), [batch]);
    }
}

/// On Unix a program being started holds copies of every open file for a moment, and with
/// them the lock. That must not look like another window at work.
#[cfg(unix)]
#[test]
fn the_lock_is_let_go_while_a_program_starts() {
    use std::os::unix::process::CommandExt;
    let world = World::new();
    let journal = world.journal();
    let lock = journal.lock().unwrap();
    let slow = std::thread::spawn(|| {
        let mut program = std::process::Command::new("true");
        // SAFETY: sleeping between fork and exec takes no lock and no memory.
        unsafe {
            program.pre_exec(|| {
                std::thread::sleep(Duration::from_millis(500));
                Ok(())
            });
        }
        program.status().unwrap()
    });
    std::thread::sleep(Duration::from_millis(200));
    drop(lock);
    assert!(journal.try_lock().unwrap().is_some());
    assert!(slow.join().unwrap().success());
}
