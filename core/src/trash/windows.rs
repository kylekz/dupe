//! What Windows does its own way.

use std::{
    ffi::OsString,
    fs::{File, FileTimes, Metadata, OpenOptions},
    io,
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::{FileTimesExt, MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Component, Path, PathBuf, Prefix},
    ptr::null_mut,
    time::SystemTime,
};

use windows_sys::{
    Wdk::System::SystemServices::RtlUpcaseUnicodeChar,
    Win32::{
        Foundation::{
            ERROR_ACCESS_DENIED, ERROR_DELETE_PENDING, ERROR_LOCK_VIOLATION,
            ERROR_SHARING_VIOLATION, ERROR_USER_MAPPED_FILE, GENERIC_READ, INVALID_HANDLE_VALUE,
        },
        Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, DELETE, FILE_ATTRIBUTE_ARCHIVE, FILE_ATTRIBUTE_HIDDEN,
            FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_NOT_CONTENT_INDEXED, FILE_ATTRIBUTE_OFFLINE,
            FILE_ATTRIBUTE_READONLY, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
            FILE_ATTRIBUTE_RECALL_ON_OPEN, FILE_ATTRIBUTE_SYSTEM, FILE_DISPOSITION_FLAG_DELETE,
            FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE, FILE_DISPOSITION_FLAG_POSIX_SEMANTICS,
            FILE_DISPOSITION_INFO, FILE_DISPOSITION_INFO_EX, FILE_FLAG_BACKUP_SEMANTICS,
            FILE_FLAG_NO_BUFFERING, FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_INFO,
            FILE_INFO_BY_HANDLE_CLASS, FILE_SHARE_READ, FILE_WRITE_ATTRIBUTES, FileDispositionInfo,
            FileDispositionInfoEx, FileIdInfo, FindClose, FindFirstStreamW, FindNextStreamW,
            FindStreamInfoStandard, GetDiskFreeSpaceExW, GetFileInformationByHandle,
            GetFileInformationByHandleEx, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
            MoveFileExW, SetFileAttributesW, SetFileInformationByHandle, WIN32_FIND_STREAM_DATA,
        },
    },
};

use super::disk::Patience;

/// `path` in the `\\?\` form, which has no length limit and is taken as it is
/// written: without it Windows reads `a.jpg.` as `a.jpg`, another file.
pub(super) fn real(path: &Path) -> PathBuf {
    let plain = path.is_absolute() && !path.components().any(|part| part == Component::ParentDir);
    let full = if plain {
        path.to_path_buf()
    } else {
        std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
    };
    let mut parts = full.components();
    let mut out = OsString::from(r"\\?\");
    match parts.next() {
        Some(Component::Prefix(prefix)) => match prefix.kind() {
            Prefix::Disk(drive) => out.push(format!("{}:", drive as char)),
            Prefix::UNC(server, share) => {
                out.push(r"UNC\");
                out.push(server);
                out.push(r"\");
                out.push(share);
            }
            _ => return full,
        },
        _ => return full,
    }
    let start = out.len();
    for part in parts {
        if let Component::Normal(name) = part {
            out.push(r"\");
            out.push(name);
        }
    }
    if out.len() == start {
        out.push(r"\");
    }
    out.into()
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

fn done(result: i32) -> io::Result<()> {
    if result == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// Renames, or fails with `AlreadyExists` when `to` is there and with
/// `CrossesDevices` when it is on another drive. `through` waits for the disk.
pub(super) fn rename_new(from: &Path, to: &Path, through: bool) -> io::Result<()> {
    let flags = if through { MOVEFILE_WRITE_THROUGH } else { 0 };
    let created = created(from);
    let (old, new) = (wide(from), wide(to));
    // SAFETY: both are NUL-terminated and outlive the call.
    done(unsafe { MoveFileExW(old.as_ptr(), new.as_ptr(), flags) })?;
    keep_created(created, to);
    Ok(())
}

fn created(path: &Path) -> Option<SystemTime> {
    std::fs::symlink_metadata(path).ok()?.created().ok()
}

/// A file that takes the name another one had until a moment ago also gets the
/// time that one was created: NTFS and FAT think a program is saving it anew.
fn keep_created(time: Option<SystemTime>, path: &Path) {
    let Some(time) = time else { return };
    if created(path) != Some(time) {
        let _ = OpenOptions::new()
            .access_mode(FILE_WRITE_ATTRIBUTES)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
            .and_then(|file| file.set_times(FileTimes::new().set_created(time)));
    }
}

/// Replaces `to`. Only for dupe's own records.
pub(super) fn replace(from: &Path, to: &Path) -> io::Result<()> {
    let (from, to) = (wide(from), wide(to));
    let flags = MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH;
    // SAFETY: both are NUL-terminated and outlive the call.
    done(unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), flags) })
}

/// Renames that must last are written through instead.
pub(super) fn sync_folder(_folder: &Path) -> io::Result<()> {
    Ok(())
}

/// [`open_source`] asks for the right to delete, so it finds out.
pub(super) fn can_remove(_path: &Path) -> io::Result<()> {
    Ok(())
}

/// Opens a file to copy it and then delete it. Nobody can write to it, rename
/// it or delete it until the handle closes, so what is deleted is what was copied.
pub(super) fn open_source(path: &Path) -> io::Result<File> {
    // Not with FILE_FLAG_OPEN_REPARSE_POINT: it goes past the driver that puts
    // a deduplicated file together, so what is read is not the photo, and
    // reading it a second time to compare gives the same.
    let source = OpenOptions::new()
        .access_mode(GENERIC_READ | DELETE)
        .share_mode(FILE_SHARE_READ)
        .open(path)?;
    // A link that took the file's place was followed, and a file that OneDrive
    // has emptied since would be downloaded.
    if !std::fs::symlink_metadata(path)?.is_file() || is_cloud_only(&source.metadata()?) {
        return Err(super::disk::changed());
    }
    Ok(source)
}

/// Opens a copy that was just written, to read what the drive holds and not what memory does.
/// Reads must be whole sectors into aligned memory.
pub(super) fn open_uncached(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_NO_BUFFERING)
        .open(path)
}

/// Deletes the open file, through the handle that kept everyone else out.
pub(super) fn remove_source(source: File, before: &Metadata, path: &Path) -> io::Result<()> {
    // This way the name is free at once, though an indexer may still read the
    // file, and read-only is no obstacle.
    let now = FILE_DISPOSITION_INFO_EX {
        Flags: FILE_DISPOSITION_FLAG_DELETE
            | FILE_DISPOSITION_FLAG_POSIX_SEMANTICS
            | FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE,
    };
    if set_information(&source, FileDispositionInfoEx, &now).is_ok() {
        return Ok(());
    }
    // FAT drives, many network drives and older versions of Windows only know this one.
    let attributes = before.file_attributes();
    let read_only = attributes & FILE_ATTRIBUTE_READONLY != 0;
    if read_only {
        set_attributes(path, attributes & !FILE_ATTRIBUTE_READONLY)?;
    }
    let last = FILE_DISPOSITION_INFO { DeleteFile: 1 };
    Patience::new()
        .retry(|| set_information(&source, FileDispositionInfo, &last))
        .map_err(|error| {
            if read_only {
                let _ = set_attributes(path, attributes);
            }
            // The handle has the right to delete, so what is left is a program
            // that has the file mapped. It shows a photo without holding it open.
            if is_denied_for_now(&error) {
                io::Error::from_raw_os_error(ERROR_USER_MAPPED_FILE as i32)
            } else {
                error
            }
        })
}

fn set_information<T>(file: &File, class: FILE_INFO_BY_HANDLE_CLASS, info: &T) -> io::Result<()> {
    // SAFETY: the handle is open, and `class` is the one that `T` is for.
    done(unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle() as _,
            class,
            (&raw const *info).cast(),
            size_of::<T>() as u32,
        )
    })
}

/// Windows does not delete a read-only file.
pub(super) fn make_removable(path: &Path) {
    if let Ok(meta) = std::fs::symlink_metadata(path)
        && meta.file_attributes() & FILE_ATTRIBUTE_READONLY != 0
    {
        let _ = set_attributes(path, meta.file_attributes() & !FILE_ATTRIBUTE_READONLY);
    }
}

fn set_attributes(path: &Path, attributes: u32) -> io::Result<()> {
    const SETTABLE: u32 = FILE_ATTRIBUTE_READONLY
        | FILE_ATTRIBUTE_HIDDEN
        | FILE_ATTRIBUTE_SYSTEM
        | FILE_ATTRIBUTE_ARCHIVE
        | FILE_ATTRIBUTE_NOT_CONTENT_INDEXED;
    let attributes = match attributes & SETTABLE {
        0 => FILE_ATTRIBUTE_NORMAL,
        some => some,
    };
    let path = wide(path);
    // SAFETY: NUL-terminated, and it outlives the call.
    done(unsafe { SetFileAttributesW(path.as_ptr(), attributes) })
}

pub(super) fn keep_attributes(from: &Metadata, to: &Path) {
    let _ = set_attributes(to, from.file_attributes());
}

/// Copies what a file holds beside its content: the comments that Windows XP
/// added to a picture this way, where it was downloaded from. As in Explorer,
/// they are lost on a drive that cannot keep them.
pub(super) fn copy_streams(from: &Path, to: &Path) {
    let mut found = WIN32_FIND_STREAM_DATA {
        StreamSize: 0,
        cStreamName: [0; 296],
    };
    let path = wide(from);
    // SAFETY: the path is NUL-terminated, and `found` is what this level fills.
    let search = unsafe {
        FindFirstStreamW(
            path.as_ptr(),
            FindStreamInfoStandard,
            (&raw mut found).cast(),
            0,
        )
    };
    if search == INVALID_HANDLE_VALUE {
        return;
    }
    loop {
        // `:name:$DATA`, and `::$DATA` for the content.
        let name = found.cStreamName.split(|unit| *unit == 0).next();
        let name = OsString::from_wide(name.unwrap_or_default());
        let text = name.to_string_lossy();
        // The second is a compressed file's content, which reading unpacks.
        if !text.starts_with("::") && !text.starts_with(":WofCompressedData:") {
            let of = |file: &Path| {
                let mut path = file.as_os_str().to_os_string();
                path.push(&name);
                path
            };
            let _ = File::open(of(from))
                .and_then(|mut from| io::copy(&mut from, &mut File::create_new(of(to))?));
        }
        // SAFETY: the search is open, and `found` is as above.
        if unsafe { FindNextStreamW(search, (&raw mut found).cast()) } == 0 {
            break;
        }
    }
    // SAFETY: the search is open, and not used again.
    unsafe { FindClose(search) };
}

pub(super) fn with_created(times: FileTimes, from: &Metadata) -> FileTimes {
    match from.created() {
        Ok(created) => times.set_created(created),
        Err(_) => times,
    }
}

/// The volume and the file's number in it. Opens the file for neither reading
/// nor writing, so it works on one in use and does not download one in the cloud.
pub(super) fn identity(path: &Path) -> io::Result<Option<(u64, u128)>> {
    let file = OpenOptions::new()
        .access_mode(0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let mut info = FILE_ID_INFO::default();
    // SAFETY: the handle is open and the size is that of the struct pointed to.
    let long = done(unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle() as _,
            FileIdInfo,
            (&raw mut info).cast(),
            size_of::<FILE_ID_INFO>() as u32,
        )
    });
    let (volume, number) = if long.is_ok() {
        let number = u128::from_le_bytes(info.FileId.Identifier);
        (info.VolumeSerialNumber, number)
    } else {
        // FAT and many network drives only have the short number.
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: the handle is open and the struct is the one the call fills.
        done(unsafe { GetFileInformationByHandle(file.as_raw_handle() as _, &mut info) })?;
        let number = u64::from(info.nFileIndexHigh) << 32 | u64::from(info.nFileIndexLow);
        (info.dwVolumeSerialNumber.into(), number.into())
    };
    // All zeros or all ones is a drive's way to say it has no numbers.
    let known = number != 0 && number != u128::MAX && number != u64::MAX.into();
    Ok(known.then_some((volume, number)))
}

pub(super) fn free_space(folder: &Path) -> Option<u64> {
    // A network path has to end in a separator here.
    let folder = wide(&folder.join(""));
    let mut free = 0;
    // SAFETY: the path is NUL-terminated, and the other two may be null.
    done(unsafe { GetDiskFreeSpaceExW(folder.as_ptr(), &mut free, null_mut(), null_mut()) })
        .ok()?;
    Some(free)
}

/// `unit` as NTFS, FAT and exFAT compare names: by a table with one unit for
/// each. It is not Unicode's: "ı", "ſ" and "µ" have no upper case in it.
pub(super) fn upper(unit: u16) -> u16 {
    // SAFETY: a number in and a number out.
    unsafe { RtlUpcaseUnicodeChar(unit) }
}

/// OneDrive's Files On-Demand: the name is here and the content is not.
pub(super) fn is_cloud_only(meta: &Metadata) -> bool {
    const AWAY: u32 = FILE_ATTRIBUTE_OFFLINE
        | FILE_ATTRIBUTE_RECALL_ON_OPEN
        | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS;
    meta.file_attributes() & AWAY != 0
}

pub(super) fn is_busy(error: &io::Error) -> bool {
    matches!(
        error.raw_os_error().map(|code| code as u32),
        Some(
            ERROR_SHARING_VIOLATION
                | ERROR_LOCK_VIOLATION
                | ERROR_USER_MAPPED_FILE
                | ERROR_DELETE_PENDING
        )
    )
}

/// Antivirus and a file about to go show up as "access denied" for a moment.
pub(super) fn is_denied_for_now(error: &io::Error) -> bool {
    error.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32)
}
