//! How the app writes numbers, sizes, dates and paths.

use std::path::Path;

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
