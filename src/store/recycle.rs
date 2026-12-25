//! Sending files to the system's own trash.
//!
//! This is the one thing dupe asks for that could end in a file being
//! deleted. On Windows, what goes to the Recycle Bin from a drive without one
//! (a network share, a USB stick), or is too large for it, is deleted for
//! good, and nsh's `move_to_trash` asks Windows not to mention it. So on
//! Windows this uses the shell's own operation with its warning on, and does
//! not hand it a file that it would delete without having a bin to ask about.

use std::path::PathBuf;

use nsh_core::prelude::*;

/// What became of the files.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Sent {
    /// No longer in dupe's trash folder.
    pub gone: Vec<PathBuf>,
    /// Still there, and why.
    pub stayed: Vec<(PathBuf, SharedString)>,
}

/// Sends `files` to the Recycle Bin. Windows shows its own progress and asks
/// its own questions over the app's window; `on_done` hears of the whole at the end.
#[cfg(windows)]
pub async fn send(files: Vec<PathBuf>, on_done: impl Fn(usize)) -> Sent {
    let total = files.len();
    // The window the user just answered in: Windows' questions belong to it.
    let owner = shell::window_in_front();
    let asked = files.clone();
    let sent = blocking(move || shell::send(asked, owner)).await;
    on_done(total);
    sent.unwrap_or_else(|error| {
        log::error!("the Recycle Bin: {error}");
        let left = files.into_iter().filter(|file| shell::is_there(file));
        Sent {
            stayed: left.map(|file| (file, shell::NOT_SENT.into())).collect(),
            ..Sent::default()
        }
    })
}

/// Sends `files` to the system's trash, one by one: elsewhere the system
/// answers an error rather than deleting.
#[cfg(not(windows))]
pub async fn send(files: Vec<PathBuf>, on_done: impl Fn(usize)) -> Sent {
    let mut sent = Sent::default();
    for (done, file) in files.into_iter().enumerate() {
        match move_to_trash(file.clone()).await {
            Ok(_) => sent.gone.push(file),
            Err(error) => {
                log::error!("{}: {error}", file.display());
                let why = "The system would not take it. It may be on a drive without a trash.";
                sent.stayed.push((file, why.into()));
            }
        }
        on_done(done + 1);
    }
    sent
}

#[cfg(windows)]
mod shell {
    use std::{
        collections::HashMap,
        os::windows::ffi::OsStrExt,
        path::{Component, Path, PathBuf, Prefix},
        ptr::{null, null_mut},
    };

    use dupe_core::trash::check_name;
    use nsh_core::prelude::SharedString;
    use windows_sys::{
        Win32::{
            Foundation::{HWND, MAX_PATH},
            Storage::FileSystem::{
                GetDriveTypeW, GetVolumeNameForVolumeMountPointW, GetVolumePathNameW,
            },
            System::{
                Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize},
                Registry::{
                    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RegGetValueW,
                },
                Threading::GetCurrentProcessId,
                WindowsProgramming::DRIVE_FIXED,
            },
            UI::{
                Shell::{
                    FO_DELETE, FOF_ALLOWUNDO, FOF_NO_CONNECTED_ELEMENTS, FOF_NOCONFIRMATION,
                    FOF_WANTNUKEWARNING, SHFILEOPSTRUCTW, SHFileOperationW,
                },
                WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId},
            },
        },
        w,
    };

    use super::Sent;

    pub const NOT_SENT: &str = "Windows did not send it to the Recycle Bin.";
    const NO_BIN: &str = "This drive has no Recycle Bin, so Windows would delete it for good. Delete it there yourself if you are sure.";
    const BIN_OFF: &str = "The Recycle Bin is turned off for this drive, so Windows would delete it for good. Delete it there yourself if you are sure.";
    const PATH: &str =
        "The Recycle Bin can’t take a path this long. Put the file back, or delete it there yourself.";
    const NAME: &str = "The Recycle Bin can’t take a file with this name. Put the file back, or delete it there yourself.";

    /// The app's window, when it is the one in front. A number, to go to another thread.
    pub fn window_in_front() -> isize {
        // SAFETY: neither call has conditions; a window that is gone is none of ours.
        unsafe {
            let window = GetForegroundWindow();
            let mut process = 0;
            GetWindowThreadProcessId(window, &mut process);
            if process == GetCurrentProcessId() {
                window as isize
            } else {
                0
            }
        }
    }

    pub fn is_there(file: &Path) -> bool {
        // Only a clear answer counts as gone.
        !matches!(std::fs::symlink_metadata(file), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
    }

    pub fn send(files: Vec<PathBuf>, owner: isize) -> Sent {
        let mut sent = Sent::default();
        let mut bins = HashMap::new();
        let mut asked = Vec::new();
        let mut list = Vec::new();
        for file in files {
            if !is_there(&file) {
                sent.gone.push(file);
                continue;
            }
            match shell_path(&file) {
                Ok(path) => {
                    let why = *(bins.entry(volume(&path))).or_insert_with_key(|v| no_bin(v));
                    match why {
                        Some(why) => sent.stayed.push((file, why.into())),
                        None => {
                            list.extend(path);
                            asked.push(file);
                        }
                    }
                }
                Err(why) => sent.stayed.push((file, why.into())),
            }
        }
        if !asked.is_empty() {
            // The shell wants a thread of its own kind, and this one is borrowed.
            let done = std::thread::spawn(move || recycle(list, owner)).join();
            match done {
                Ok(0) => {}
                Ok(code) => log::warn!("the Recycle Bin: Windows answered {code:#x}"),
                Err(_) => log::error!("the Recycle Bin: its thread ended early"),
            }
        }
        for file in asked {
            if is_there(&file) {
                sent.stayed.push((file, SharedString::from(NOT_SENT)));
            } else {
                sent.gone.push(file);
            }
        }
        sent
    }

    /// Hands `list` (paths that each end in a zero) to the shell in one go, so
    /// that one answer to its question can count for all.
    fn recycle(mut list: Vec<u16>, owner: isize) -> i32 {
        list.push(0);
        let mut operation = SHFILEOPSTRUCTW {
            hwnd: owner as HWND,
            wFunc: FO_DELETE,
            pFrom: list.as_ptr(),
            // No question for what the bin takes, and always one before
            // anything would be deleted instead. Errors and progress show too.
            fFlags: (FOF_ALLOWUNDO
                | FOF_NOCONFIRMATION
                | FOF_WANTNUKEWARNING
                | FOF_NO_CONNECTED_ELEMENTS) as u16,
            ..Default::default()
        };
        // SAFETY: the thread is new and leaves the apartment it enters. The
        // list ends in two zeros and outlives the call, as does the struct.
        unsafe {
            let entered = CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32) >= 0;
            let answer = SHFileOperationW(&mut operation);
            if entered {
                CoUninitialize();
            }
            answer
        }
    }

    /// `file` as the shell takes it, with a zero at its end; or why it must not
    /// get it. The shell drops dots and spaces at the end of a name, and would
    /// take another file.
    fn shell_path(file: &Path) -> Result<Vec<u16>, &'static str> {
        let mut parts = file.components();
        let start = match parts.next() {
            Some(Component::Prefix(prefix)) => match prefix.kind() {
                Prefix::Disk(drive) | Prefix::VerbatimDisk(drive) => {
                    format!("{}:", drive as char).encode_utf16().collect()
                }
                Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share) => {
                    let mut start: Vec<u16> = r"\\".encode_utf16().collect();
                    start.extend(server.encode_wide());
                    start.push(u16::from(b'\\'));
                    start.extend(share.encode_wide());
                    start
                }
                _ => return Err(NAME),
            },
            _ => return Err(NAME),
        };
        let mut path: Vec<u16> = start;
        for part in parts {
            match part {
                Component::RootDir => {}
                Component::Normal(name) => {
                    let known = name.to_str().is_some_and(|name| check_name(name).is_ok());
                    if !known {
                        return Err(NAME);
                    }
                    path.push(u16::from(b'\\'));
                    path.extend(name.encode_wide());
                }
                _ => return Err(NAME),
            }
        }
        path.push(0);
        if path.len() > MAX_PATH as usize {
            return Err(PATH);
        }
        Ok(path)
    }

    /// The drive, share or mounted folder `path` is on, with a zero at its end.
    fn volume(path: &[u16]) -> Option<Vec<u16>> {
        let mut volume = vec![0_u16; path.len() + 2];
        // SAFETY: `path` ends in a zero, and the length is that of `volume`.
        let found = unsafe {
            GetVolumePathNameW(path.as_ptr(), volume.as_mut_ptr(), volume.len() as u32) != 0
        };
        found.then_some(volume)
    }

    /// Why files on `volume` would not land in a Recycle Bin, if so.
    fn no_bin(volume: &Option<Vec<u16>>) -> Option<&'static str> {
        let Some(volume) = volume else {
            return Some(NO_BIN);
        };
        // SAFETY: `volume` ends in a zero.
        if unsafe { GetDriveTypeW(volume.as_ptr()) } != DRIVE_FIXED {
            return Some(NO_BIN);
        }
        let policy = w!(r"Software\Microsoft\Windows\CurrentVersion\Policies\Explorer");
        let off = [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE]
            .iter()
            .any(|root| is_set(*root, policy, w!("NoRecycleFiles")));
        (off || is_turned_off(volume)).then_some(BIN_OFF)
    }

    /// "Don't move files to the Recycle Bin", in the bin's properties.
    fn is_turned_off(volume: &[u16]) -> bool {
        // `\\?\Volume{…}\`
        let mut name = [0_u16; 50];
        // SAFETY: `volume` ends in a zero, and the length is that of `name`.
        let named = unsafe {
            GetVolumeNameForVolumeMountPointW(volume.as_ptr(), name.as_mut_ptr(), 50) != 0
        };
        let id = |c: u16| c == u16::from(b'{');
        let Some(from) = name.iter().position(|c| id(*c)).filter(|_| named) else {
            return false;
        };
        let to = name.iter().position(|c| *c == u16::from(b'}'));
        let Some(id) = to.and_then(|to| name.get(from..=to)) else {
            return false;
        };
        let mut key: Vec<u16> =
            r"Software\Microsoft\Windows\CurrentVersion\Explorer\BitBucket\Volume\"
                .encode_utf16()
                .collect();
        key.extend(id);
        key.push(0);
        is_set(HKEY_CURRENT_USER, key.as_ptr(), w!("NukeOnDelete"))
    }

    /// Whether a number in the registry is there and not 0. The strings end in a zero.
    fn is_set(root: HKEY, key: *const u16, value: *const u16) -> bool {
        let mut number = 0_u32;
        let mut size = size_of::<u32>() as u32;
        // SAFETY: the strings end in a zero, and `size` is that of `number`.
        let read = unsafe {
            RegGetValueW(
                root,
                key,
                value,
                RRF_RT_REG_DWORD,
                null_mut(),
                (&raw mut number).cast(),
                &mut size,
            )
        };
        read == 0 && number != 0
    }

    #[cfg(test)]
    mod tests {
        use windows_sys::Win32::UI::Shell::{SHQUERYRBINFO, SHQueryRecycleBinW};

        use super::*;

        fn text(path: &[u16]) -> String {
            assert_eq!(path.last(), Some(&0));
            String::from_utf16(&path[..path.len() - 1]).unwrap()
        }

        #[test]
        fn the_shell_gets_plain_paths() {
            for (path, plain) in [
                (r"C:\a\b.jpg", r"C:\a\b.jpg"),
                (r"\\?\C:\a\b.jpg", r"C:\a\b.jpg"),
                (r"\\nas\photos\b.jpg", r"\\nas\photos\b.jpg"),
                (r"\\?\UNC\nas\photos\b.jpg", r"\\nas\photos\b.jpg"),
            ] {
                assert_eq!(text(&shell_path(Path::new(path)).unwrap()), plain);
            }
        }

        #[test]
        fn it_never_gets_a_name_it_would_read_as_another() {
            for path in [
                r"\\?\C:\a\b.jpg.",
                r"\\?\C:\a\b.jpg ",
                r"\\?\C:\a.\b.jpg",
                r"\\?\C:\a\NUL.jpg",
                r"C:\a\..\b.jpg",
                r"a\b.jpg",
                r"\a\b.jpg",
            ] {
                assert_eq!(shell_path(Path::new(path)), Err(NAME), "{path}");
            }
            let long = format!(r"C:\{}\b.jpg", "a".repeat(252));
            assert_eq!(shell_path(Path::new(&long)), Err(PATH));
        }

        /// How many files the Recycle Bin holds.
        fn in_the_bin() -> i64 {
            let mut info = SHQUERYRBINFO {
                cbSize: size_of::<SHQUERYRBINFO>() as u32,
                ..Default::default()
            };
            // SAFETY: the struct says its size, and no path means every drive.
            assert_eq!(unsafe { SHQueryRecycleBinW(null(), &mut info) }, 0);
            info.i64NumItems
        }

        #[test]
        fn files_land_in_the_bin_and_the_ones_beside_them_stay() {
            let dir = std::env::temp_dir().join(format!("dupe-recycle-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let files = ["a (1).jpg", "ä – b.jpg", "gone.jpg", "stays.jpg"].map(|n| dir.join(n));
            for file in &files {
                std::fs::write(file, "a picture").unwrap();
            }
            std::fs::remove_file(&files[2]).unwrap();
            let before = in_the_bin();
            let sent = send(files[..3].to_vec(), 0);
            assert_eq!(sent.stayed, []);
            assert_eq!(sent.gone.len(), 3);
            assert_eq!(in_the_bin() - before, 2);
            assert!(!is_there(&files[0]) && !is_there(&files[1]));
            assert!(is_there(&files[3]));
            std::fs::remove_dir_all(&dir).unwrap();
        }

        #[test]
        fn a_drive_that_is_not_there_has_no_bin() {
            let share: Vec<u16> = "\\\\nas\\photos\\\0".encode_utf16().collect();
            assert_eq!(no_bin(&Some(share)), Some(NO_BIN));
            assert_eq!(no_bin(&None), Some(NO_BIN));
        }
    }
}
