//! What Windows does its own way.

use std::{
    ffi::OsString,
    fs::{File, FileTimes, Metadata, OpenOptions},
    io,
    os::windows::{
        ffi::OsStrExt,
        fs::{FileTimesExt, MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Component, Path, PathBuf, Prefix},
};

use windows_sys::Win32::{
    Foundation::{
        ERROR_ACCESS_DENIED, ERROR_DELETE_PENDING, ERROR_LOCK_VIOLATION, ERROR_SHARING_VIOLATION,
        ERROR_USER_MAPPED_FILE, GENERIC_READ,
    },
    Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, DELETE, FILE_ATTRIBUTE_ARCHIVE, FILE_ATTRIBUTE_HIDDEN,
        FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_NOT_CONTENT_INDEXED, FILE_ATTRIBUTE_OFFLINE,
        FILE_ATTRIBUTE_READONLY, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
        FILE_ATTRIBUTE_RECALL_ON_OPEN, FILE_ATTRIBUTE_SYSTEM, FILE_DISPOSITION_INFO,
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_NO_BUFFERING, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_ID_INFO, FILE_SHARE_READ, FileDispositionInfo, FileIdInfo, GetDiskFreeSpaceExW,
        GetFileInformationByHandle, GetFileInformationByHandleEx, MOVEFILE_REPLACE_EXISTING,
        MOVEFILE_WRITE_THROUGH, MoveFileExW, SetFileAttributesW, SetFileInformationByHandle,
    },
};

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
    let (from, to) = (wide(from), wide(to));
    // SAFETY: both are NUL-terminated and outlive the call.
    done(unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), flags) })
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
    OpenOptions::new()
        .access_mode(GENERIC_READ | DELETE)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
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
    let delete = || {
        let info = FILE_DISPOSITION_INFO { DeleteFile: 1 };
        // SAFETY: the handle is open and the size is that of the struct pointed to.
        done(unsafe {
            SetFileInformationByHandle(
                source.as_raw_handle() as _,
                FileDispositionInfo,
                (&raw const info).cast(),
                size_of::<FILE_DISPOSITION_INFO>() as u32,
            )
        })
    };
    let attributes = before.file_attributes();
    if attributes & FILE_ATTRIBUTE_READONLY == 0 {
        return delete();
    }
    set_attributes(path, attributes & !FILE_ATTRIBUTE_READONLY)?;
    delete().inspect_err(|_| {
        let _ = set_attributes(path, attributes);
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
    let folder = wide(folder);
    let mut free = 0;
    let none = std::ptr::null_mut();
    // SAFETY: the path is NUL-terminated, and the other two may be null.
    done(unsafe { GetDiskFreeSpaceExW(folder.as_ptr(), &mut free, none, none) }).ok()?;
    Some(free)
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
