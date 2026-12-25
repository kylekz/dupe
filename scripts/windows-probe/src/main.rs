//! Asks the system how files behave in the cases dupe depends on, and compares
//! each answer with what Windows does. Under Wine, a line marked `differs` is a
//! behaviour no test there can vouch for.
//!
//! `windows-probe [--other <folder on another drive>]`. Exits with 1 when any
//! answer differs.

#[cfg(not(windows))]
fn main() {
    eprintln!("This program only means something on Windows or under Wine.");
    std::process::exit(2);
}

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    probe::run()
}

#[cfg(windows)]
mod probe {
    use std::ffi::{OsStr, OsString, c_void};
    use std::fs::{self, File, OpenOptions};
    use std::io::{self, Read, Write};
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::os::windows::fs::{FileTimesExt, MetadataExt, OpenOptionsExt};
    use std::os::windows::io::AsRawHandle;
    use std::os::windows::process::CommandExt;
    use std::path::{Path, PathBuf};
    use std::process::{Command, ExitCode};
    use std::time::{Duration, SystemTime};

    const HIDDEN: u32 = 0x2;
    const SYSTEM: u32 = 0x4;
    const OFFLINE: u32 = 0x1000;
    const RECALL_ON_DATA_ACCESS: u32 = 0x40_0000;
    const SHARE_READ_WRITE: u32 = 0x1 | 0x2;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    type Handle = *mut c_void;

    #[repr(C)]
    #[derive(Default)]
    struct FileInformation {
        attributes: u32,
        times: [u32; 6],
        volume: u32,
        size: [u32; 2],
        links: u32,
        index: [u32; 2],
    }

    #[repr(C)]
    #[derive(Default)]
    struct Overlapped {
        internal: [usize; 2],
        offset: [u32; 2],
        event: usize,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MoveFileExW(from: *const u16, to: *const u16, flags: u32) -> i32;
        fn SetFileAttributesW(path: *const u16, attributes: u32) -> i32;
        fn CreateFileW(
            path: *const u16,
            access: u32,
            share: u32,
            security: *const c_void,
            disposition: u32,
            flags: u32,
            template: Handle,
        ) -> Handle;
        fn CloseHandle(handle: Handle) -> i32;
        fn GetFileInformationByHandle(file: Handle, out: *mut FileInformation) -> i32;
        fn LockFileEx(
            file: Handle,
            flags: u32,
            reserved: u32,
            low: u32,
            high: u32,
            overlapped: *mut Overlapped,
        ) -> i32;
    }

    fn wide(text: &OsStr) -> Vec<u16> {
        text.encode_wide().chain([0]).collect()
    }

    fn check(result: i32) -> io::Result<()> {
        if result == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    fn outcome<T>(result: io::Result<T>) -> String {
        match result {
            Ok(_) => "ok".into(),
            Err(err) => match err.raw_os_error() {
                Some(code) => format!("error {code}"),
                None => format!("{:?}", err.kind()),
            },
        }
    }

    /// A move that refuses to replace.
    fn move_without_replacing(from: &Path, to: &Path) -> io::Result<()> {
        // SAFETY: both strings end in a zero and outlive the call.
        check(unsafe {
            MoveFileExW(
                wide(from.as_os_str()).as_ptr(),
                wide(to.as_os_str()).as_ptr(),
                0,
            )
        })
    }

    fn set_attributes(path: &Path, attributes: u32) -> io::Result<()> {
        // SAFETY: the string ends in a zero and outlives the call.
        check(unsafe { SetFileAttributesW(wide(path.as_os_str()).as_ptr(), attributes) })
    }

    fn attributes(path: &Path) -> io::Result<String> {
        Ok(format!(
            "{:#x}",
            fs::symlink_metadata(path)?.file_attributes()
        ))
    }

    fn information(path: &Path) -> io::Result<FileInformation> {
        let file = File::open(path)?;
        let mut out = FileInformation::default();
        // SAFETY: a live handle, and an out pointer to a struct of the layout the call fills.
        check(unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut out) })?;
        Ok(out)
    }

    fn put(folder: &Path, name: impl AsRef<Path>) -> io::Result<PathBuf> {
        let path = folder.join(name);
        fs::write(&path, b"some bytes")?;
        Ok(path)
    }

    fn names(folder: &Path) -> io::Result<Vec<OsString>> {
        let mut names = Vec::new();
        for entry in fs::read_dir(folder)? {
            names.push(entry?.file_name());
        }
        names.sort();
        Ok(names)
    }

    fn listing(folder: &Path) -> io::Result<String> {
        let names = names(folder)?;
        let names: Vec<_> = names.iter().map(|n| n.to_string_lossy()).collect();
        Ok(names.join(" | "))
    }

    fn held(path: &Path, share: u32) -> io::Result<File> {
        OpenOptions::new().read(true).share_mode(share).open(path)
    }

    type Answer = io::Result<String>;

    struct Probe {
        name: &'static str,
        /// What Windows answers; `None` where it depends on the machine.
        windows: Option<&'static str>,
        ask: fn(&Path) -> Answer,
    }

    const PROBES: &[Probe] = &[
        Probe {
            name: "std::fs::rename onto an existing file",
            windows: Some("replaced it"),
            ask: |dir| {
                let a = put(dir, "a.jpg")?;
                fs::write(dir.join("b.jpg"), b"other")?;
                fs::rename(a, dir.join("b.jpg"))?;
                Ok(match fs::read(dir.join("b.jpg"))?.as_slice() {
                    b"other" => "left it".into(),
                    _ => "replaced it".into(),
                })
            },
        },
        Probe {
            name: "MoveFileExW without the replace flag onto an existing file",
            windows: Some("error 183"),
            ask: |dir| {
                let (a, b) = (put(dir, "a.jpg")?, put(dir, "b.jpg")?);
                Ok(outcome(move_without_replacing(&a, &b)))
            },
        },
        Probe {
            name: "the same, onto a name that differs only in case",
            windows: Some("error 183"),
            ask: |dir| {
                let (a, _) = (put(dir, "a.jpg")?, put(dir, "B.JPG")?);
                Ok(outcome(move_without_replacing(&a, &dir.join("b.jpg"))))
            },
        },
        Probe {
            name: "rename a file another handle shares fully (Rust's default)",
            windows: Some("ok"),
            ask: |dir| {
                let a = put(dir, "a.jpg")?;
                let _open = File::open(&a)?;
                Ok(outcome(fs::rename(&a, dir.join("b.jpg"))))
            },
        },
        Probe {
            name: "rename a file open without delete sharing (most programs)",
            windows: Some("error 32"),
            ask: |dir| {
                let a = put(dir, "a.jpg")?;
                let _open = held(&a, SHARE_READ_WRITE)?;
                Ok(outcome(fs::rename(&a, dir.join("b.jpg"))))
            },
        },
        Probe {
            name: "the same with MoveFileExW",
            windows: Some("error 32"),
            ask: |dir| {
                let a = put(dir, "a.jpg")?;
                let _open = held(&a, SHARE_READ_WRITE)?;
                Ok(outcome(move_without_replacing(&a, &dir.join("b.jpg"))))
            },
        },
        Probe {
            name: "delete a file open without delete sharing",
            windows: Some("error 32"),
            ask: |dir| {
                let a = put(dir, "a.jpg")?;
                let _open = held(&a, SHARE_READ_WRITE)?;
                Ok(outcome(fs::remove_file(&a)))
            },
        },
        Probe {
            name: "open a file another handle does not share at all",
            windows: Some("error 32"),
            ask: |dir| {
                let a = put(dir, "a.jpg")?;
                let _open = held(&a, 0)?;
                Ok(outcome(File::open(&a)))
            },
        },
        Probe {
            name: "metadata of a file another handle does not share at all",
            windows: Some("ok"),
            ask: |dir| {
                let a = put(dir, "a.jpg")?;
                let _open = held(&a, 0)?;
                Ok(outcome(fs::metadata(&a)))
            },
        },
        Probe {
            name: "read bytes another handle has locked",
            windows: Some("error 33"),
            ask: |dir| {
                let a = put(dir, "a.jpg")?;
                let owner = File::open(&a)?;
                let mut overlapped = Overlapped::default();
                const EXCLUSIVE: u32 = 0x2;
                // SAFETY: a live handle and an OVERLAPPED that outlives this synchronous call.
                check(unsafe {
                    LockFileEx(
                        owner.as_raw_handle(),
                        EXCLUSIVE,
                        0,
                        u32::MAX,
                        0,
                        &mut overlapped,
                    )
                })?;
                Ok(outcome(File::open(&a)?.read(&mut [0; 4])))
            },
        },
        Probe {
            name: "rename a folder with an open file in it",
            windows: Some("error 5"),
            ask: |dir| {
                fs::create_dir(dir.join("in"))?;
                let _open = File::open(put(&dir.join("in"), "a.jpg")?)?;
                Ok(outcome(fs::rename(dir.join("in"), dir.join("out"))))
            },
        },
        Probe {
            name: "Photo.JPG found as photo.jpg",
            windows: Some("true"),
            ask: |dir| {
                put(dir, "Photo.JPG")?;
                Ok(dir.join("photo.jpg").try_exists()?.to_string())
            },
        },
        Probe {
            name: "ÉTÉ.jpg found as été.jpg",
            windows: Some("true"),
            ask: |dir| {
                put(dir, "ÉTÉ.jpg")?;
                Ok(dir.join("été.jpg").try_exists()?.to_string())
            },
        },
        Probe {
            name: "create_new photo.jpg beside Photo.JPG",
            windows: Some("error 80"),
            ask: |dir| {
                put(dir, "Photo.JPG")?;
                let new = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(dir.join("photo.jpg"));
                Ok(outcome(new))
            },
        },
        Probe {
            name: "rename a.jpg to A.JPG, then list",
            windows: Some("A.JPG"),
            ask: |dir| {
                fs::rename(put(dir, "a.jpg")?, dir.join("A.JPG"))?;
                listing(dir)
            },
        },
        Probe {
            name: "canonicalize photo.jpg gives the name on disk",
            windows: Some(r"Photo.JPG, starts with \\?\"),
            ask: |dir| {
                put(dir, "Photo.JPG")?;
                let full = fs::canonicalize(dir.join("photo.jpg"))?;
                let name = full
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
                let verbatim = full.as_os_str().to_string_lossy().starts_with(r"\\?\");
                Ok(format!(
                    "{name}, {} \\\\?\\",
                    if verbatim { "starts with" } else { "no" }
                ))
            },
        },
        Probe {
            name: "write 'a.jpg.' (trailing dot), then list",
            windows: Some("a.jpg"),
            ask: |dir| {
                put(dir, "a.jpg.")?;
                listing(dir)
            },
        },
        Probe {
            name: "write 'a.jpg:note' (a second stream), then list",
            windows: Some("a.jpg"),
            ask: |dir| {
                put(dir, "a.jpg")?;
                put(dir, "a.jpg:note")?;
                listing(dir)
            },
        },
        Probe {
            name: "write 'a?.jpg'",
            windows: Some("error 123"),
            ask: |dir| Ok(outcome(put(dir, "a?.jpg"))),
        },
        Probe {
            name: "a name with a lone surrogate (not valid Unicode)",
            windows: Some("kept"),
            ask: |dir| {
                let name = OsString::from_wide(&[0x61, 0xD800, 0x62]);
                put(dir, &name)?;
                let kept = names(dir)? == [name];
                Ok(if kept { "kept" } else { "changed" }.into())
            },
        },
        Probe {
            name: "an emoji in a name",
            windows: Some("kept"),
            ask: |dir| {
                put(dir, "🏖.jpg")?;
                let kept = names(dir)? == ["🏖.jpg"];
                Ok(if kept { "kept" } else { "changed" }.into())
            },
        },
        Probe {
            name: "std: write, rename and read under a path over 260 characters",
            windows: Some("ok"),
            ask: |dir| {
                let deep = deep(dir);
                fs::create_dir_all(&deep)?;
                let a = put(&deep, "a.jpg")?;
                fs::rename(&a, deep.join("b.jpg"))?;
                Ok(outcome(fs::read(deep.join("b.jpg"))))
            },
        },
        Probe {
            name: r"CreateFileW on that path without \\?\",
            windows: Some("error 3"),
            ask: |dir| {
                let deep = deep(dir);
                fs::create_dir_all(&deep)?;
                let a = wide(put(&deep, "a.jpg")?.as_os_str());
                const READ: u32 = 0x8000_0000;
                const OPEN_EXISTING: u32 = 3;
                // SAFETY: the string ends in a zero; the other pointers may be null.
                let handle = unsafe {
                    CreateFileW(
                        a.as_ptr(),
                        READ,
                        7,
                        std::ptr::null(),
                        OPEN_EXISTING,
                        0,
                        std::ptr::null_mut(),
                    )
                };
                if handle as isize == -1 {
                    return Ok(outcome::<()>(Err(io::Error::last_os_error())));
                }
                // SAFETY: the handle was opened above and is closed once.
                unsafe { CloseHandle(handle) };
                Ok("ok".into())
            },
        },
        Probe {
            name: "attributes of a new file",
            windows: Some("0x20"),
            ask: |dir| attributes(&put(dir, "a.jpg")?),
        },
        Probe {
            name: "attributes of a new file whose name starts with a dot",
            windows: Some("0x20"),
            ask: |dir| attributes(&put(dir, ".a.jpg")?),
        },
        Probe {
            name: "set hidden and system, then read them back",
            windows: Some("0x6"),
            ask: |dir| {
                let a = put(dir, "a.jpg")?;
                set_attributes(&a, HIDDEN | SYSTEM)?;
                attributes(&a)
            },
        },
        Probe {
            name: "set offline, then read it back",
            windows: Some("0x1000"),
            ask: |dir| {
                let a = put(dir, "a.jpg")?;
                set_attributes(&a, OFFLINE)?;
                attributes(&a)
            },
        },
        Probe {
            name: "set recall-on-data-access as an ordinary program",
            windows: None,
            ask: |dir| {
                let a = put(dir, "a.jpg")?;
                set_attributes(&a, RECALL_ON_DATA_ACCESS)?;
                attributes(&a)
            },
        },
        Probe {
            name: "rename a read-only file",
            windows: Some("ok"),
            ask: |dir| {
                let a = put(dir, "a.jpg")?;
                set_attributes(&a, 0x1)?;
                let renamed = outcome(fs::rename(&a, dir.join("b.jpg")));
                let _ = set_attributes(&dir.join("b.jpg"), 0x80);
                Ok(renamed)
            },
        },
        Probe {
            name: "std::fs::remove_file on a read-only file",
            windows: None,
            ask: |dir| {
                let a = put(dir, "a.jpg")?;
                set_attributes(&a, 0x1)?;
                let removed = outcome(fs::remove_file(&a));
                let _ = set_attributes(&a, 0x80);
                Ok(removed)
            },
        },
        Probe {
            name: "std::fs::copy keeps the modified time and hidden",
            windows: Some("time kept, 0x22"),
            ask: |dir| {
                let a = put(dir, "a.jpg")?;
                let old = SystemTime::now() - Duration::from_secs(400 * 86_400);
                File::options().write(true).open(&a)?.set_modified(old)?;
                set_attributes(&a, HIDDEN | 0x20)?;
                let b = dir.join("b.jpg");
                fs::copy(&a, &b)?;
                let same = fs::metadata(&a)?.modified()? == fs::metadata(&b)?.modified()?;
                Ok(format!(
                    "time {}, {}",
                    if same { "kept" } else { "changed" },
                    attributes(&b)?
                ))
            },
        },
        Probe {
            name: "set the created time, then read it back",
            windows: Some("kept"),
            ask: |dir| {
                let a = put(dir, "a.jpg")?;
                let old = SystemTime::UNIX_EPOCH + Duration::from_secs(1_500_000_000);
                let times = fs::FileTimes::new().set_created(old);
                File::options().write(true).open(&a)?.set_times(times)?;
                let kept = fs::metadata(&a)?.created()? == old;
                Ok(if kept { "kept" } else { "changed" }.into())
            },
        },
        Probe {
            name: "two hard links share a file index",
            windows: Some("same index, 2 links"),
            ask: |dir| {
                let a = put(dir, "a.jpg")?;
                fs::hard_link(&a, dir.join("b.jpg"))?;
                let (a, b) = (information(&a)?, information(&dir.join("b.jpg"))?);
                let same = a.index == b.index && a.volume == b.volume;
                Ok(format!(
                    "{} index, {} links",
                    if same { "same" } else { "different" },
                    a.links
                ))
            },
        },
        Probe {
            name: "mklink /J makes a reparse point std calls a link",
            windows: Some("0x410, link true"),
            ask: |dir| {
                fs::create_dir(dir.join("real"))?;
                let made = Command::new("cmd")
                    .args(["/c", "mklink", "/J", "junction", "real"])
                    .current_dir(dir)
                    .output()?;
                let junction = dir.join("junction");
                match fs::symlink_metadata(&junction) {
                    Ok(meta) => Ok(format!(
                        "{}, link {}",
                        attributes(&junction)?,
                        meta.is_symlink()
                    )),
                    Err(_) => {
                        let said = [made.stdout, made.stderr].concat();
                        Ok(format!(
                            "no junction: {}",
                            String::from_utf8_lossy(&said).trim()
                        ))
                    }
                }
            },
        },
        Probe {
            name: "std::os::windows::fs::symlink_file (needs a privilege)",
            windows: None,
            ask: |dir| {
                let a = put(dir, "a.jpg")?;
                let link = dir.join("link.jpg");
                std::os::windows::fs::symlink_file(a, &link)?;
                let meta = fs::symlink_metadata(&link)?;
                Ok(format!(
                    "{}, link {}",
                    attributes(&link)?,
                    meta.is_symlink()
                ))
            },
        },
        Probe {
            name: "a child process without a console window",
            windows: Some("exit 3, said hello"),
            ask: |_| {
                let child = Command::new("cmd")
                    .args(["/c", "echo hello& exit 3"])
                    .creation_flags(CREATE_NO_WINDOW)
                    .output()?;
                let code = child.status.code().unwrap_or(-1);
                Ok(format!(
                    "exit {code}, said {}",
                    String::from_utf8_lossy(&child.stdout).trim()
                ))
            },
        },
    ];

    /// A folder whose whole path is over 260 characters.
    fn deep(dir: &Path) -> PathBuf {
        let part = "a folder with a rather long name in it, as people make them";
        (0..5).fold(dir.to_owned(), |path, _| path.join(part))
    }

    struct Tally {
        differ: u32,
    }

    impl Tally {
        fn show(&mut self, name: &str, windows: Option<&str>, answer: Answer) {
            let answer = answer.unwrap_or_else(|err| format!("stopped: {err}"));
            let (mark, note) = match windows {
                Some(expected) if expected == answer => ("same   ", String::new()),
                Some(expected) => {
                    self.differ += 1;
                    ("differs", format!("   (Windows: {expected})"))
                }
                None => ("-      ", "   (Windows: depends)".to_owned()),
            };
            let _ = writeln!(io::stdout(), "{mark}  {name}: {answer}{note}");
        }
    }

    pub fn run() -> ExitCode {
        let mut other = None;
        let mut arguments = std::env::args_os().skip(1);
        while let Some(argument) = arguments.next() {
            if argument == "--other" {
                other = arguments.next().map(PathBuf::from);
            }
        }

        let root = std::env::temp_dir().join(format!("windows-probe-{}", std::process::id()));
        println!("In {}\n", root.display());
        let mut tally = Tally { differ: 0 };
        for (index, probe) in PROBES.iter().enumerate() {
            let dir = root.join(index.to_string());
            let answer = fs::create_dir_all(&dir).and_then(|()| (probe.ask)(&dir));
            tally.show(probe.name, probe.windows, answer);
        }
        if let Some(other) = other {
            let answer = (|| {
                fs::create_dir_all(&root)?;
                let a = put(&root, "across.jpg")?;
                let to = other.join(format!("windows-probe-{}.jpg", std::process::id()));
                let moved = outcome(fs::rename(&a, &to));
                let _ = fs::remove_file(&to);
                Ok(moved)
            })();
            let name = format!("rename to another drive ({})", other.display());
            tally.show(&name, Some("error 17"), answer);
        }
        if let Err(err) = fs::remove_dir_all(&root) {
            println!("\nCould not clear {}: {err}", root.display());
        }
        println!("\n{} differ from Windows.", tally.differ);
        if tally.differ == 0 {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        }
    }
}
