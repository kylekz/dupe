//! How the app writes numbers, sizes, dates and paths.

use std::path::Path;

use chrono::{Local, TimeZone};

/// The system's own trash, in the middle of a sentence.
pub const SYSTEM_TRASH: &str = if cfg!(windows) {
    "the Recycle Bin"
} else if cfg!(target_os = "macos") {
    "the Trash"
} else {
    "the system trash"
};

/// Where the system shows folders, in the middle of a sentence.
pub const FILE_MANAGER: &str = if cfg!(windows) {
    "File Explorer"
} else if cfg!(target_os = "macos") {
    "Finder"
} else {
    "your file manager"
};

/// What a button that shows a file or a folder there says.
pub const SHOW: &str = if cfg!(windows) {
    "Show in File Explorer"
} else if cfg!(target_os = "macos") {
    "Show in Finder"
} else {
    "Show in file manager"
};

/// `1 file`, `10 files`.
pub fn plural(n: usize, word: &str) -> String {
    let s = if n == 1 { "" } else { "s" };
    format!("{} {word}{s}", count(n))
}

/// `11,380`.
pub fn count(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, d) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(d);
    }
    out
}

/// `612 KB`, `4.1 MB`, `312 MB`, `1.4 GB`, in units of 1024 as Explorer has them.
pub fn bytes(n: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    let mut value = n as f64 / 1024.0;
    let mut unit = 0;
    // 1023.5 KB would round to "1024 KB".
    while value >= 999.5 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if n > 0 && unit == 0 {
        value = value.max(1.0);
    }
    if unit == 0 || value >= 99.95 {
        format!("{value:.0} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// `4032 × 3024`.
pub fn dimensions(width: u32, height: u32) -> String {
    format!("{width} × {height}")
}

/// `0:42`, `1:02:09`.
pub fn duration(ms: u64) -> String {
    let s = ms.saturating_add(500) / 1000;
    let (h, m, s) = (s / 3600, s / 60 % 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// `17 Aug 2024`, of milliseconds since 1970.
pub fn date(ms: i64) -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let (y, m, d) = civil(ms.div_euclid(86_400_000));
    format!("{d} {} {y}", MONTHS[m as usize - 1])
}

/// `ms` on this computer's clock: a file's time is of the world, and people
/// (and Explorer) read it where they are.
pub fn local(ms: i64) -> i64 {
    let offset = Local
        .timestamp_millis_opt(ms)
        .single()
        .map_or(0, |time| time.offset().local_minus_utc());
    ms + i64::from(offset) * 1000
}

/// `14:20`, or `2:20 PM` on a `twelve`-hour clock, of [`local`] milliseconds.
pub fn time(local_ms: i64, twelve: bool) -> String {
    let minutes = local_ms.rem_euclid(86_400_000) / 60_000;
    let (h, m) = (minutes / 60, minutes % 60);
    if twelve {
        let half = if h < 12 { "AM" } else { "PM" };
        format!("{}:{m:02} {half}", (h + 11) % 12 + 1)
    } else {
        format!("{h:02}:{m:02}")
    }
}

/// `today at 14:20`, `yesterday at 09:05`, `17 Aug 2024 at 14:20`, of [`local`] milliseconds.
pub fn moment(local_ms: i64, local_now: i64, twelve: bool) -> String {
    let day = |ms: i64| ms.div_euclid(86_400_000);
    let day = match day(local_now) - day(local_ms) {
        0 => "today".to_owned(),
        1 => "yesterday".to_owned(),
        _ => date(local_ms),
    };
    format!("{day} at {}", time(local_ms, twelve))
}

/// `name` at most `most` characters long, with `…` for its middle: the end
/// is what tells copies apart.
pub fn shorten(name: &str, most: usize) -> String {
    let length = name.chars().count();
    if length <= most {
        return name.to_owned();
    }
    let kept = most.saturating_sub(1);
    let (start, end) = (kept.div_ceil(2), kept / 2);
    name.chars()
        .take(start)
        .chain(['…'])
        .chain(name.chars().skip(length - end))
        .collect()
}

/// `path` where only what `fits` has room: `Backup 2024/…/2023-06 Rome`. The folders
/// between the first and the last give way, then the first one, as the folders of a
/// backup all begin alike. A last one that has no room by itself is left whole.
pub fn shorten_path(path: &str, fits: impl Fn(&str) -> bool) -> String {
    let last = path.rfind(std::path::is_separator).filter(|at| *at > 0);
    let Some(last) = last.filter(|_| !fits(path)) else {
        return path.to_owned();
    };
    let (outer, own) = path.split_at(last);
    let folders = outer.match_indices(std::path::is_separator);
    let folders: Vec<usize> = folders.map(|(at, _)| at + 1).collect();
    let first = folders.first().map_or(outer, |end| &outer[..end - 1]);
    // Two letters are the least that says something.
    let letters = first.char_indices().map(|(at, _)| at).skip(2);
    let letters: Vec<usize> = letters.collect();
    let ends = folders.into_iter().rev().chain(letters.into_iter().rev());
    ends.map(|end| format!("{}…{own}", &outer[..end]))
        .find(|short| fits(short))
        .unwrap_or_else(|| format!("…{own}"))
}

/// The year, month and day of a day counted from 1970-01-01.
fn civil(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, doy - (153 * mp + 2) / 5 + 1)
}

/// A path as people write it on this system: `C:\Users\Ada\Pictures` on
/// Windows, `~/Pictures` elsewhere.
pub fn path(path: &Path) -> String {
    if !cfg!(windows)
        && let Some(home) = std::env::home_dir().filter(|h| h.parent().is_some())
        && let Ok(rest) = path.strip_prefix(&home)
    {
        let short = Path::new("~").join(rest);
        // Joining nothing would leave `~/`.
        let short = if rest.as_os_str().is_empty() {
            Path::new("~")
        } else {
            &short
        };
        return short.to_string_lossy().into_owned();
    }
    let full = path.to_string_lossy();
    // The long-path form Windows' own calls answer with.
    match full.strip_prefix(r"\\?\UNC\") {
        Some(share) => format!(r"\\{share}"),
        None => full.strip_prefix(r"\\?\").unwrap_or(&full).to_owned(),
    }
}

/// A folder in a button: its [`path`] while that is short, else its name.
pub fn short(path: &Path) -> String {
    let full = self::path(path);
    if full.chars().count() <= 24 {
        full
    } else {
        name(path)
    }
}

/// A folder in the scanned one, `folder` being relative to `root`. The scanned
/// folder itself goes by its name.
pub fn inside(root: &Path, folder: &Path) -> String {
    if folder.as_os_str().is_empty() {
        name(root)
    } else {
        folder.display().to_string()
    }
}

/// The last part of a path: a folder's name, or the path itself for a drive.
pub fn name(path: &Path) -> String {
    match path.file_name() {
        Some(name) => name.to_string_lossy().into_owned(),
        None => self::path(path),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_and_plurals() {
        assert_eq!(count(7), "7");
        assert_eq!(count(999), "999");
        assert_eq!(count(1000), "1,000");
        assert_eq!(count(1_234_567), "1,234,567");
        assert_eq!(plural(1, "file"), "1 file");
        assert_eq!(plural(11_380, "file"), "11,380 files");
    }

    #[test]
    fn sizes_never_read_as_1024_of_a_unit() {
        const MB: f64 = 1024.0 * 1024.0;
        assert_eq!(bytes(0), "0 KB");
        assert_eq!(bytes(12), "1 KB");
        assert_eq!(bytes((1.1 * MB) as u64), "1.1 MB");
        assert_eq!(bytes((99.96 * MB) as u64), "100 MB");
        assert_eq!(bytes((312.0 * MB) as u64), "312 MB");
        assert_eq!(bytes(1024 * 1024 - 1), "1.0 MB");
        assert_eq!(bytes((1400.0 * MB) as u64), "1.4 GB");
    }

    #[test]
    fn times_and_dates() {
        assert_eq!(duration(42_000), "0:42");
        assert_eq!(duration(3_729_000), "1:02:09");
        assert_eq!(date(0), "1 Jan 1970");
        assert_eq!(date(1_723_852_800_000), "17 Aug 2024");
        assert_eq!(date(-86_400_000), "31 Dec 1969");
        assert_eq!(date(951_782_400_000), "29 Feb 2000");
    }

    #[test]
    fn moments_are_near_or_dated() {
        const DAY: i64 = 86_400_000;
        const NOON: i64 = DAY / 2;
        let now = 19_952 * DAY + NOON;
        assert_eq!(moment(now + 8_400_000, now, false), "today at 14:20");
        assert_eq!(moment(now + 8_400_000, now, true), "today at 2:20 PM");
        assert_eq!(moment(now - DAY, now, true), "yesterday at 12:00 PM");
        assert_eq!(moment(now - NOON - 1, now, false), "yesterday at 23:59");
        assert_eq!(moment(now - NOON, now, true), "today at 12:00 AM");
        assert_eq!(moment(now - 9 * DAY, now, false), "8 Aug 2024 at 12:00");
    }

    #[test]
    fn long_names_lose_their_middle() {
        assert_eq!(shorten("IMG_4410.jpg", 12), "IMG_4410.jpg");
        assert_eq!(
            shorten("Screenshot 2024-08-17 at 14.20.31 (1).png", 20),
            "Screenshot…1 (1).png"
        );
        assert_eq!(shorten("été à la plage.jpg", 9).chars().count(), 9);
    }

    #[test]
    fn long_paths_keep_their_last_folder() {
        let path = "Backup 2024/old laptop/Camera/2023-06 Rome";
        let within = |most: usize| shorten_path(path, |short| short.chars().count() <= most);
        assert_eq!(within(42), path);
        assert_eq!(within(41), "Backup 2024/old laptop/…/2023-06 Rome");
        assert_eq!(within(30), "Backup 2024/…/2023-06 Rome");
        assert_eq!(within(22), "Backup 2…/2023-06 Rome");
        assert_eq!(within(16), "Ba…/2023-06 Rome");
        assert_eq!(within(15), "…/2023-06 Rome");
        assert_eq!(within(3), "…/2023-06 Rome");
        let one = |path: &str| shorten_path(path, |_| false);
        assert_eq!(one("Screenshots"), "Screenshots");
        assert_eq!(one("/photos"), "/photos");
        assert_eq!(one("été/plage"), "…/plage");
    }

    #[test]
    #[cfg(not(windows))]
    fn the_home_folder_is_a_tilde() {
        let home = std::env::home_dir().unwrap();
        assert_eq!(path(&home), "~");
        assert_eq!(path(&home.join("Pictures/2024")), "~/Pictures/2024");
        assert_eq!(path(Path::new("/mnt/photos")), "/mnt/photos");
    }

    #[test]
    fn long_path_prefixes_are_not_shown() {
        assert_eq!(path(Path::new(r"\\?\D:\Photos")), r"D:\Photos");
        assert_eq!(path(Path::new(r"\\?\UNC\nas\photos")), r"\\nas\photos");
    }
}
