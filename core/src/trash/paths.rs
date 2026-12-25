//! Comparing paths as the system does, and writing them down without losing any.

use std::{
    ffi::OsStr,
    fs,
    path::{Component, Path, PathBuf},
};

/// `name` in the form names are compared in: without case on Windows, as it is elsewhere.
pub(crate) fn fold(name: &OsStr) -> String {
    #[cfg(windows)]
    {
        use std::{fmt::Write, os::windows::ffi::OsStrExt};
        let mut folded = String::new();
        for unit in char::decode_utf16(name.encode_wide()) {
            match unit {
                Ok(c) => {
                    // One letter to one letter, as NTFS does: "ß" is not "SS".
                    let mut upper = c.to_uppercase();
                    folded.push(match (upper.next(), upper.next()) {
                        (Some(one), None) => one,
                        _ => c,
                    });
                }
                Err(lone) => {
                    let _ = write!(folded, "\u{fffd}{:04X}", lone.unpaired_surrogate());
                }
            }
        }
        folded
    }
    #[cfg(not(windows))]
    {
        use std::{fmt::Write, os::unix::ffi::OsStrExt};
        let mut folded = String::new();
        for chunk in name.as_bytes().utf8_chunks() {
            folded.push_str(chunk.valid());
            for byte in chunk.invalid() {
                let _ = write!(folded, "\u{fffd}{byte:02X}");
            }
        }
        folded
    }
}

/// The path's components, folded. `C:\` and `\\?\C:\` are the same.
fn parts(path: &Path) -> Vec<String> {
    path.components()
        .filter(|part| !matches!(part, Component::CurDir))
        .map(|part| match part {
            #[cfg(windows)]
            Component::Prefix(prefix) => {
                use std::path::Prefix;
                match prefix.kind() {
                    Prefix::Disk(drive) | Prefix::VerbatimDisk(drive) => {
                        format!("{}:", drive.to_ascii_uppercase() as char)
                    }
                    Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share) => {
                        format!(r"\\{}\{}", fold(server), fold(share))
                    }
                    _ => fold(part.as_os_str()),
                }
            }
            _ => fold(part.as_os_str()),
        })
        .collect()
}

pub(crate) fn same(a: &Path, b: &Path) -> bool {
    parts(a) == parts(b)
}

/// What is left of `path` below `base`; empty when they are the same folder.
pub(crate) fn below(base: &Path, path: &Path) -> Option<PathBuf> {
    let base = parts(base);
    let rest = parts(path);
    rest.starts_with(&base).then(|| {
        path.components()
            .filter(|part| !matches!(part, Component::CurDir))
            .skip(base.len())
            .collect()
    })
}

/// One text for every way to write the same path: no trailing separator, and no case on Windows.
pub(crate) fn key(path: &Path) -> String {
    let mut key = String::new();
    for part in parts(path) {
        if part == std::path::MAIN_SEPARATOR_STR {
            key.push_str(&part);
        } else {
            if !key.is_empty() && !key.ends_with(std::path::MAIN_SEPARATOR) {
                key.push(std::path::MAIN_SEPARATOR);
            }
            key.push_str(&part);
        }
    }
    key
}

/// `path` with links, junctions and `subst` drives followed in the part of it that exists.
pub(crate) fn resolved(path: &Path) -> PathBuf {
    for ancestor in path.ancestors() {
        if let Ok(real) = fs::canonicalize(ancestor) {
            return match below(ancestor, path) {
                Some(rest) if !rest.as_os_str().is_empty() => real.join(rest),
                _ => real,
            };
        }
    }
    path.to_path_buf()
}

/// Whether `path` is in `folder` and not `folder` itself.
pub(crate) fn inside(folder: &Path, path: &Path) -> bool {
    below(folder, path).is_some_and(|rest| !rest.as_os_str().is_empty())
}

/// Whether `path` is `folder` or in it, by whichever name of theirs that shows:
/// one drive can have two letters, and one share two names.
pub(crate) fn holds(folder: &Path, path: &Path) -> bool {
    below(folder, path).is_some() || below(&resolved(folder), &resolved(path)).is_some()
}

/// Paths in JSON: text when the path is Unicode, else its raw units, so that no
/// name a file system allows can keep a clean-up out of the record.
pub(crate) mod text {
    use std::path::{Path, PathBuf};

    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    #[derive(Serialize, Deserialize)]
    #[serde(untagged)]
    enum Written {
        Text(String),
        #[cfg_attr(windows, allow(dead_code))]
        Bytes {
            bytes: Vec<u8>,
        },
        #[cfg_attr(not(windows), allow(dead_code))]
        Units {
            units: Vec<u16>,
        },
    }

    fn write(path: &Path) -> Written {
        if let Some(text) = path.to_str() {
            return Written::Text(text.to_owned());
        }
        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStrExt;
            Written::Units {
                units: path.as_os_str().encode_wide().collect(),
            }
        }
        #[cfg(not(windows))]
        {
            use std::os::unix::ffi::OsStrExt;
            Written::Bytes {
                bytes: path.as_os_str().as_bytes().to_vec(),
            }
        }
    }

    fn read<E: serde::de::Error>(written: Written) -> Result<PathBuf, E> {
        match written {
            Written::Text(text) => Ok(text.into()),
            #[cfg(windows)]
            Written::Units { units } => {
                use std::os::windows::ffi::OsStringExt;
                Ok(std::ffi::OsString::from_wide(&units).into())
            }
            #[cfg(not(windows))]
            Written::Bytes { bytes } => {
                use std::os::unix::ffi::OsStringExt;
                Ok(std::ffi::OsString::from_vec(bytes).into())
            }
            #[allow(unreachable_patterns)]
            _ => Err(E::custom("a path written by another system")),
        }
    }

    pub(crate) fn serialize<S: Serializer>(path: &Path, to: S) -> Result<S::Ok, S::Error> {
        write(path).serialize(to)
    }

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<PathBuf, D::Error> {
        read(Written::deserialize(from)?)
    }

    pub(crate) mod list {
        use super::*;

        pub(crate) fn serialize<S: Serializer>(
            paths: &[PathBuf],
            to: S,
        ) -> Result<S::Ok, S::Error> {
            to.collect_seq(paths.iter().map(|path| write(path)))
        }

        pub(crate) fn deserialize<'de, D: Deserializer<'de>>(
            from: D,
        ) -> Result<Vec<PathBuf>, D::Error> {
            Vec::<Written>::deserialize(from)?
                .into_iter()
                .map(read)
                .collect()
        }
    }

    pub(crate) mod option {
        use super::*;

        pub(crate) fn serialize<S: Serializer>(
            path: &Option<PathBuf>,
            to: S,
        ) -> Result<S::Ok, S::Error> {
            path.as_deref().map(write).serialize(to)
        }

        pub(crate) fn deserialize<'de, D: Deserializer<'de>>(
            from: D,
        ) -> Result<Option<PathBuf>, D::Error> {
            Option::<Written>::deserialize(from)?.map(read).transpose()
        }
    }
}
