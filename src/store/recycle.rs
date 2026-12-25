//! Whether the system's trash keeps what it is given.

use std::path::Path;

/// Windows deletes for good what is sent to the Recycle Bin from a drive
/// without one (a network share, a USB stick), and nsh asks it not to warn:
/// such files must not be sent.
#[cfg(windows)]
pub fn keeps(path: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;

    use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, GetVolumePathNameW};

    /// `DRIVE_FIXED`.
    const FIXED: u32 = 3;

    let path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut volume = vec![0_u16; path.len() + 2];
    let length = u32::try_from(volume.len()).unwrap_or(u32::MAX);
    // SAFETY: both strings end in a zero and outlive the calls, and `length`
    // is the size of `volume`.
    unsafe {
        GetVolumePathNameW(path.as_ptr(), volume.as_mut_ptr(), length) != 0
            && GetDriveTypeW(volume.as_ptr()) == FIXED
    }
}

/// Elsewhere the system answers an error rather than deleting.
#[cfg(not(windows))]
pub fn keeps(_: &Path) -> bool {
    true
}
