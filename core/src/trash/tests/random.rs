//! Random clean-ups, restores, faults and crashes, with a user who changes
//! things in between. Whatever happens, no content may be lost.

use std::collections::HashMap;

use super::*;

/// xorshift: the same numbers on every machine for one seed.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 16) as usize % sides
    }

    fn one_in(&mut self, n: usize) -> bool {
        self.roll(n) == 0
    }

    fn pick<'a, T>(&mut self, from: &'a [T]) -> &'a T {
        &from[self.roll(from.len())]
    }
}

const CONTENTS: [&str; 5] = ["alpha", "bravo", "a longer one", "delta", "echo echo"];
const FOLDERS: [&str; 4] = ["", "x/", "x/y/", "z/"];
const NAMES: [&str; 6] = [
    "a.jpg",
    "a (1).jpg",
    "a (2).jpg",
    "a (restored).jpg",
    "b.jpg",
    "b - Copy.jpg",
];

struct Run {
    world: World,
    away: TempDir,
    dice: Dice,
    places: Vec<TrashPlace>,
}

impl Run {
    fn is_trash(&self, path: &Path) -> bool {
        path.starts_with(self.away.path())
            || path.starts_with(self.world.path("bin"))
            || path.components().any(|part| part.as_os_str() == "!trash")
    }

    fn all(&self) -> Vec<(PathBuf, String)> {
        let mut all = Vec::new();
        for top in [self.world.root(), self.away.path()] {
            for (name, content) in files(top) {
                all.push((top.join(name), content));
            }
        }
        all
    }

    /// How many files have each content, temporary copies aside.
    fn count(&self) -> BTreeMap<String, usize> {
        let mut count = BTreeMap::new();
        for (path, content) in self.all() {
            if path.extension().is_none_or(|extension| extension != "part") {
                *count.entry(content).or_default() += 1;
            }
        }
        count
    }

    fn library(&self) -> Vec<(PathBuf, String)> {
        let mut all = self.all();
        all.retain(|(path, _)| !self.is_trash(path));
        all
    }

    /// The user adds, edits, renames and deletes.
    fn meddle(&mut self) {
        for _ in 0..self.dice.roll(6) {
            let path = format!("{}{}", self.dice.pick(&FOLDERS), self.dice.pick(&NAMES));
            let path = self.world.path(&path);
            match self.dice.roll(8) {
                0..=4 => {
                    if !path.exists() {
                        put(&path, self.dice.pick(&CONTENTS));
                    }
                }
                5 if path.exists() => fs::write(&path, self.dice.pick(&CONTENTS)).unwrap(),
                6 if path.exists() => fs::remove_file(&path).unwrap(),
                7 => {
                    let all = self.all();
                    if !all.is_empty() && self.dice.one_in(3) {
                        fs::remove_file(&self.dice.pick(&all).0).unwrap();
                    }
                }
                _ => {}
            }
        }
    }

    /// Runs `work` with now and then an error or a crash. True when it crashed.
    fn with_faults(&mut self, work: impl FnOnce(&Journal)) -> bool {
        let mut dice = Dice(self.dice.0 | 1);
        let faults = self.dice.one_in(3);
        let crash = self.dice.one_in(3).then(|| self.dice.roll(60));
        let copies = self.dice.one_in(2);
        let mut step = 0;
        let hook = move |name: &str| {
            if crash == Some(step) {
                fault::crash();
            }
            step += 1;
            if copies {
                apart(name)?;
            }
            if faults && dice.one_in(12) {
                return Err(match dice.roll(4) {
                    0 => io::ErrorKind::PermissionDenied.into(),
                    1 => io::ErrorKind::StorageFull.into(),
                    2 => io::ErrorKind::ResourceBusy.into(),
                    _ => io::Error::other("a fault"),
                });
            }
            Ok(())
        };
        let journal = self.world.journal();
        fault::until_crash(|| fault::with(hook, || work(&journal))).is_none()
    }

    fn clean_up(&mut self) {
        let library = self.library();
        let mut moves = Vec::new();
        let mut renames = Vec::new();
        for content in CONTENTS {
            let copies: Vec<&PathBuf> = (library.iter())
                .filter(|(_, found)| found == content)
                .map(|(path, _)| path)
                .collect();
            if copies.len() < 2 || self.dice.one_in(4) {
                continue;
            }
            let kept = *self.dice.pick(&copies);
            for copy in copies {
                // Now and then a wrong request: the copy that stays, or its own copy.
                if copy != kept || self.dice.one_in(10) {
                    moves.push(ask(copy, kept));
                }
            }
            let name = *self.dice.pick(&NAMES);
            if self.dice.one_in(2) {
                renames.push(rename(kept, name));
            }
        }
        let index = self.dice.roll(self.places.len());
        let place = self.places[index].clone();
        let root = self.world.root().to_path_buf();
        let late = self
            .dice
            .one_in(4)
            .then(|| moves.first().cloned())
            .flatten();
        self.with_faults(|journal| {
            let _ = journal.execute(&root, &place, &moves, &renames, &mut |_| {
                // Another program works on one of the files at the same time.
                if let Some(request) = &late
                    && let Ok(text) = fs::read_to_string(&request.path)
                {
                    put(&request.path, &text);
                }
            });
        });
    }

    fn restore(&mut self) {
        let batches = self.world.journal().batches();
        if batches.is_empty() {
            return;
        }
        let batch = self.dice.pick(&batches).clone();
        let mut some = trashed(&batch);
        if self.dice.one_in(2) {
            some.retain(|_| self.dice.one_in(2));
        }
        self.with_faults(|journal| {
            let _ = journal.restore(&batch.id, &some);
        });
    }

    /// After a start with no faults, the record and the trash folders agree.
    fn check(&self, before: &BTreeMap<String, usize>, what: &str) {
        let counted = self.count();
        for (content, count) in before {
            let now = counted.get(content).copied().unwrap_or(0);
            assert!(now >= *count, "{what} lost a {content:?}");
        }
        let journal = self.world.journal();
        assert_eq!(&self.count(), before, "{what}");
        let listed: HashSet<PathBuf> = journal.batches().iter().flat_map(trashed).collect();
        let there: HashSet<PathBuf> = (self.all().into_iter())
            .map(|(path, _)| path)
            .filter(|path| self.is_trash(path))
            .collect();
        assert_eq!(listed, there, "{what}");
        self.world.assert_journal_is_clean();
    }
}

fn play(seed: u64, rounds: usize) -> (usize, usize) {
    let world = World::new();
    let away = other_drive().unwrap_or_else(|| tempfile::tempdir().unwrap());
    let places = vec![
        in_scanned(),
        beside(),
        folder(&world.path("bin")),
        folder(away.path()),
    ];
    let mut run = Run {
        world,
        away,
        dice: Dice(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1),
        places,
    };
    let (mut moved, mut restored) = (0, 0);
    let in_trash = |run: &Run| {
        run.all()
            .iter()
            .filter(|(path, _)| run.is_trash(path))
            .count()
    };
    for round in 0..rounds {
        run.meddle();
        let before = run.count();
        let trash = in_trash(&run);
        run.clean_up();
        run.check(&before, &format!("seed {seed}, clean-up {round}"));
        moved += in_trash(&run) - trash;
        run.meddle();
        let before = run.count();
        let trash = in_trash(&run);
        if run.dice.one_in(2) {
            run.restore();
        }
        run.check(&before, &format!("seed {seed}, restore {round}"));
        restored += trash - in_trash(&run);
    }

    // In the end everything goes back, and nothing of dupe's stays.
    let before = run.count();
    let journal = run.world.journal();
    for batch in journal.batches() {
        let report = journal.restore(&batch.id, &trashed(&batch)).unwrap();
        assert_eq!(report.failed, [], "seed {seed}");
    }
    assert_eq!(run.count(), before, "seed {seed}");
    assert_eq!(in_trash(&run), 0, "seed {seed}");
    (moved, restored)
}

#[test]
fn no_content_is_ever_lost() {
    let number = |name: &str, default: u64| {
        let text = std::env::var(name).unwrap_or_default();
        text.parse().unwrap_or(default)
    };
    let first = number("DUPE_SEED", 1);
    let games = number("DUPE_GAMES", 40);
    let (mut moved, mut restored) = (0, 0);
    for seed in first..first + games {
        let (m, r) = play(seed, 8);
        moved += m;
        restored += r;
    }
    eprintln!("{games} games: {moved} files moved, {restored} restored");
    assert!(games < 40 || (moved > 300 && restored > 100));
}

/// Two scanned folders with the same names in them, trash folders they share,
/// kept files that change names, and restores in any order. Every file is one
/// of a kind but for its size, so any mix-up shows.
#[test]
fn every_file_comes_back_to_its_own_place() {
    let mut restored = 0;
    for seed in 1_u64..=12 {
        restored += play_with_places(Dice(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1));
    }
    assert!(restored > 100, "{restored}");
}

fn play_with_places(mut dice: Dice) -> usize {
    let world = World::new();
    let journal = world.journal();
    let roots = ["Camera", "Phone"].map(|name| world.path(name));
    for root in &roots {
        fs::create_dir(root).unwrap();
    }
    let places = [
        in_scanned(),
        beside(),
        folder(&world.path("shared")),
        folder(&roots[0].join("bin")),
    ];
    let read = |path: &Path| fs::read_to_string(path).ok();
    let library = |root: &Path| -> Vec<PathBuf> {
        let mut found: Vec<_> = files(root).into_keys().map(|rel| root.join(rel)).collect();
        found.retain(|path| !path.starts_with(roots[0].join("bin")));
        found.retain(|path| path.components().all(|part| part.as_os_str() != "!trash"));
        found
    };
    // What each clean-up moved, by its id and the path in the trash folder.
    let mut moved = HashMap::new();
    let (mut made, mut restored) = (0, 0);
    for _ in 0..25 {
        for _ in 0..4 {
            let root = dice.pick(&roots);
            let path = root.join(format!("{}{}", dice.pick(&FOLDERS), dice.pick(&NAMES)));
            if !path.exists() {
                made += 1;
                put(&path, &format!("picture {made:04}"));
            }
        }

        let root = dice.pick(&roots).clone();
        let mut there = library(&root);
        if there.len() > 1 {
            let kept = there.swap_remove(dice.roll(there.len()));
            there.retain(|_| dice.one_in(2));
            let moves: Vec<_> = there.iter().map(|path| ask(path, &kept)).collect();
            let renames = [rename(&kept, dice.pick(&NAMES))];
            let before = world.files();
            let place = dice.pick(&places);
            let (batch, report) = journal
                .execute(&root, place, &moves, &renames, &mut |_| {})
                .unwrap();
            assert_eq!(report.done, there);
            for entry in &batch.entries {
                let rel = entry.original.strip_prefix(world.root()).unwrap();
                let content = before[&rel.to_string_lossy().replace('\\', "/")].clone();
                assert_eq!(read(&entry.trashed).as_ref(), Some(&content));
                moved.insert((batch.id.clone(), entry.trashed.clone()), content);
            }
        }

        // The person empties some of the trash, and changes some of the names.
        let batches = journal.batches();
        for entry in batches.iter().flat_map(|batch| &batch.entries) {
            let content = &moved[&(owner(&batches, entry), entry.trashed.clone())];
            assert_eq!(read(&entry.trashed).as_ref(), Some(content));
            if dice.one_in(12) {
                fs::remove_file(&entry.trashed).unwrap();
            }
        }
        for path in library(dice.pick(&roots)) {
            let to = path.with_file_name(*dice.pick(&NAMES));
            if dice.one_in(6) && !to.exists() {
                fs::rename(&path, &to).unwrap();
            }
        }

        let batches = journal.batches();
        if batches.is_empty() || dice.one_in(3) {
            continue;
        }
        let batch = dice.pick(&batches);
        let mut some = batch.entries.clone();
        some.retain(|_| dice.one_in(2));
        let paths: Vec<_> = some.iter().map(|entry| entry.trashed.clone()).collect();
        let count = world.files().len();
        let report = journal.restore(&batch.id, &paths).unwrap();
        assert_eq!((report.failed, &report.done), (vec![], &paths));
        assert_eq!(world.files().len(), count);
        for entry in &some {
            let elsewhere = report.elsewhere.iter().find(|r| r.from == entry.original);
            let now = elsewhere.map_or(&entry.original, |renamed| &renamed.to);
            let content = &moved[&(batch.id.clone(), entry.trashed.clone())];
            assert_eq!(read(now).as_ref(), Some(content), "{}", now.display());
            restored += 1;
        }
    }
    restored
}

/// The id of the clean-up that lists `entry`.
fn owner(batches: &[Batch], entry: &Entry) -> String {
    let mut owners = batches.iter().filter(|b| b.entries.contains(entry));
    let id = owners.next().unwrap().id.clone();
    assert!(owners.next().is_none(), "two clean-ups list one file");
    id
}

/// A program that starts just as dupe lets go of its lock holds it for a
/// moment longer: ffmpeg does, for a video's preview. What a crash left must
/// be cleared up all the same. Windows gives a new program no such handles.
#[test]
#[cfg(unix)]
fn a_program_that_starts_meanwhile_does_not_look_like_another_window() {
    let done = std::sync::atomic::AtomicBool::new(false);
    thread::scope(|scope| {
        for _ in 0..2 {
            scope.spawn(|| {
                while !done.load(std::sync::atomic::Ordering::Relaxed) {
                    let program = std::env::current_exe().unwrap();
                    let mut program = std::process::Command::new(program);
                    let _ = program.args(["--list", "nothing"]).output();
                }
            });
        }
        let games =
            std::panic::catch_unwind(|| (1..=20).map(|seed| play(seed, 8).0).sum::<usize>());
        done.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(games.unwrap() > 100);
    });
}
