//! Which files are copies of each other.

use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    path::Path,
};

use rayon::prelude::*;

use crate::{
    MatchLevel, MediaInfo,
    fingerprint::{COLOUR_SIDE, Cancel, Fingerprint, SIDE},
};

mod detail;
#[cfg(test)]
mod tests;

pub(crate) use detail::{same_clip, same_picture};

/// Videos whose lengths differ by more are not compared. Re-saving moves the end
/// by a frame of picture and a few of sound.
pub(crate) const LENGTHS_APART_MS: u64 = 250;

/// Two videos to compare, and the length whose parts are the moments to look at.
pub(crate) struct LengthPair {
    /// The lower and the higher of the two numbers they came with.
    pub(crate) a: usize,
    pub(crate) b: usize,
    pub(crate) length_ms: u64,
}

/// The videos of about one length, out of `lengths` (milliseconds, number) in order.
///
/// A video is read once for every `length_ms` it is in a pair with, so pairs share them:
/// one stands for all lengths up to a tenth above it.
pub(crate) fn about_as_long(lengths: &[(u64, usize)]) -> Vec<LengthPair> {
    let mut pairs = Vec::new();
    let mut shared = 0;
    for (n, &(ms, i)) in lengths.iter().enumerate() {
        if ms > shared + shared / 10 {
            shared = ms;
        }
        let near = lengths[n + 1..]
            .iter()
            .take_while(|other| other.0 - ms <= LENGTHS_APART_MS);
        // Without a length there are no moments to look at.
        pairs.extend(near.filter(|_| ms > 0).map(|&(_, j)| LengthPair {
            a: i.min(j),
            b: i.max(j),
            length_ms: shared,
        }));
    }
    pairs
}

/// Each video of `pairs` with each length it is to be read for, once.
pub(crate) fn readings(pairs: &[LengthPair]) -> Vec<(usize, u64)> {
    let both = pairs
        .iter()
        .flat_map(|p| [(p.a, p.length_ms), (p.b, p.length_ms)]);
    let mut readings: Vec<_> = both.collect();
    readings.sort_unstable();
    readings.dedup();
    readings
}

/// The most copies of one picture that are looked for by looks: of its size, and smaller.
pub(crate) const MOST_COPIES: usize = 12;

/// A BLAKE3 hash of the whole file.
pub fn content_hash(path: &Path) -> std::io::Result<[u8; 32]> {
    content_hash_or_stop(path, &Cancel::default())
}

pub(crate) fn content_hash_or_stop(path: &Path, cancel: &Cancel) -> io::Result<[u8; 32]> {
    let mut file = File::open(path)?;
    let mut hasher = blake3::Hasher::new();
    let mut buffer = vec![0; 1 << 18];
    loop {
        if cancel.is_set() {
            return Err(io::Error::other("cancelled"));
        }
        match file.read(&mut buffer) {
            Ok(0) => return Ok(*hasher.finalize().as_bytes()),
            Ok(n) => {
                hasher.update(&buffer[..n]);
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
}

const PIECE: usize = 1 << 16;

/// Files this large are told apart by [`pieces_hash`] before they are read whole.
pub(crate) const PIECES_FROM: u64 = 1 << 20;

/// A hash of the start, the middle and the end of a file of at least [`PIECES_FROM`] bytes.
pub(crate) fn pieces_hash(path: &Path) -> io::Result<[u8; 32]> {
    let mut file = File::open(path)?;
    let length = file.metadata()?.len();
    let mut hasher = blake3::Hasher::new();
    let mut piece = vec![0; PIECE];
    let last = length.saturating_sub(PIECE as u64);
    for at in [0, last / 2, last] {
        file.seek(SeekFrom::Start(at))?;
        file.read_exact(&mut piece)?;
        hasher.update(&piece);
    }
    Ok(*hasher.finalize().as_bytes())
}

/// Hashes further apart than this are not looked at.
const HASHES_APART: u32 = 11;

/// The most look-alikes noted for one picture. Only a folder with thousands of frames of
/// one still scene has more, and all pairs of those would fill the memory.
const MOST_ALIKE: usize = 200;

/// The pairs of pictures that look the same, or `Similar` if `level` goes that far, each
/// once and in order. Says nothing about when they were taken.
///
/// A hash is cut into four 16-bit bands. Two hashes at most 11 bits apart have a band
/// at most 2 bits apart, so looking up each band with every set of 2 bits flipped
/// finds all such pairs, and touches a tiny part of the others.
pub(crate) fn candidates(
    prints: &[Option<Fingerprint>],
    level: MatchLevel,
    cancel: &Cancel,
) -> Vec<(usize, usize, MatchLevel)> {
    let band = |hash: u64, n: usize| (hash >> (16 * n)) as u16;
    let mut flips: Vec<u16> = vec![0];
    for a in 0..16 {
        flips.push(1 << a);
        flips.extend((0..a).map(|b| 1 << a | 1 << b));
    }
    let tables: Vec<Vec<Vec<u32>>> = (0..4)
        .map(|n| {
            let mut table = vec![Vec::new(); 1 << 16];
            for (i, print) in prints.iter().enumerate() {
                if let Some(print) = print {
                    table[usize::from(band(print.hash, n))].push(i as u32);
                }
            }
            table
        })
        .collect();
    prints
        .par_iter()
        .enumerate()
        .flat_map_iter(|(i, print)| {
            let Some(a) = print.as_ref().filter(|_| !cancel.is_set()) else {
                return Vec::new();
            };
            let (mut same, mut near) = (Vec::new(), Vec::new());
            for (n, table) in tables.iter().enumerate() {
                for flip in &flips {
                    let bucket = &table[usize::from(band(a.hash, n) ^ flip)];
                    let after = bucket.partition_point(|&j| j as usize <= i);
                    for &j in &bucket[after..] {
                        let Some(b) = &prints[j as usize] else {
                            continue;
                        };
                        let apart = a.hash ^ b.hash;
                        // Found by an earlier band already.
                        let seen = (0..n).any(|m| band(apart, m).count_ones() <= 2);
                        if apart.count_ones() > HASHES_APART || seen {
                            continue;
                        }
                        let j = j as usize;
                        if same_look(a, b) {
                            same.push((distance(a, b), j));
                        } else if level == MatchLevel::Similar
                            && near.len() < MOST_ALIKE
                            && similar(a, b)
                        {
                            near.push((i, j, MatchLevel::Similar));
                        }
                    }
                }
            }
            same.sort_unstable();
            same.truncate(MOST_ALIKE);
            near.extend(same.into_iter().map(|(_, j)| (i, j, MatchLevel::Resaved)));
            near.sort_unstable();
            near
        })
        .collect()
}

/// Whether two pictures have the same proportions, give or take `slack` parts.
fn same_shape(a: &Fingerprint, b: &Fingerprint, slack: f32) -> bool {
    (a.aspect / b.aspect).ln().abs() <= slack
}

/// Whether two photos say that they were taken at different times. A re-save can lose
/// the part below a second, so a whole second also stands for any moment in it.
pub(crate) fn two_shots(a: &MediaInfo, b: &MediaInfo) -> bool {
    let whole = |ms: i64| ms.rem_euclid(1000) == 0;
    match (a.taken_ms, b.taken_ms) {
        (Some(a), Some(b)) => {
            let one_second = a.div_euclid(1000) == b.div_euclid(1000);
            a != b && !((whole(a) || whole(b)) && one_second)
        }
        _ => false,
    }
}

/// The same for videos. Programs that export a video write the day of the export, and
/// not which camera filmed it: such a date says nothing beside one with a camera.
pub(crate) fn two_takes(a: &MediaInfo, b: &MediaInfo) -> bool {
    a.has_camera == b.has_camera && two_shots(a, b)
}

/// How different two pictures look: the sum of all differences in brightness.
pub(crate) fn distance(a: &Fingerprint, b: &Fingerprint) -> u32 {
    a.gray
        .iter()
        .zip(&b.gray)
        .map(|(&a, &b)| u32::from(a.abs_diff(b)))
        .sum()
}

/// How alike two photos are, or `None` when they are different pictures.
///
/// `Resaved` must be safe to act on without a person looking: two shots of a
/// burst are at most `Similar`, also when their metadata was stripped.
/// Different [`MediaInfo::taken_ms`] on both sides means two shots.
///
/// 64 x 64 samples cannot show a changed digit or a closed eye. A scan therefore
/// takes `Resaved` from here as a proposal, and compares the pictures again in
/// detail before it says so itself.
pub fn compare_photos(
    a: (&Fingerprint, &MediaInfo),
    b: (&Fingerprint, &MediaInfo),
) -> Option<MatchLevel> {
    compare(a, b, two_shots(a.1, b.1))
}

/// The same place an hour later is another picture, not a second try.
const SECOND_TRY_MS: u64 = 3_600_000;

fn compare(
    a: (&Fingerprint, &MediaInfo),
    b: (&Fingerprint, &MediaInfo),
    two_shots: bool,
) -> Option<MatchLevel> {
    let look = if same_look(a.0, b.0) {
        MatchLevel::Resaved
    } else if similar(a.0, b.0) {
        MatchLevel::Similar
    } else {
        return None;
    };
    with_times(look, a.1, b.1, two_shots)
}

/// What is left of a `look` once the times are known.
pub(crate) fn with_times(
    look: MatchLevel,
    a: &MediaInfo,
    b: &MediaInfo,
    two_shots: bool,
) -> Option<MatchLevel> {
    let long_between = matches!(
        (a.taken_ms, b.taken_ms),
        (Some(a), Some(b)) if a.abs_diff(b) > SECOND_TRY_MS
    );
    match look {
        MatchLevel::Similar if two_shots && long_between => None,
        _ if two_shots => Some(MatchLevel::Similar),
        _ => Some(look),
    }
}

fn same_look(a: &Fingerprint, b: &Fingerprint) -> bool {
    if !same_shape(a, b, 0.02) {
        return false;
    }
    let apart = |a: &[u8], b: &[u8]| {
        a.iter()
            .zip(b)
            .map(|(&a, &b)| a.abs_diff(b))
            .max()
            .unwrap_or(0)
    };
    let samples = (SIDE * SIDE) as u32;
    distance(a, b) <= samples * 4
        && apart(&a.gray, &b.gray) <= 24
        && apart(&a.colour, &b.colour) <= 8
}

/// Whether two pictures show one scene: much the same once one is moved a little.
fn similar(a: &Fingerprint, b: &Fingerprint) -> bool {
    const HALF: usize = SIDE / 2;
    const REACH: i32 = 3;
    if !same_shape(a, b, 0.02) {
        return false;
    }
    let colour = a.colour.iter().zip(&b.colour);
    let colour_apart: u32 = colour.map(|(&a, &b)| u32::from(a.abs_diff(b))).sum();
    if colour_apart > (COLOUR_SIDE * COLOUR_SIDE * 2) as u32 * 8 {
        return false;
    }
    let halved = |print: &Fingerprint| -> Vec<f32> {
        (0..HALF * HALF)
            .map(|i| {
                let (x, y) = (i % HALF * 2, i / HALF * 2);
                let at = |x: usize, y: usize| f32::from(print.gray[y * SIDE + x]);
                (at(x, y) + at(x + 1, y) + at(x, y + 1) + at(x + 1, y + 1)) / 4.0
            })
            .collect()
    };
    let (a, b) = (halved(a), halved(b));
    let mut best = 0f32;
    for dy in -REACH..=REACH {
        for dx in -REACH..=REACH {
            let mut sums = [0f32; 5];
            let mut n = 0f32;
            for y in dy.max(0)..(HALF as i32 + dy.min(0)) {
                for x in dx.max(0)..(HALF as i32 + dx.min(0)) {
                    let p = a[y as usize * HALF + x as usize] - 128.0;
                    let q = b[(y - dy) as usize * HALF + (x - dx) as usize] - 128.0;
                    for (sum, v) in sums.iter_mut().zip([p, q, p * p, q * q, p * q]) {
                        *sum += v;
                    }
                    n += 1.0;
                }
            }
            let [p, q, pp, qq, pq] = sums.map(|s| s / n);
            let (var_p, var_q) = (pp - p * p, qq - q * q);
            // Too flat to tell scenes apart.
            if var_p.min(var_q) > 36.0 && (p - q).abs() < 24.0 {
                best = best.max((pq - p * q) / (var_p * var_q).sqrt());
            }
        }
    }
    best >= 0.92
}

/// The frames of two videos to compare: of each place, the middle one of the first video
/// and the one nearest to it of the second, which may be a frame or two off.
pub(crate) fn matching_frames(
    a: &[Vec<Fingerprint>],
    b: &[Vec<Fingerprint>],
) -> (Vec<Fingerprint>, Vec<Fingerprint>) {
    a.iter()
        .zip(b)
        .filter_map(|(a, b)| {
            let frame = a.get(a.len() / 2)?;
            // By the place that differs most: one codec makes every frame a little darker, and
            // that adds up to more than a small thing somewhere else.
            let nearest = b.iter().min_by_key(|other| {
                let gray = frame.gray.iter().zip(&other.gray);
                gray.map(|(&a, &b)| a.abs_diff(b)).max()
            })?;
            Some((frame.clone(), nearest.clone()))
        })
        .unzip()
}

/// As [`compare_photos`], over the frames of two videos of about the same length.
pub fn compare_videos(
    a: (&[Fingerprint], &MediaInfo),
    b: (&[Fingerprint], &MediaInfo),
) -> Option<MatchLevel> {
    if a.0.is_empty() || a.0.len() != b.0.len() {
        return None;
    }
    // The loosest frame decides.
    a.0.iter()
        .zip(b.0)
        .map(|(x, y)| compare((x, a.1), (y, b.1), two_takes(a.1, b.1)))
        .collect::<Option<Vec<_>>>()?
        .into_iter()
        .max()
}
