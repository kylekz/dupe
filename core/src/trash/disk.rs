//! Moving one file so that nothing is replaced and nothing is lost, and
//! writing dupe's own records whole or not at all.

use std::{
    collections::HashSet,
    fs::{self, File, FileTimes, Metadata},
    io::{self, Read, Seek, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU32, Ordering},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};

use super::{Trouble, paths, sys};

/// A place where tests can fail the work or stop it dead. Outside tests it does nothing.
#[cfg(not(test))]
#[inline(always)]
pub(super) fn point(_name: &str) -> io::Result<()> {
    Ok(())
}
#[cfg(test)]
pub(super) use super::tests::fault::point;

pub(super) fn stat(path: &Path) -> io::Result<Metadata> {
    fs::symlink_metadata(sys::real(path))
}

/// Whether anything has this name: a file, a folder or a link, even a broken one.
pub(super) fn is_there(path: &Path) -> bool {
    stat(path).is_ok()
}

/// The file's metadata, when it is a file and not a folder or a link.
pub(super) fn plain_file(path: &Path) -> Option<Metadata> {
    stat(path).ok().filter(Metadata::is_file)
}

pub(super) fn is_folder(path: &Path) -> bool {
    fs::metadata(sys::real(path)).is_ok_and(|meta| meta.is_dir())
}

pub(super) fn make_folders(path: &Path) -> Result<(), Trouble> {
    (|| {
        point("make folder")?;
        let new: Vec<PathBuf> = not_there(path.ancestors()).collect();
        fs::create_dir_all(sys::real(path))?;
        // Else a power cut could take the new folders, and with them what moves in.
        (new.iter().filter_map(|folder| folder.parent()))
            .try_for_each(|folder| sys::sync_folder(&sys::real(folder)))
    })()
    .map_err(|error: io::Error| match trouble(&error) {
        Trouble::Other(_) => Trouble::Other(format!(
            "The folder it would go to could not be made. The system said: {error}"
        )),
        other => other,
    })
}

/// The first of `folders`, from the inside out, up to one that is there.
pub(super) fn not_there<'a>(
    folders: impl Iterator<Item = &'a Path>,
) -> impl Iterator<Item = PathBuf> {
    folders
        .take_while(|folder| !is_there(folder))
        .map(Path::to_path_buf)
}

/// Removes the folders above `file` that are empty now and in `made`, by their
/// keys: those that dupe made. A link or junction to one stays.
pub(super) fn remove_empty_folders(file: &Path, made: &HashSet<String>) {
    for folder in file.ancestors().skip(1) {
        if !made.contains(&paths::key(folder)) {
            break;
        }
        match stat(folder) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Ok(meta) if meta.is_dir() && fs::remove_dir(sys::real(folder)).is_ok() => {}
            _ => break,
        }
    }
}

pub(super) fn is_cloud_only(meta: &Metadata) -> bool {
    sys::is_cloud_only(meta)
}

pub(super) fn to_ms(time: SystemTime) -> i64 {
    match time.duration_since(UNIX_EPOCH) {
        Ok(after) => after.as_millis() as i64,
        Err(before) => -(before.duration().as_millis() as i64),
    }
}

/// Whether two write times are one, whichever way a negative one was rounded.
pub(super) fn same_time(a: Option<i64>, b: Option<i64>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => a.abs_diff(b) <= 1,
        (None, None) => true,
        _ => false,
    }
}

/// Whether a file is still what the scan saw. Without a write time the size decides.
pub(super) fn is_as_scanned(now: &Metadata, size: u64, modified_ms: Option<i64>) -> bool {
    let modified = now.modified().ok().map(to_ms);
    now.len() == size && (modified_ms.is_none() || same_time(modified, modified_ms))
}

/// What a file was like at one moment, to know it again after a crash.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Mark {
    pub size: u64,
    modified_ms: Option<i64>,
    created_ms: Option<i64>,
    /// The file's number on its drive, which a rename does not change.
    number: Option<String>,
}

impl Mark {
    pub fn of(path: &Path) -> io::Result<Self> {
        let meta = stat(path)?;
        if !meta.is_file() {
            return Err(changed());
        }
        let identity = sys::identity(&sys::real(path)).ok().flatten();
        #[cfg(test)]
        let identity = identity.filter(|_| super::tests::fault::has_numbers());
        Ok(Self {
            size: meta.len(),
            modified_ms: meta.modified().ok().map(to_ms),
            created_ms: meta.created().ok().map(to_ms),
            number: identity.map(|(_, number)| format!("{number:x}")),
        })
    }

    /// The size and write time are the same.
    pub fn looks_like(&self, other: &Self) -> bool {
        self.size == other.size && same_time(self.modified_ms, other.modified_ms)
    }

    /// The very same file, whatever its content is now.
    pub fn is(&self, other: &Self) -> bool {
        // Other than on NTFS, a new file can get the number of one that went. But
        // Windows can give a file that takes a name just left the time of the old one.
        let created = cfg!(windows)
            || self.created_ms == other.created_ms
            || self.created_ms.is_none()
            || other.created_ms.is_none();
        self.number.is_some() && self.number == other.number && created
    }

    /// As [`is`](Self::is), for when the wrong answer would pass a stranger off as this file.
    pub fn is_surely(&self, other: &Self) -> bool {
        self.is(other) && self.created_ms.is_some() && self.created_ms == other.created_ms
    }

    /// Another file, however alike. Can be wrong on drives that do not store
    /// the numbers (FAT, some network drives), so only doubt may follow from it.
    pub fn is_not(&self, other: &Self) -> bool {
        self.number.is_some() && other.number.is_some() && !self.is(other)
    }
}

/// Whether both paths lead to one file: a hard link, another case, a `subst` drive, a junction.
pub(super) fn is_same_file(a: &Path, b: &Path) -> io::Result<bool> {
    if paths::same(a, b) {
        return Ok(true);
    }
    let (a, b) = (sys::real(a), sys::real(b));
    match (sys::identity(&a)?, sys::identity(&b)?) {
        // Drives that hand out one number twice exist; one file has one size.
        (Some(one), Some(other)) => {
            Ok(one == other && fs::symlink_metadata(&a)?.len() == fs::symlink_metadata(&b)?.len())
        }
        _ => Ok(paths::same(&fs::canonicalize(&a)?, &fs::canonicalize(&b)?)),
    }
}

/// The file is no longer the one that was looked at.
pub(super) fn changed() -> io::Error {
    io::Error::other(Trouble::Changed)
}

/// An error in the terms the user is told. dupe's own findings go through
/// [`io::Error`] as the [`Trouble`] they are.
pub(super) fn trouble(error: &io::Error) -> Trouble {
    use io::ErrorKind as Kind;
    if sys::is_busy(error) {
        return Trouble::InUse;
    }
    if let Some(own) = error.get_ref().and_then(|inner| inner.downcast_ref()) {
        return Trouble::clone(own);
    }
    match error.kind() {
        Kind::PermissionDenied | Kind::ReadOnlyFilesystem => Trouble::NoPermission,
        Kind::StorageFull | Kind::QuotaExceeded => Trouble::DiskFull,
        Kind::FileTooLarge => too_large(),
        // ERROR_INVALID_NAME: too long for one name, or with a character this drive cannot store.
        Kind::InvalidFilename if error.raw_os_error() == Some(123) && cfg!(windows) => {
            Trouble::Other("The drive it would go to does not allow its name.".into())
        }
        Kind::InvalidFilename => {
            Trouble::Other("Its path in the new place would be too long.".into())
        }
        _ => match error.raw_os_error() {
            // Windows: write-protected, disk full while writing, too large for the drive.
            Some(19) if cfg!(windows) => Trouble::NoPermission,
            Some(39) if cfg!(windows) => Trouble::DiskFull,
            Some(223) if cfg!(windows) => too_large(),
            _ => Trouble::Other(format!("It could not be moved. The system said: {error}")),
        },
    }
}

/// dupe moves nothing it cannot write down first.
pub(super) fn no_record(error: &io::Error) -> Trouble {
    Trouble::Other(format!(
        "dupe could not write its own record of the move. The system said: {error}"
    ))
}

fn too_large() -> Trouble {
    Trouble::Other("It is larger than the drive it would go to allows for one file.".into())
}

/// Tries again for a moment when another program is in the way, with a limit
/// on the time a whole clean-up can spend on it.
#[derive(Debug)]
pub(super) struct Patience {
    left: Duration,
}

impl Patience {
    const WAITS: [u64; 4] = if cfg!(test) {
        [1, 1, 2, 4]
    } else {
        [40, 80, 160, 320]
    };

    pub fn new() -> Self {
        Self {
            left: Duration::from_secs(20),
        }
    }

    pub fn retry<T>(&mut self, mut attempt: impl FnMut() -> io::Result<T>) -> io::Result<T> {
        for wait in Self::WAITS.map(Duration::from_millis) {
            match attempt() {
                Err(error)
                    if (sys::is_busy(&error) || sys::is_denied_for_now(&error))
                        && self.left >= wait =>
                {
                    self.left -= wait;
                    thread::sleep(wait);
                }
                other => return other,
            }
        }
        attempt()
    }
}

/// Writes `file` whole or not at all, and waits until the disk has it. Makes
/// its folder if someone cleared that away.
pub(crate) fn write_whole(file: &Path, bytes: &[u8]) -> io::Result<()> {
    let folder = file.parent().unwrap_or(Path::new("."));
    static WRITES: AtomicU32 = AtomicU32::new(0);
    let write = WRITES.fetch_add(1, Ordering::Relaxed);
    let mut name = file.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{}-{write}.tmp", std::process::id()));
    let real = sys::real(file);
    let temporary = sys::real(&folder.join(name));
    let written = (|| {
        point("record: create")?;
        fs::create_dir_all(sys::real(folder))?;
        let mut out = File::create(&temporary)?;
        point("record: write")?;
        out.write_all(bytes)?;
        out.sync_all()?;
        drop(out);
        Patience::new().retry(|| {
            point("record: replace")?;
            sys::replace(&temporary, &real)
        })?;
        sys::sync_folder(&sys::real(folder))
    })();
    if written.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    let _ = point("record: written");
    written
}

/// Reads one of dupe's own files, waiting a moment for a backup or antivirus to let go of it.
pub(crate) fn read_whole(file: &Path) -> io::Result<Vec<u8>> {
    Patience::new().retry(|| fs::read(sys::real(file)))
}

/// Keeps what is in a settings file under another name, before the file is
/// written anew without some of it: a copy of `text`, or the file itself when
/// it could not be read.
pub(crate) fn set_aside(file: &Path, text: Option<&[u8]>) {
    for number in 1..100 {
        let mut name = file.as_os_str().to_os_string();
        name.push(match number {
            1 => ".bad".into(),
            _ => format!(".bad{number}"),
        });
        let name = Path::new(&name);
        if is_there(name) {
            // The same on every start, until the settings are saved.
            if text.is_some() && fs::read(sys::real(name)).ok().as_deref() == text {
                return;
            }
            continue;
        }
        let _ = match text {
            Some(text) => write_whole(name, text),
            None => sys::rename_new(&sys::real(file), &sys::real(name), false),
        };
        return;
    }
}

/// Written before a file is copied to another drive, and removed when the copy
/// is where it belongs and the original is gone. One found later tells of a
/// move that was cut short, and what is left to clear up.
#[derive(Debug, Serialize, Deserialize)]
struct Note {
    #[serde(with = "paths::text")]
    from: PathBuf,
    #[serde(with = "paths::text")]
    to: PathBuf,
    #[serde(with = "paths::text")]
    part: PathBuf,
    /// Out of the trash folder rather than into it.
    restoring: bool,
    seen: Mark,
}

const NOTE: &str = "copying";

/// Why a move did not happen.
pub(super) enum Stop {
    /// The new name is taken.
    Taken,
    Trouble(Trouble),
    /// As `Trouble`, with a copy left in the new place that could not be cleared up.
    LeftCopy(Trouble),
}

impl From<Trouble> for Stop {
    fn from(trouble: Trouble) -> Self {
        Self::Trouble(trouble)
    }
}

impl From<Stop> for Trouble {
    fn from(stop: Stop) -> Self {
        match stop {
            Stop::Taken => Self::Other("Every name it could get there is taken.".into()),
            Stop::Trouble(trouble) | Stop::LeftCopy(trouble) => trouble,
        }
    }
}

impl From<io::Error> for Stop {
    fn from(error: io::Error) -> Self {
        if error.kind() == io::ErrorKind::AlreadyExists {
            Self::Taken
        } else {
            Self::Trouble(trouble(&error))
        }
    }
}

/// Moves files, with what that needs to know between one and the next.
pub(super) struct Mover<'a> {
    /// Where the notes go.
    notes: &'a Path,
    patience: Patience,
}

impl<'a> Mover<'a> {
    pub fn new(notes: &'a Path) -> Self {
        Self {
            notes,
            patience: Patience::new(),
        }
    }

    /// Renames within a folder. Never replaces.
    pub fn rename(&mut self, from: &Path, to: &Path) -> Result<(), Stop> {
        let (from, to) = (sys::real(from), sys::real(to));
        self.rename_real(&from, &to, false, "rename")
            .map_err(Stop::from)
    }

    /// `step` is its name for the tests.
    fn rename_real(&mut self, from: &Path, to: &Path, through: bool, step: &str) -> io::Result<()> {
        if is_there(to) {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        let renamed = self.patience.retry(|| {
            point(step)?;
            sys::rename_new(from, to, through)
        });
        let _ = point("renamed");
        match renamed {
            // A network drive can do it and lose the answer on the way back.
            Err(error)
                if error.kind() != io::ErrorKind::AlreadyExists
                    && is_gone(from)
                    && plain_file(to).is_some() =>
            {
                Ok(())
            }
            other => other,
        }
    }

    /// Moves `from` to `to`, on another drive too. `to` must be free and its
    /// folder there. `name` is this move's own, for the temporary copy.
    /// When it fails `from` is as it was and nothing new is left behind.
    pub fn carry(
        &mut self,
        from: &Path,
        to: &Path,
        name: &str,
        restoring: bool,
    ) -> Result<(), Stop> {
        let (real_from, real_to) = (sys::real(from), sys::real(to));
        match self.rename_real(&real_from, &real_to, false, "move") {
            Err(error) if error.kind() == io::ErrorKind::CrossesDevices => {}
            other => return Ok(other?),
        }
        let meta = stat(from)?;
        if is_cloud_only(&meta) {
            return Err(Stop::Trouble(Trouble::Other(
                "It is only in the cloud, and moving it to another drive would download it. \
                 Make it available offline, then try again."
                    .into(),
            )));
        }
        let folder = to.parent().unwrap_or(to);
        let free = || sys::free_space(&sys::real(folder));
        if free().is_some_and(|free| free < meta.len()) {
            return Err(Stop::Trouble(Trouble::DiskFull));
        }
        sys::can_remove(&real_from)?;

        let note = Note {
            from: from.to_path_buf(),
            to: to.to_path_buf(),
            part: folder.join(format!(".dupe-{name}.part")),
            restoring,
            seen: Mark::of(from)?,
        };
        let note_file = self.notes.join(format!("{name}.{NOTE}"));
        let text = serde_json::to_vec(&note).map_err(io::Error::from)?;
        write_whole(&note_file, &text).map_err(|error| Stop::Trouble(no_record(&error)))?;
        let (result, clean) = self.copy_over(&note, &real_from, &real_to);
        if clean {
            let _ = fs::remove_file(sys::real(&note_file));
            let _ = sys::sync_folder(&sys::real(self.notes));
        }
        let _ = point("note removed");
        result.map_err(|error| {
            let trouble = match Stop::from(error) {
                Stop::Trouble(trouble) => trouble,
                taken => return taken,
            };
            // FAT says "full" for a file over its 4 GB limit.
            let limit = trouble == Trouble::DiskFull
                && meta.len() >= u32::MAX.into()
                && free().is_some_and(|free| free > meta.len());
            let trouble = if limit { too_large() } else { trouble };
            if clean {
                Stop::Trouble(trouble)
            } else {
                Stop::LeftCopy(trouble)
            }
        })
    }

    /// Copies, compares, puts in place and only then removes the original.
    /// The second result is false when something is left to clear up later.
    fn copy_over(&mut self, note: &Note, from: &Path, to: &Path) -> (io::Result<()>, bool) {
        let part = sys::real(&note.part);
        if is_there(&note.part) {
            // From an earlier try at this very move: its name says so.
            self.remove_own(&part);
        }
        let (source, before) = match self.copy_and_compare(from, &part) {
            Ok(copied) => copied,
            Err(error) => {
                let clean = self.remove_own(&part);
                return (Err(error), clean);
            }
        };
        if let Err(error) = self.rename_real(&part, to, true, "place copy") {
            let clean = self.remove_own(&part);
            return (Err(error), clean);
        }
        let removed = to
            .parent()
            .map_or(Ok(()), sys::sync_folder)
            .and_then(|()| point("remove original"))
            .and_then(|()| sys::remove_source(source, &before, from));
        let _ = point("original removed");
        match removed {
            Ok(()) => (Ok(()), true),
            Err(_) if is_gone(from) => (Ok(()), true),
            Err(error) => {
                // An error does not prove that the original is still there: a
                // network drive can remove it and then fail to say so. The copy
                // goes only once the original has been read again.
                let intact = same_content(&note.from, &note.to).unwrap_or(false);
                let clean = intact && self.remove_own(to);
                (Err(error), clean)
            }
        }
    }

    fn copy_and_compare(&mut self, from: &Path, part: &Path) -> io::Result<(File, Metadata)> {
        let mut source = self.patience.retry(|| {
            point("open original")?;
            sys::open_source(from)
        })?;
        let before = source.metadata()?;
        point("create copy")?;
        let mut copy = File::create_new(part).map_err(|error| match error.kind() {
            // Not the name the file is to have, so another one would not help.
            io::ErrorKind::AlreadyExists => io::Error::other(Trouble::Other(
                "A temporary copy from an earlier try could not be removed. Try again later."
                    .into(),
            )),
            _ => error,
        })?;
        let mut buffer = vec![0; CHUNK];
        let mut copied = 0;
        loop {
            point("copy")?;
            let read = fill(&mut source, &mut buffer, CHUNK)?;
            if read == 0 {
                break;
            }
            copy.write_all(&buffer[..read])?;
            copied += read as u64;
        }
        if copied != before.len() {
            return Err(changed());
        }
        // Before the times, which it changes.
        sys::copy_streams(from, part);
        let times = [
            before
                .modified()
                .map(|time| FileTimes::new().set_modified(time)),
            before
                .accessed()
                .map(|time| FileTimes::new().set_accessed(time)),
            Ok(sys::with_created(FileTimes::new(), &before)),
        ];
        // One by one: Windows gives zero for a time that a drive does not know,
        // and turns down all that are set together with it. Not every drive can
        // keep them, and the content matters more.
        for time in times.into_iter().flatten() {
            let _ = copy.set_times(time);
        }
        point("flush copy")?;
        copy.sync_all()?;
        drop(copy);
        point("compare")?;
        source.rewind()?;
        if !holds_the_same(&mut source, part, before.len())? {
            return Err(io::Error::other(Trouble::Other(
                "Its copy on the other drive did not match it, so it stays. Check that drive."
                    .into(),
            )));
        }
        sys::keep_attributes(&before, part);
        Ok((source, before))
    }

    /// Removes a copy that dupe itself just made. True when it is gone.
    fn remove_own(&mut self, copy: &Path) -> bool {
        if is_gone(copy) {
            return true;
        }
        sys::make_removable(copy);
        self.patience
            .retry(|| {
                point("remove copy")?;
                fs::remove_file(copy)
            })
            .is_ok()
    }

    /// Clears up after moves to another drive that were cut short: the
    /// temporary copy goes, and when the finished copy is there beside the
    /// original, the one in the trash folder goes. Anything that is not
    /// certain is left alone. Only call this while no clean-up is running.
    pub fn settle(&mut self) {
        let Ok(files) = fs::read_dir(sys::real(self.notes)) else {
            return;
        };
        for file in files.flatten().map(|entry| entry.path()) {
            let name = file.file_name().unwrap_or_default().to_string_lossy();
            // A record that was being written. Their names start with a time.
            if name.ends_with(".tmp") && name.starts_with(|c: char| c.is_ascii_digit()) {
                let _ = fs::remove_file(&file);
                continue;
            }
            if file.extension().is_some_and(|extension| extension == NOTE)
                && let Ok(text) = fs::read(&file)
                && let Ok(note) = serde_json::from_slice::<Note>(&text)
                && self.settle_one(&note)
            {
                let _ = fs::remove_file(&file);
            }
        }
    }

    /// True when there is nothing left to do.
    fn settle_one(&mut self, note: &Note) -> bool {
        let Ok(now) = Mark::of(&note.from) else {
            return self.finish(note);
        };
        if !note.seen.looks_like(&now) {
            return true;
        }
        let part = sys::real(&note.part);
        let mut clean = match note.part.parent() {
            Some(folder) if is_folder(folder) => self.remove_own(&part),
            _ => false,
        };
        // A kept copy can have taken the old name since, with the same size,
        // time and content: only the very file that was being moved counts.
        if note.seen.is(&now) && is_there(&note.to) {
            let twins = is_same_file(&note.from, &note.to).is_ok_and(|same| !same)
                && same_content(&note.from, &note.to).unwrap_or(false);
            if twins {
                let trashed = if note.restoring { &note.from } else { &note.to };
                clean &= self.remove_own(&sys::real(trashed));
            }
        }
        clean
    }

    /// Without the original the move was finished, as a rule. But two drives do
    /// not keep one order: a power cut can undo the copy's last rename and not
    /// the removal, and then the photo is only in the temporary copy.
    fn finish(&mut self, note: &Note) -> bool {
        let near = |path: &Path| path.parent().is_some_and(is_folder);
        // A whole drive can be away.
        if !near(&note.from) || !near(&note.to) {
            return false;
        }
        let whole = plain_file(&note.part).is_some_and(|meta| meta.len() == note.seen.size);
        if !whole || !is_gone(&note.from) || is_there(&note.to) {
            return true;
        }
        let (part, to) = (sys::real(&note.part), sys::real(&note.to));
        self.rename_real(&part, &to, true, "place copy").is_ok()
    }
}

/// Certainly not there, as opposed to out of reach.
fn is_gone(path: &Path) -> bool {
    stat(path).is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
        && path.parent().is_some_and(is_folder)
}

const CHUNK: usize = 1 << 20;
/// Enough for every sector size in use.
const ALIGN: usize = 4096;

/// Reads until `want` bytes are in or the file ends. Asks for the whole buffer
/// each time, as uncached reads must.
fn fill(from: &mut File, buffer: &mut [u8], want: usize) -> io::Result<usize> {
    let mut filled = 0;
    while filled < want {
        match from.read(&mut buffer[filled..]) {
            Ok(0) => break,
            Ok(read) => filled += read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(filled)
}

/// Compares every byte, reading the copy from the drive itself where that works.
fn holds_the_same(source: &mut File, copy: &Path, size: u64) -> io::Result<bool> {
    if let Ok(mut uncached) = sys::open_uncached(copy)
        && let Ok(same) = same_bytes(source, &mut uncached, size)
    {
        return Ok(same);
    }
    // Some drives refuse such reads.
    source.rewind()?;
    same_bytes(source, &mut File::open(copy)?, size)
}

fn same_bytes(a: &mut File, b: &mut File, size: u64) -> io::Result<bool> {
    if a.metadata()?.len() != size || b.metadata()?.len() != size {
        return Ok(false);
    }
    let mut room = vec![0; 2 * CHUNK + ALIGN];
    let skip = room.as_ptr().align_offset(ALIGN).min(ALIGN);
    let (of_a, of_b) = room[skip..skip + 2 * CHUNK].split_at_mut(CHUNK);
    let mut left = size;
    while left > 0 {
        let want = left.min(CHUNK as u64) as usize;
        // More than `want` is a file that grew.
        if fill(a, of_a, want)? != want
            || fill(b, of_b, want)? != want
            || of_a[..want] != of_b[..want]
        {
            return Ok(false);
        }
        left -= want as u64;
    }
    Ok(true)
}

/// Whether two files hold the same bytes. Never opens one that is only in the cloud.
fn same_content(a: &Path, b: &Path) -> io::Result<bool> {
    let (Some(of_a), Some(of_b)) = (plain_file(a), plain_file(b)) else {
        return Ok(false);
    };
    if of_a.len() != of_b.len() || is_cloud_only(&of_a) || is_cloud_only(&of_b) {
        return Ok(false);
    }
    same_bytes(
        &mut File::open(sys::real(a))?,
        &mut File::open(sys::real(b))?,
        of_a.len(),
    )
}
