//! What Linux and macOS do their own way.

use std::{
    fs::{self, File, Metadata, OpenOptions},
    io,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

pub(super) fn real(path: &Path) -> PathBuf {
    path.to_path_buf()
}

/// Renames, or fails with `AlreadyExists` when `to` is there.
pub(super) fn rename_new(from: &Path, to: &Path, _through: bool) -> io::Result<()> {
    #[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
    {
        use rustix::{
            fs::{CWD, RenameFlags, renameat_with},
            io::Errno,
        };
        match renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE) {
            Ok(()) => return Ok(()),
            // NFS and some FUSE drives do not know the flag.
            Err(Errno::INVAL | Errno::NOSYS | Errno::OPNOTSUPP) => {}
            Err(error) => return Err(error.into()),
        }
    }
    rename_by_link(from, to)
}

/// For file systems that cannot rename without replacing: a hard link, which
/// fails when the name is taken, and then the old name goes. A drive with
/// neither gets an error, since a plain rename could replace a file.
pub(super) fn rename_by_link(from: &Path, to: &Path) -> io::Result<()> {
    fs::hard_link(from, to)?;
    fs::remove_file(from).inspect_err(|_| {
        // Both names are the one file, so this takes away a name and no content.
        if fs::symlink_metadata(from).is_ok() {
            let _ = fs::remove_file(to);
        }
    })
}

/// Replaces `to`. Only for dupe's own records.
pub(super) fn replace(from: &Path, to: &Path) -> io::Result<()> {
    fs::rename(from, to)
}

/// Makes a rename in `folder` last through a power cut.
pub(super) fn sync_folder(folder: &Path) -> io::Result<()> {
    match File::open(folder).and_then(|folder| folder.sync_all()) {
        Err(error) if error.raw_os_error() == Some(rustix::io::Errno::IO.raw_os_error()) => {
            Err(error)
        }
        // Many network drives have no such thing for a folder.
        _ => Ok(()),
    }
}

/// Whether the file could be removed, asked before a long copy.
pub(super) fn can_remove(path: &Path) -> io::Result<()> {
    use rustix::fs::{Access, access};
    let folder = path.parent().unwrap_or(Path::new("/"));
    Ok(access(folder, Access::WRITE_OK | Access::EXEC_OK)?)
}

pub(super) fn open_source(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(rustix::fs::OFlags::NOFOLLOW.bits() as _)
        .open(path)
}

/// Opens a copy that was just written, to read what the drive holds and not what memory does.
pub(super) fn open_uncached(path: &Path) -> io::Result<File> {
    let file = File::open(path)?;
    #[cfg(any(target_os = "linux", target_os = "android"))]
    let _ = rustix::fs::fadvise(&file, 0, None, rustix::fs::Advice::DontNeed);
    #[cfg(target_vendor = "apple")]
    let _ = rustix::fs::fcntl_nocache(&file, true);
    Ok(file)
}

/// Removes `path` if it is still the open file `source`, unchanged since `before`.
pub(super) fn remove_source(source: File, before: &Metadata, path: &Path) -> io::Result<()> {
    let as_it_was = |now: &Metadata| {
        (now.dev(), now.ino(), now.len()) == (before.dev(), before.ino(), before.len())
            && (now.mtime(), now.mtime_nsec()) == (before.mtime(), before.mtime_nsec())
    };
    if !as_it_was(&source.metadata()?) || !as_it_was(&fs::symlink_metadata(path)?) {
        return Err(super::disk::changed());
    }
    fs::remove_file(path)
}

/// Removing a file needs nothing from the file itself.
pub(super) fn make_removable(_path: &Path) {}

/// Only Windows keeps anything here that a photo could miss.
pub(super) fn copy_streams(_from: &Path, _to: &Path) {}

/// The permissions. The times are set while the copy is open.
pub(super) fn keep_attributes(from: &Metadata, to: &Path) {
    let _ = fs::set_permissions(to, from.permissions());
}

pub(super) fn with_created(times: fs::FileTimes, _from: &Metadata) -> fs::FileTimes {
    times
}

/// The volume and the file's number in it.
pub(super) fn identity(path: &Path) -> io::Result<Option<(u64, u128)>> {
    let meta = fs::symlink_metadata(path)?;
    Ok((meta.ino() != 0).then(|| (meta.dev(), meta.ino().into())))
}

pub(super) fn free_space(folder: &Path) -> Option<u64> {
    let space = rustix::fs::statvfs(folder).ok()?;
    space.f_bavail.checked_mul(space.f_frsize)
}

pub(super) fn is_cloud_only(_meta: &Metadata) -> bool {
    false
}

pub(super) fn is_busy(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::ResourceBusy | io::ErrorKind::ExecutableFileBusy
    )
}

pub(super) fn is_denied_for_now(_error: &io::Error) -> bool {
    false
}
