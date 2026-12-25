//! What only Windows has. Wine has some of it: a test that finds its ground
//! missing says so and ends. Drives of other kinds, network shares and cloud
//! files are made by the test itself, where it may.

use std::{
    ffi::OsStr,
    mem::zeroed,
    os::windows::{
        ffi::OsStrExt,
        fs::{FileTimesExt, MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    process::{Command, Stdio},
    ptr::{null, null_mut},
};

use windows_sys::Win32::{
    Foundation::CloseHandle,
    Globalization::{CSTR_EQUAL, CompareStringOrdinal},
    Storage::{
        CloudFilters::{
            CF_CONVERT_FLAG_MARK_IN_SYNC, CF_CREATE_FLAG_NONE, CF_HYDRATION_POLICY_FULL,
            CF_PLACEHOLDER_CREATE_FLAG_MARK_IN_SYNC, CF_PLACEHOLDER_CREATE_INFO,
            CF_POPULATION_POLICY_ALWAYS_FULL, CF_REGISTER_FLAG_NONE, CF_SYNC_POLICIES,
            CF_SYNC_REGISTRATION,
        },
        FileSystem::{
            FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_OFFLINE,
            FILE_ATTRIBUTE_READONLY, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
            FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_SYSTEM, FILE_FLAG_OPEN_REPARSE_POINT,
            GetShortPathNameW, SetFileAttributesW,
        },
    },
    System::{
        IO::DeviceIoControl,
        Ioctl::FSCTL_SET_REPARSE_POINT,
        LibraryLoader::{GetProcAddress, LoadLibraryW},
        Memory::{
            CreateFileMappingW, FILE_MAP_READ, MapViewOfFile, PAGE_READONLY, UnmapViewOfFile,
        },
    },
};

use super::{crash::crash_everywhere, moves::there_and_back, *};

fn on_wine() -> bool {
    Path::new(r"C:\windows\system32\wineboot.exe").exists()
}

/// GitHub and others set it. There a test may add a drive to the machine.
fn on_ci() -> bool {
    std::env::var_os("CI").is_some()
}

fn skipped(why: &str) {
    eprintln!("skipped: {why}");
}

fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain([0]).collect()
}

/// Whether the command ran and was happy.
fn ran(program: &str, arguments: &[&OsStr]) -> bool {
    Command::new(program)
        .args(arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

fn set_attributes(path: &Path, attributes: u32) {
    let path = wide(path);
    assert_ne!(
        unsafe { SetFileAttributesW(path.as_ptr(), attributes) },
        0,
        "{}",
        io::Error::last_os_error()
    );
}

fn attributes(path: &Path) -> u32 {
    fs::symlink_metadata(path).unwrap().file_attributes()
}

/// As [`ask`], for a file that cannot be read.
fn ask_unread(path: &Path, kept: &Path) -> MoveRequest {
    let meta = disk::stat(path).unwrap();
    MoveRequest {
        path: path.to_path_buf(),
        size: meta.len(),
        modified_ms: meta.modified().ok().map(disk::to_ms),
        ..ask(kept, kept)
    }
}

/// How often `content` is anywhere in the scanned folder, trash folders included.
fn count(world: &World, content: &str) -> usize {
    world.files().values().filter(|at| *at == content).count()
}

#[test]
fn each_error_is_told_as_what_it_is() {
    let told = |code| disk::trouble(&io::Error::from_raw_os_error(code));
    for code in [32, 33, 303, 1224] {
        assert_eq!(told(code), Trouble::InUse, "{code}");
    }
    for code in [5, 19] {
        assert_eq!(told(code), Trouble::NoPermission, "{code}");
    }
    for code in [39, 112, 1295] {
        assert_eq!(told(code), Trouble::DiskFull, "{code}");
    }
    for (code, words) in [
        (223, "larger than the drive"),
        (206, "too long"),
        (123, "does not allow its name"),
        // OneDrive is not running, and a driver that a file needs is missing.
        (362, "The system said"),
        (1920, "The system said"),
    ] {
        let told = told(code);
        assert!(
            matches!(&told, Trouble::Other(why) if why.contains(words)),
            "{code}: {told:?}"
        );
    }
}

/// The file system's rule and not Unicode's: in Turkish names these are different letters.
#[test]
fn names_differ_where_the_file_system_says_so() {
    for unit in 0..=u16::MAX {
        let upper = sys::upper(unit);
        assert_eq!(sys::upper(upper), upper, "{unit:04X}");
        let same = |a: u16, b: u16| unsafe {
            CompareStringOrdinal([a].as_ptr(), 1, [b].as_ptr(), 1, 1) == CSTR_EQUAL
        };
        assert!(same(unit, upper), "{unit:04X}");
        let unicode = char::from_u32(unit.into()).map(|c| c.to_uppercase().collect::<Vec<_>>());
        if let Some([other]) = unicode.as_deref()
            && let Ok(other) = u16::try_from(u32::from(*other))
        {
            assert_eq!(same(unit, other), sys::upper(other) == upper, "{unit:04X}");
        }
    }

    let world = World::new();
    for (name, other, same) in [
        ("sınıf", "SINIF", false),
        ("ſ", "S", false),
        ("µ", "Μ", false),
        ("ß", "SS", false),
        ("zoë", "ZOË", true),
        ("ÿ", "Ÿ", true),
        ("ᾳ", "ᾼ", true),
        ("ж", "Ж", true),
    ] {
        let path = world.write(name, "one");
        assert_eq!(world.path(other).exists(), same, "{name} {other}");
        let folded = paths::fold(name.as_ref()) == paths::fold(other.as_ref());
        assert_eq!(folded, same, "{name} {other}");
        fs::remove_file(path).unwrap();
    }

    // With one name for both, the older clean-up would lose sight of its file.
    let kept = world.write("k.jpg", "one");
    for name in ["Sınıf.jpg", "Sinif.jpg"] {
        let loser = world.write(name, "one");
        let (_, report) = world.run(&in_scanned(), &[ask(&loser, &kept)]);
        assert_eq!(report.failed, []);
    }
    let batches = world.journal().batches();
    assert_eq!(batches.len(), 2);
    for batch in batches {
        let report = world.journal().restore(&batch.id, &trashed(&batch));
        assert_eq!(report.unwrap().failed, []);
    }
    assert!(world.path("Sınıf.jpg").exists() && world.path("Sinif.jpg").exists());
}

/// Names that Explorer cannot make or open, but Linux, a camera or a phone can.
#[test]
fn names_that_only_the_long_form_can_reach() {
    for hook in [|_: &str| Ok(()), apart] {
        let world = World::new();
        let kept = world.write("k.jpg", "one");
        // What Windows would take each of them for.
        world.write("a.jpg", "another photo");
        let mut moves = Vec::new();
        for name in ["a.jpg.", "a.jpg ", "nul.jpg", "com1", "folder./b.jpg"] {
            let path = world.root().join(name.replace('/', "\\"));
            let real = sys::real(&path);
            fs::create_dir_all(real.parent().unwrap()).unwrap();
            if let Err(error) = fs::write(&real, "one") {
                skipped(&format!("{name:?} cannot be made here: {error}"));
                continue;
            }
            moves.push(ask_unread(&path, &kept));
        }
        let (batch, report) = fault::with(hook, || world.run(&in_scanned(), &moves));
        assert_eq!(report.failed, []);
        assert!(moves.iter().all(|request| !disk::is_there(&request.path)));
        let report = fault::with(hook, || {
            world.journal().restore(&batch.id, &trashed(&batch))
        });
        let report = report.unwrap();
        assert_eq!((report.failed, report.elsewhere), (vec![], vec![]));
        assert!(moves.iter().all(|request| disk::is_there(&request.path)));
        assert_eq!(
            fs::read_to_string(world.path("a.jpg")).unwrap(),
            "another photo"
        );
    }
}

/// Files copied from a CD or a camera are often read-only.
#[test]
fn read_only_and_hidden_files_go_and_come_back_as_they_were() {
    const MARKS: u32 = FILE_ATTRIBUTE_READONLY | FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM;
    for hook in [|_: &str| Ok(()), apart] {
        let world = World::new();
        let kept = world.write("k.jpg", "one");
        let read_only = world.write("a.jpg", "one");
        let all_three = world.write("b.jpg", "one");
        set_attributes(&read_only, FILE_ATTRIBUTE_READONLY);
        set_attributes(&all_three, MARKS);
        let moves = [ask(&read_only, &kept), ask(&all_three, &kept)];
        let (batch, report) = fault::with(hook, || world.run(&in_scanned(), &moves));
        assert_eq!(report.failed, []);
        assert_eq!(world.files().len(), 3);
        let marks = |path: &Path| attributes(path) & MARKS;
        assert_eq!(marks(&batch.entries[0].trashed), FILE_ATTRIBUTE_READONLY);
        assert_eq!(marks(&batch.entries[1].trashed), MARKS);
        let report = fault::with(hook, || {
            world.journal().restore(&batch.id, &trashed(&batch))
        });
        assert_eq!(report.unwrap().failed, []);
        assert_eq!(marks(&read_only), FILE_ATTRIBUTE_READONLY);
        assert_eq!(marks(&all_three), MARKS);
        for path in [&read_only, &all_three] {
            set_attributes(path, FILE_ATTRIBUTE_NORMAL);
        }
    }
}

/// An indexer reads the original while it goes to another drive. The name must
/// be free at once: the kept file is to have it.
#[test]
fn a_name_is_free_though_the_original_is_still_read() {
    let world = World::new();
    let marked = world.write("a (1).jpg", "one");
    let loser = world.write("a.jpg", "one");
    let reader = fs::File::open(&loser).unwrap();
    let moves = [ask(&loser, &marked)];
    let (batch, report) = fault::with(apart, || {
        world.run_all(&in_scanned(), &moves, &[rename(&marked, "a.jpg")])
    });
    assert_eq!(report.done, [loser]);
    if batch.renamed.is_empty() && on_wine() {
        skipped("this Wine keeps the name until the reader is done");
        return;
    }
    assert_eq!(report.failed, []);
    assert_eq!(batch.renamed.len(), 1);
    drop(reader);
    assert_eq!(count(&world, "one"), 2);
}

/// A viewer shows a photo from memory and has closed the file itself.
#[test]
fn a_file_mapped_into_memory_goes_or_is_in_use() {
    let world = World::new();
    let kept = world.write("k.jpg", "one");
    let loser = world.write("a.jpg", "one");
    let view = {
        let file = fs::File::open(&loser).unwrap();
        // SAFETY: the file is open; a view outlives its mapping's handle.
        unsafe {
            let map = CreateFileMappingW(file.as_raw_handle(), null(), PAGE_READONLY, 0, 0, null());
            assert!(!map.is_null());
            let view = MapViewOfFile(map, FILE_MAP_READ, 0, 0, 0);
            CloseHandle(map);
            view
        }
    };
    assert!(!view.Value.is_null());
    let (_, report) = fault::with(apart, || world.run(&in_scanned(), &[ask(&loser, &kept)]));
    if report.done.is_empty() {
        assert_eq!(report.failed, [(loser.clone(), Trouble::InUse)]);
        assert!(loser.exists() && !world.path("!trash").exists());
    }
    assert_eq!(count(&world, "one"), 2);
    // SAFETY: mapped above, and not used again.
    unsafe { UnmapViewOfFile(view) };
}

#[test]
fn hidden_streams_and_times_go_to_another_drive_too() {
    let world = World::new();
    let kept = world.write("k.jpg", "one");
    let loser = world.write("a.jpg", "one");
    let streams = [
        (":Zone.Identifier", "[ZoneTransfer]\r\nZoneId=3\r\n"),
        // Where Windows XP put the comments on a picture.
        (":\u{5}SummaryInformation", "summer 2004"),
    ];
    let with = |path: &Path, stream: &str| {
        let mut path = path.as_os_str().to_os_string();
        path.push(stream);
        PathBuf::from(path)
    };
    let made = streams
        .iter()
        .all(|(name, text)| fs::write(with(&loser, name), text).is_ok());
    if on_wine() || !made {
        skipped("no hidden streams here");
        return;
    }
    let time = SystemTime::UNIX_EPOCH + Duration::from_secs(1_100_000_000);
    fs::File::options()
        .write(true)
        .open(&loser)
        .and_then(|file| file.set_times(fs::FileTimes::new().set_modified(time).set_created(time)))
        .unwrap();
    let (batch, report) = fault::with(apart, || world.run(&in_scanned(), &[ask(&loser, &kept)]));
    assert_eq!(report.failed, []);
    let there = batch.entries[0].trashed.clone();
    let check = |path: &Path| {
        for (name, text) in streams {
            let kept = fs::read_to_string(with(path, name));
            assert_eq!(kept.ok().as_deref(), Some(text), "{name:?}");
        }
        assert_eq!(modified(path), time);
        assert_eq!(fs::metadata(path).unwrap().created().unwrap(), time);
    };
    check(&there);
    let report = fault::with(apart, || world.journal().restore(&batch.id, &[there]));
    assert_eq!(report.unwrap().failed, []);
    check(&loser);
}

/// Windows gives a new file the created time of one that had the name a moment
/// ago. The kept file takes such a name, and so does a restored one.
#[test]
fn a_file_keeps_its_created_time_under_a_name_just_left() {
    let world = World::new();
    let marked = world.write("a (1).jpg", "one");
    let plain = world.write("a.jpg", "one");
    let time = |years: u64| SystemTime::UNIX_EPOCH + Duration::from_secs(years * 31_557_600);
    let created = |path: &Path| fs::metadata(path).unwrap().created().unwrap();
    for (path, years) in [(&marked, 40), (&plain, 45)] {
        let file = fs::File::options().write(true).open(path).unwrap();
        file.set_times(fs::FileTimes::new().set_created(time(years)))
            .unwrap();
    }
    if created(&marked) != time(40) {
        skipped("created times are not kept here");
        return;
    }
    let moves = [ask(&plain, &marked)];
    let (batch, report) = world.run_all(&in_scanned(), &moves, &[rename(&marked, "a.jpg")]);
    assert_eq!((report.failed, batch.renamed.len()), (vec![], 1));
    assert_eq!(created(&plain), time(40));
    assert_eq!(created(&batch.entries[0].trashed), time(45));
    let report = world.journal().restore(&batch.id, &trashed(&batch));
    assert_eq!(report.unwrap().failed, []);
    assert_eq!(created(&plain), time(45));
    assert_eq!(created(&marked), time(40));
}

/// `compact /exe` keeps a file as a stub that a driver fills in on reading, as
/// Data Deduplication does on a server. The copy must be the photo, not the stub.
#[test]
fn a_file_that_windows_puts_together_on_reading_is_copied_whole() {
    let world = World::new();
    let text = "a photo that packs well\n".repeat(20_000);
    let kept = world.write("k.jpg", &text);
    let loser = world.write("a.jpg", &text);
    let arguments = ["/c", "/exe:lzx"].map(OsStr::new);
    if !ran("compact", &[arguments[0], arguments[1], loser.as_os_str()]) {
        skipped("this drive does not compress files this way");
        return;
    }
    let (batch, report) = fault::with(apart, || world.run(&in_scanned(), &[ask(&loser, &kept)]));
    assert_eq!(report.failed, []);
    assert!(fs::read_to_string(&batch.entries[0].trashed).unwrap() == text);
    let report = fault::with(apart, || {
        world.journal().restore(&batch.id, &trashed(&batch))
    });
    assert_eq!(report.unwrap().failed, []);
    assert!(fs::read_to_string(&loser).unwrap() == text);
}

/// Without its driver such a file cannot be read. What is in its place must not
/// be taken for the photo: the original would go for a copy of nothing.
#[test]
fn a_file_whose_driver_is_missing_stays() {
    let world = World::new();
    let kept = world.write("k.jpg", "one");
    let loser = world.write("a.jpg", "one");
    // A tag that is not Microsoft's, with the GUID those need, and four bytes of its own.
    let mut stub = Vec::new();
    stub.extend(0x4711_u32.to_le_bytes());
    stub.extend(4_u16.to_le_bytes());
    stub.extend(0_u16.to_le_bytes());
    stub.extend(0x9d3c_4b1e_77f0_4a52_8e21_0d6b_5a3f_c914_u128.to_le_bytes());
    stub.extend([1, 2, 3, 4]);
    let made = {
        let file = fs::File::options()
            .write(true)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&loser)
            .unwrap();
        let mut written = 0;
        // SAFETY: the file is open, and the size is that of `stub`.
        unsafe {
            DeviceIoControl(
                file.as_raw_handle(),
                FSCTL_SET_REPARSE_POINT,
                stub.as_ptr().cast(),
                stub.len() as u32,
                null_mut(),
                0,
                &mut written,
                null_mut(),
            )
        }
    };
    if made == 0 || fs::read(&loser).is_ok() {
        skipped("no such files here");
        return;
    }
    let moves = [ask_unread(&loser, &kept)];
    let (_, report) = fault::with(apart, || world.run(&in_scanned(), &moves));
    assert_eq!(report.done, Vec::<PathBuf>::new());
    assert!(disk::is_there(&loser) && !world.path("!trash").exists());
    world.assert_journal_is_clean();
    // On its own drive the file goes and comes back as it is.
    let (batch, report) = world.run(&in_scanned(), &moves);
    assert_eq!(report.failed, []);
    let report = world.journal().restore(&batch.id, &trashed(&batch));
    assert_eq!(report.unwrap().failed, []);
    assert!(disk::is_there(&loser));
}

/// `C:\…` as the same folder over the network, if this machine shares its drives.
fn over_the_network(path: &Path) -> Option<PathBuf> {
    let text = path.to_str()?;
    let (drive, rest) = text.split_once(':')?;
    let there = PathBuf::from(format!(
        r"\\localhost\{drive}$\{}",
        rest.trim_start_matches('\\')
    ));
    (!on_wine() && there.exists()).then_some(there)
}

/// However it is written, there is one photo and it must stay.
#[test]
fn one_file_by_two_ways_is_not_two_copies() {
    let world = World::new();
    let file = world.write("a long folder name/a long file name.jpg", "one");
    let folder = file.parent().unwrap().to_path_buf();
    let mut ways = Vec::new();

    let junction = world.path("junction");
    let arguments = ["/c", "mklink", "/J"].map(OsStr::new);
    let paths = [junction.as_os_str(), folder.as_os_str()];
    if ran("cmd", &[&arguments[..], &paths[..]].concat()) && junction.exists() {
        ways.push(junction.join("a long file name.jpg"));
    } else {
        skipped("no junctions here");
    }
    let mut short = [0_u16; 1024];
    let long = wide(&file);
    // SAFETY: the path is NUL-terminated, and the size is that of `short`.
    let length =
        unsafe { GetShortPathNameW(long.as_ptr(), short.as_mut_ptr(), short.len() as u32) };
    let short = PathBuf::from(String::from_utf16_lossy(&short[..length as usize]));
    if length > 0 && !paths::same(&short, &file) {
        ways.push(short);
    } else {
        skipped("no short names here");
    }
    match over_the_network(&file) {
        Some(way) => ways.push(way),
        None => skipped("no network shares here"),
    }
    let drive = "Q:";
    let subst = on_ci()
        && !Path::new(r"Q:\").exists()
        && ran("subst", &[drive.as_ref(), folder.as_os_str()]);
    if subst {
        ways.push(PathBuf::from(r"Q:\a long file name.jpg"));
    } else {
        skipped("no drive letters to give away here");
    }

    let mut results = Vec::new();
    for way in &ways {
        assert_eq!(fs::read_to_string(way).unwrap(), "one", "{way:?}");
        for request in [ask(way, &file), ask(&file, way)] {
            let (batch, report) = world.run(&in_scanned(), &[request]);
            results.push((way, batch.entries.len(), report, file.exists()));
        }
    }
    if subst {
        ran("subst", &[drive.as_ref(), "/d".as_ref()]);
    }
    let _ = fs::remove_dir(&junction);
    for (way, entries, report, stayed) in results {
        eprintln!("{way:?}: {:?}", report.failed);
        assert!(stayed, "{way:?}");
        assert_eq!((entries, report.failed.len()), (0, 1), "{way:?}");
    }
}

#[test]
fn a_trash_folder_in_a_folder_that_is_closed_to_us() {
    let world = World::new();
    let moves = [ask(
        &world.write("a.jpg", "one"),
        &world.write("k.jpg", "one"),
    )];
    let locked = world.path("locked");
    fs::create_dir(&locked).unwrap();
    // Everyone, by number since the name is in the system's language.
    let icacls = |arguments: &[&str]| {
        let mut all = vec![locked.as_os_str()];
        all.extend(arguments.iter().map(OsStr::new));
        ran("icacls", &all)
    };
    icacls(&["/deny", "*S-1-1-0:(WD,AD)"]);
    if fs::create_dir(locked.join("probe")).is_ok() {
        skipped("this user may write anywhere");
        return;
    }
    let (_, report) = world.run(&folder(&locked.join("trash")), &moves);
    icacls(&["/remove:d", "*S-1-1-0"]);
    assert_eq!(
        report.failed,
        [(moves[0].path.clone(), Trouble::NoPermission)]
    );
    assert!(moves[0].path.exists());
}

/// Everything there is to a clean-up, with the photos on `drive`, with the trash
/// folder there, and with a crash at every step.
fn works_on(drive: &Path, what: &str) {
    eprintln!("on {what}: {}", drive.display());
    assert!(sys::free_space(&sys::real(drive)).is_some(), "{what}");

    let world = World::on(drive);
    there_and_back(&world, &in_scanned(), &world.path("!trash"));
    let world = World::on(drive);
    there_and_back(&world, &beside(), world.root());
    let here = tempfile::tempdir().unwrap();
    let trash = here.path().join("trash");
    there_and_back(&World::on(drive), &folder(&trash), &trash);
    let there = tempfile::tempdir_in(drive).unwrap();
    let trash = there.path().join("trash");
    there_and_back(&World::new(), &folder(&trash), &trash);

    // A read-only file that takes the plain name, both ways and between drives.
    let world = World::on(drive);
    let marked = world.write("a (1).jpg", "one");
    let plain = world.write("a.jpg", "one");
    for path in [&marked, &plain] {
        set_attributes(path, FILE_ATTRIBUTE_READONLY);
    }
    let moves = [ask(&plain, &marked)];
    let renames = [rename(&marked, "a.jpg")];
    for place in [in_scanned(), folder(&here.path().join("trash"))] {
        let (batch, report) = world.run_all(&place, &moves, &renames);
        assert_eq!((report.failed, batch.renamed.len()), (vec![], 1), "{what}");
        let report = world.journal().restore(&batch.id, &trashed(&batch));
        let report = report.unwrap();
        assert_eq!(
            (report.failed, report.elsewhere),
            (vec![], vec![]),
            "{what}"
        );
        for path in [&marked, &plain] {
            let marks = attributes(path);
            assert_ne!(marks & FILE_ATTRIBUTE_READONLY, 0, "{what}");
        }
    }
    for path in [&marked, &plain] {
        set_attributes(path, FILE_ATTRIBUTE_NORMAL);
    }

    crash_everywhere(drive, |_| Ok(()));
    let number = sys::identity(&sys::real(world.root())).unwrap();
    eprintln!("file numbers on {what}: {number:x?}");
    // Without them both copies may stay after a crash between drives.
    if number.is_some() {
        crash_everywhere(drive, apart);
    }
}

/// A drive with another file system, kept in a file and seen as a folder.
struct Disk {
    file: PathBuf,
    folder: PathBuf,
    _home: TempDir,
}

fn diskpart(home: &Path, script: &str) -> Result<(), String> {
    let file = home.join("script.txt");
    fs::write(&file, script).unwrap();
    let output = Command::new("diskpart").arg("/s").arg(file).output();
    let output = output.map_err(|error| error.to_string())?;
    if output.status.success() {
        return Ok(());
    }
    Err(String::from_utf8_lossy(&output.stdout).into_owned())
}

impl Disk {
    /// Needs an administrator.
    fn new(format: &str) -> Self {
        let home = tempfile::tempdir().unwrap();
        let disk = Self {
            file: home.path().join("disk.vhdx"),
            folder: home.path().join("disk"),
            _home: home,
        };
        fs::create_dir(&disk.folder).unwrap();
        let script = format!(
            "create vdisk file=\"{}\" maximum=300 type=expandable\r\n\
             attach vdisk\r\n\
             create partition primary\r\n\
             format fs={format} quick label=DUPE\r\n\
             assign mount=\"{}\"\r\n",
            disk.file.display(),
            disk.folder.display()
        );
        diskpart(disk.file.parent().unwrap(), &script).unwrap();
        let mounted = attributes(&disk.folder) & FILE_ATTRIBUTE_REPARSE_POINT != 0;
        assert!(mounted, "the drive is not at {}", disk.folder.display());
        disk
    }
}

impl Drop for Disk {
    fn drop(&mut self) {
        let script = format!(
            "select vdisk file=\"{}\"\r\ndetach vdisk\r\n",
            self.file.display()
        );
        if let Err(error) = diskpart(self.file.parent().unwrap(), &script) {
            eprintln!("{} is still attached: {error}", self.file.display());
        }
        // The folder leads nowhere now, and must not be followed.
        let _ = fs::remove_dir(&self.folder);
    }
}

/// Memory cards and USB sticks: times to two seconds, no hidden streams, and a
/// file's number is only its place in the folder.
#[test]
fn a_memory_card() {
    if on_wine() || !on_ci() {
        skipped("this test adds drives to the machine");
        return;
    }
    for format in ["fat32", "exfat"] {
        let disk = Disk::new(format);
        works_on(&disk.folder, format);
    }
}

#[test]
fn a_network_share() {
    let Some(share) = over_the_network(&std::env::temp_dir()) else {
        skipped("no network shares here");
        return;
    };
    works_on(&share, "a network share");
}

#[test]
fn a_second_drive() {
    let Some(drive) = other_drive() else {
        skipped("this machine has one drive");
        return;
    };
    works_on(drive.path(), "a second drive");
}

/// The mark that Windows' own archive drives set, and anyone can.
#[test]
fn a_file_marked_as_away_stays() {
    let world = World::new();
    let kept = world.write("k.jpg", "one");
    let loser = world.write("a.jpg", "one");
    set_attributes(&loser, FILE_ATTRIBUTE_OFFLINE);
    if attributes(&loser) & FILE_ATTRIBUTE_OFFLINE == 0 {
        skipped("the mark is not kept here");
        return;
    }
    let (_, report) = world.run(&in_scanned(), &[ask(&loser, &kept)]);
    assert!(
        matches!(&report.failed[..], [(_, Trouble::Other(why))] if why.contains("only in the cloud")),
        "{report:?}"
    );
    assert!(loser.exists());
}

/// A folder kept the way OneDrive keeps its own, while OneDrive is not running:
/// whoever reads a file that is only in the cloud gets an error for it.
struct CloudFolder {
    folder: Vec<u16>,
    library: *mut std::ffi::c_void,
}

impl CloudFolder {
    fn function(&self, name: &std::ffi::CStr) -> unsafe extern "system" fn() -> isize {
        // SAFETY: the library stays loaded, and the name is NUL-terminated.
        unsafe { GetProcAddress(self.library, name.as_ptr().cast()) }.unwrap()
    }

    fn new(folder: &Path) -> Option<Self> {
        type Register = unsafe extern "system" fn(
            *const u16,
            *const CF_SYNC_REGISTRATION,
            *const CF_SYNC_POLICIES,
            i32,
        ) -> i32;
        // SAFETY: NUL-terminated.
        let library = unsafe { LoadLibraryW(wide("cldapi.dll").as_ptr()) };
        if on_wine() || library.is_null() {
            return None;
        }
        let cloud = Self {
            folder: wide(folder),
            library,
        };
        let (name, version) = (wide("dupe test"), wide("1"));
        // SAFETY: these are plain numbers and pointers, and zero is allowed in each.
        let (mut registration, mut policies): (CF_SYNC_REGISTRATION, CF_SYNC_POLICIES) =
            unsafe { zeroed() };
        registration.StructSize = size_of::<CF_SYNC_REGISTRATION>() as u32;
        registration.ProviderName = name.as_ptr();
        registration.ProviderVersion = version.as_ptr();
        policies.StructSize = size_of::<CF_SYNC_POLICIES>() as u32;
        policies.Hydration.Primary = CF_HYDRATION_POLICY_FULL;
        policies.Population.Primary = CF_POPULATION_POLICY_ALWAYS_FULL;
        // SAFETY: the type is the one in cfapi.h, and what the pointers lead to outlives the call.
        let result = unsafe {
            let register: Register = std::mem::transmute(cloud.function(c"CfRegisterSyncRoot"));
            register(
                cloud.folder.as_ptr(),
                &registration,
                &policies,
                CF_REGISTER_FLAG_NONE,
            )
        };
        if result < 0 {
            eprintln!("CfRegisterSyncRoot: {result:08X}");
            // Not registered, so nothing to undo.
            std::mem::forget(cloud);
            return None;
        }
        Some(cloud)
    }

    /// A file that is only in the cloud.
    fn away(&self, name: &str, size: i64) {
        type Create = unsafe extern "system" fn(
            *const u16,
            *mut CF_PLACEHOLDER_CREATE_INFO,
            u32,
            i32,
            *mut u32,
        ) -> i32;
        let name = wide(name);
        let identity = [1_u8];
        // 1 January 2020.
        let time = 132_223_104_000_000_000;
        // SAFETY: plain numbers and pointers.
        let mut info: CF_PLACEHOLDER_CREATE_INFO = unsafe { zeroed() };
        info.RelativeFileName = name.as_ptr();
        info.FsMetadata.FileSize = size;
        info.FsMetadata.BasicInfo.CreationTime = time;
        info.FsMetadata.BasicInfo.LastAccessTime = time;
        info.FsMetadata.BasicInfo.LastWriteTime = time;
        info.FsMetadata.BasicInfo.ChangeTime = time;
        info.FsMetadata.BasicInfo.FileAttributes = FILE_ATTRIBUTE_NORMAL;
        info.FileIdentity = identity.as_ptr().cast();
        info.FileIdentityLength = 1;
        info.Flags = CF_PLACEHOLDER_CREATE_FLAG_MARK_IN_SYNC;
        let mut made = 0;
        // SAFETY: as above.
        let result = unsafe {
            let create: Create = std::mem::transmute(self.function(c"CfCreatePlaceholders"));
            create(
                self.folder.as_ptr(),
                &mut info,
                1,
                CF_CREATE_FLAG_NONE,
                &mut made,
            )
        };
        assert!(result >= 0, "CfCreatePlaceholders: {result:08X}");
    }

    /// Makes a file one that is here and in the cloud.
    fn in_step(&self, path: &Path) {
        type Convert = unsafe extern "system" fn(
            *mut std::ffi::c_void,
            *const std::ffi::c_void,
            u32,
            i32,
            *mut i64,
            *mut std::ffi::c_void,
        ) -> i32;
        let file = fs::File::options()
            .read(true)
            .write(true)
            .open(path)
            .unwrap();
        let identity = [2_u8];
        // SAFETY: as above.
        let result = unsafe {
            let convert: Convert = std::mem::transmute(self.function(c"CfConvertToPlaceholder"));
            convert(
                file.as_raw_handle(),
                identity.as_ptr().cast(),
                1,
                CF_CONVERT_FLAG_MARK_IN_SYNC,
                null_mut(),
                null_mut(),
            )
        };
        assert!(result >= 0, "CfConvertToPlaceholder: {result:08X}");
    }
}

impl Drop for CloudFolder {
    fn drop(&mut self) {
        type Unregister = unsafe extern "system" fn(*const u16) -> i32;
        // SAFETY: as above.
        unsafe {
            let unregister: Unregister =
                std::mem::transmute(self.function(c"CfUnregisterSyncRoot"));
            unregister(self.folder.as_ptr());
        }
    }
}

#[test]
fn a_folder_that_a_cloud_drive_keeps() {
    let world = World::new();
    let Some(cloud) = CloudFolder::new(world.root()) else {
        skipped("no cloud folders here");
        return;
    };
    let kept = world.write("k.jpg", "one");
    let here = world.write("here.jpg", "one");
    cloud.in_step(&here);
    cloud.away("away.jpg", 3);
    let away = world.path("away.jpg");
    let is_away = || attributes(&away) & FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS != 0;
    assert!(is_away(), "{:X}", attributes(&away));

    // One that is only in the cloud stays there, whichever way it would go.
    let outside = tempfile::tempdir().unwrap();
    let hooks: [fn(&str) -> io::Result<()>; 2] = [|_| Ok(()), apart];
    for hook in hooks {
        for place in [in_scanned(), folder(&outside.path().join("trash"))] {
            let moves = [ask_unread(&away, &kept)];
            let (_, report) = fault::with(hook, || world.run(&place, &moves));
            assert!(
                matches!(&report.failed[..], [(_, Trouble::Other(why))] if why.contains("only in the cloud")),
                "{report:?}"
            );
            assert!(is_away(), "it was downloaded");
        }
    }
    // It can still be the copy that stays, and is not read for that either.
    let twin = world.write("twin.jpg", "two");
    let (batch, report) = world.run(&in_scanned(), &[ask(&twin, &away)]);
    assert_eq!(report.failed, []);
    assert!(is_away(), "it was downloaded");
    world
        .journal()
        .restore(&batch.id, &trashed(&batch))
        .unwrap();

    // One that is here too goes like any other, and comes back.
    for hook in hooks {
        for place in [in_scanned(), folder(&outside.path().join("trash"))] {
            let (batch, report) = fault::with(hook, || world.run(&place, &[ask(&here, &kept)]));
            eprintln!("a file in step with the cloud: {report:?}");
            assert_eq!(report.done.len() + report.failed.len(), 1);
            assert_eq!(here.exists(), report.done.is_empty());
            for entry in &batch.entries {
                assert_eq!(fs::read_to_string(&entry.trashed).unwrap(), "one");
            }
            let back = fault::with(hook, || {
                world.journal().restore(&batch.id, &trashed(&batch))
            });
            if !report.done.is_empty() {
                assert_eq!(back.unwrap().failed, []);
            }
            assert_eq!(fs::read_to_string(&here).unwrap(), "one");
        }
    }
}
