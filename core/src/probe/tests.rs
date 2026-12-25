//! `samples/` holds real files, made as small as the encoders go with Pillow,
//! ImageMagick and ffmpeg: pictures of 48 by 32 and videos of 64 by 48, before
//! any turning or stretching.

use std::{
    io::{Cursor, Read},
    path::PathBuf,
    time::{Duration, Instant},
};

use super::*;

/// 1 May 2019, 12:34:56.
const TAKEN: i64 = 1_556_714_096_000;

fn sample(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("src/probe/samples")
        .join(name)
}

fn samples() -> Vec<PathBuf> {
    let folder = std::fs::read_dir(sample("")).unwrap();
    let mut paths: Vec<_> = folder.map(|entry| entry.unwrap().path()).collect();
    paths.sort();
    assert!(paths.len() > 20);
    paths
}

fn probed(name: &str) -> MediaInfo {
    let path = sample(name);
    probe(&path, Format::of(&path).unwrap()).unwrap()
}

fn probe_bytes(bytes: Vec<u8>) -> MediaInfo {
    let len = bytes.len() as u64;
    probe_source(Source::new(Cursor::new(bytes), len)).unwrap()
}

fn sized(width: u32, height: u32) -> MediaInfo {
    MediaInfo {
        width: Some(width),
        height: Some(height),
        ..MediaInfo::default()
    }
}

/// A photo with every note, taken with the camera held upright.
fn noted(width: u32, height: u32) -> MediaInfo {
    MediaInfo {
        taken_ms: Some(TAKEN + 250),
        has_camera: true,
        has_location: true,
        ..sized(width, height)
    }
}

fn video(width: u32, height: u32, duration_ms: u64, taken_ms: Option<i64>) -> MediaInfo {
    MediaInfo {
        duration_ms: Some(duration_ms),
        taken_ms,
        ..sized(width, height)
    }
}

#[test]
fn photos_give_their_size_as_shown_and_their_notes() {
    for name in [
        "plain.jpg",
        "lossy.webp",
        "lossless.webp",
        "small.gif",
        "small.bmp",
        "os2.bmp",
        "big.tif",
    ] {
        assert_eq!(probed(name), sized(48, 32), "{name}");
    }
    for name in [
        "turned.jpg",
        "turned.png",
        "turned.webp",
        "turned.heic",
        "turned.avif",
    ] {
        assert_eq!(probed(name), noted(32, 48), "{name}");
    }
    let turned = probed("turned.tif");
    assert_eq!((turned.width, turned.height), (Some(32), Some(48)));
    // HEIC stores whole blocks and crops them.
    assert_eq!(probed("odd.heic"), sized(47, 31));
}

#[test]
fn videos_give_their_size_as_shown_and_their_length() {
    let taken = Some(TAKEN);
    for (name, expected) in [
        ("clip.mp4", video(64, 48, 1500, taken)),
        ("clip.webm", video(64, 48, 1500, None)),
        ("clip.wmv", video(64, 48, 1500, None)),
        ("clip.avi", video(64, 48, 1500, None)),
        // Pixels that are not square.
        ("squeezed.mp4", video(85, 48, 1500, taken)),
        ("clip.mkv", video(85, 48, 1500, None)),
    ] {
        assert_eq!(probed(name), expected, "{name}");
    }
    // Nothing in the headers says how long these are.
    for (name, width) in [("live.webm", 64), ("clip.mts", 85), ("clip.mpg", 85)] {
        assert_eq!(probed(name), sized(width, 48), "{name}");
    }
    let fragments = probed("fragments.mp4");
    assert_eq!((fragments.width, fragments.duration_ms), (Some(64), None));
    // Apple's own note of the date, 14:34:50 at +02:00, counts over the file's.
    let expected = MediaInfo {
        has_camera: true,
        has_location: true,
        ..video(48, 64, 1500, dates::iso_ms("2018-05-01T12:34:50Z"))
    };
    assert_eq!(probed("turned.mov"), expected);
}

/// Two dates that differ mean two shots, so the day of a conversion must not pass
/// for the day of filming.
#[test]
fn the_day_of_a_conversion_is_not_when_a_video_was_taken() {
    // HandBrake, and formats that only converters write.
    for name in ["handbrake.mp4", "clip.mkv", "clip.webm", "clip.wmv"] {
        assert_eq!(probed(name).taken_ms, None, "{name}");
    }
}

/// Canon's cameras name themselves in boxes of their own when they write MP4.
#[test]
fn canon_mp4_files_name_their_camera() {
    let mut file = std::fs::read(sample("clip.mp4")).unwrap();
    assert!(!probe_bytes(file.clone()).has_camera);
    let maker = b"\0\0\0\x1Cudta\0\0\0\x14manu\0\0\0\0\x15\xC7Canon\0";
    // The last box, which grows by the camera's name.
    let moov = file.windows(4).position(|kind| kind == b"moov").unwrap() - 4;
    let len = (file.len() - moov + maker.len()) as u32;
    file[moov..moov + 4].copy_from_slice(&len.to_be_bytes());
    file.extend(maker);
    assert!(probe_bytes(file).has_camera);
}

/// A copy that says what shape its pixels have must not seem to have more of them than
/// an original that does not.
#[test]
fn a_size_is_left_open_when_pixels_may_not_be_square() {
    let after =
        |file: &[u8], name: &[u8; 4]| file.windows(4).rposition(|bytes| bytes == name).unwrap() + 4;
    // A tape, 4:3 or 16:9.
    let mut tape = std::fs::read(sample("clip.avi")).unwrap();
    let at = after(&tape, b"strf") + 8;
    tape[at..at + 2].copy_from_slice(&720u16.to_le_bytes());
    tape[at + 4..at + 6].copy_from_slice(&576u16.to_le_bytes());
    assert_eq!(probe_bytes(tape).width, None);

    // An old phone.
    let mut phone = std::fs::read(sample("clip.mp4")).unwrap();
    for at in [after(&phone, b"tkhd") + 77, after(&phone, b"avc1") + 25] {
        phone[at] = 176;
    }
    let at = after(&phone, b"tkhd") + 81;
    phone[at] = 144;
    let at = after(&phone, b"avc1") + 27;
    phone[at] = 144;
    assert_eq!(probe_bytes(phone.clone()).width, Some(176));
    let at = after(&phone, b"pasp");
    phone[at - 4..at].copy_from_slice(b"free");
    assert_eq!(probe_bytes(phone).width, None);
}

#[test]
fn a_file_cut_short_keeps_what_comes_first() {
    let bytes = std::fs::read(sample("turned.jpg")).unwrap();
    let cut = bytes[..bytes.len() - 100].to_vec();
    assert_eq!(probe_bytes(cut), noted(32, 48));
    // Within the notes: the size, which follows them, is gone.
    let cut = probe_bytes(bytes[..200].to_vec());
    assert_eq!((cut.width, cut.has_camera), (None, true));

    for name in ["squeezed.mp4", "clip.mkv", "clip.avi"] {
        let bytes = std::fs::read(sample(name)).unwrap();
        let cut = bytes[..bytes.len() - 200].to_vec();
        assert_eq!(probe_bytes(cut), probed(name), "{name}");
    }
}

#[test]
fn a_missing_file_is_an_error_and_an_empty_one_is_not() {
    assert!(probe(&sample("none.jpg"), Format::Jpeg).is_err());
    assert_eq!(probe_bytes(Vec::new()), MediaInfo::default());
}

/// Writes a little-endian TIFF directory: `values` are (tag, kind, numbers).
fn directory(at: usize, values: &[(u16, u16, &[u32])], next: u32) -> Vec<u8> {
    let mut list = (values.len() as u16).to_le_bytes().to_vec();
    let mut data: Vec<u8> = Vec::new();
    let data_at = at + 2 + values.len() * 12 + 4;
    for (tag, kind, numbers) in values {
        let bytes: Vec<u8> = match kind {
            3 => numbers
                .iter()
                .flat_map(|n| (*n as u16).to_le_bytes())
                .collect(),
            _ => numbers.iter().flat_map(|n| n.to_le_bytes()).collect(),
        };
        let count = if *kind == 5 {
            numbers.len() / 2
        } else {
            numbers.len()
        };
        list.extend(tag.to_le_bytes());
        list.extend(kind.to_le_bytes());
        list.extend((count as u32).to_le_bytes());
        if bytes.len() <= 4 {
            list.extend(&bytes);
            list.resize(list.len() + 4 - bytes.len(), 0);
        } else {
            list.extend(((data_at + data.len()) as u32).to_le_bytes());
            data.extend(&bytes);
        }
    }
    list.extend(next.to_le_bytes());
    list.extend(data);
    list
}

/// A thumbnail first, then the camera's picture, as RAW files have it.
fn raw() -> Vec<u8> {
    let mut file = b"II*\0\x08\0\0\0".to_vec();
    let main: &[(u16, u16, &[u32])] = &[
        (0x100, 3, &[160]),
        (0x101, 3, &[120]),
        (0x112, 3, &[8]),
        (0x14A, 4, &[200]),
    ];
    file.extend(directory(8, main, 0));
    file.resize(200, 0);
    let sensor: &[(u16, u16, &[u32])] = &[(0x100, 4, &[6048]), (0x101, 4, &[4024])];
    file.extend(directory(200, sensor, 0));
    file
}

/// Cameras also used to name such a file .tif. By its preview it would lose to any
/// JPEG made from it.
#[test]
fn a_photo_behind_a_preview_gives_the_size() {
    assert_eq!(probe_bytes(raw()), sized(4024, 6048));
    // Too much data for a thumbnail: the photo's size is somewhere unknown.
    let mut unknown = raw();
    unknown[200] = 0;
    unknown.resize(4_000_000, 0);
    assert_eq!(probe_bytes(unknown), MediaInfo::default());
}

#[test]
fn gps_without_a_fix_is_no_location() {
    let with_gps = |latitude: &[u32], longitude: &[u32]| {
        let mut file = b"II*\0\x08\0\0\0".to_vec();
        file.extend(directory(8, &[(0x8825, 4, &[100])], 0));
        file.resize(100, 0);
        file.extend(directory(100, &[(2, 5, latitude), (4, 5, longitude)], 0));
        probe_bytes(file).has_location
    };
    assert!(with_gps(&[27, 1, 35, 1, 0, 1], &[86, 1, 33, 1, 0, 1]));
    // Seconds left out, as some phones do.
    assert!(with_gps(
        &[51, 1, 254_903, 10_000, 0, 0],
        &[0, 1, 404, 10, 0, 0]
    ));
    assert!(!with_gps(&[0, 1, 0, 1, 0, 1], &[0, 1, 0, 1, 0, 1]));
    assert!(!with_gps(&[0, 0, 0, 0, 0, 0], &[0, 0, 0, 0, 0, 0]));
}

#[test]
fn directories_that_lead_in_circles_come_to_an_end() {
    let mut file = b"II*\0\x08\0\0\0".to_vec();
    file.extend(directory(
        8,
        &[
            (0x100, 3, &[60]),
            (0x101, 3, &[40]),
            (0x14A, 4, &[8, 8, 8, 8]),
            (0x8769, 4, &[8]),
        ],
        8,
    ));
    assert_eq!(probe_bytes(file), sized(60, 40));
}

#[test]
fn a_box_that_claims_the_world_costs_nothing() {
    let mut file = b"\0\0\0\x10ftypisom\0\0\0\0".to_vec();
    // A thousand million properties, items and keys.
    for kind in [b"moov", b"meta", b"trak", b"meta", b"ilst"] {
        file.extend([0, 0, 0, 1]);
        file.extend(kind);
        file.extend([0x7F, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]);
    }
    file.extend([0xFF; 4096]);
    assert_eq!(probe_bytes(file), MediaInfo::default());
}

struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % sides.max(1) as u64) as usize
    }
}

/// Damages `file` in one to six places, the way headers get confusing.
fn damage(file: &mut Vec<u8>, dice: &mut Dice) {
    for _ in 0..=dice.roll(6) {
        if file.len() < 16 {
            return;
        }
        // Mostly near the start, where the headers are.
        let reach = if dice.roll(3) > 0 { 2048 } else { usize::MAX };
        let at = dice.roll(file.len().min(reach) - 8);
        match dice.roll(9) {
            0 => file[at] = dice.roll(256) as u8,
            1 => file[at] ^= 1 << dice.roll(8),
            2 => {
                let numbers: [u32; 8] = [0, 1, 7, 8, 0x7FFF_FFFF, 0x8000_0000, 0xFFFF_FFF8, !0];
                let number = numbers[dice.roll(8)];
                file[at..at + 4].copy_from_slice(&number.to_be_bytes());
            }
            3 => {
                let number = dice.roll(file.len() * 2) as u32;
                file[at..at + 4].copy_from_slice(&number.to_le_bytes());
            }
            4 => file[at..at + 8].fill([0, 0xFF, 0x7F][dice.roll(3)]),
            5 => file.truncate(at + 8),
            6 => {
                let end = at + dice.roll((file.len() - at).min(64));
                file.drain(at..end);
            }
            7 => {
                let end = at + dice.roll((file.len() - at).min(512));
                let copy = file[at..end].to_vec();
                let to = dice.roll(file.len());
                file.splice(to..to, copy);
            }
            _ => {
                let from = dice.roll(file.len() - 8);
                file.copy_within(from..from + 8, at);
            }
        }
    }
}

/// Probes damaged copies of `files` until `time` is up; a panic fails the test.
fn torment(files: &[Vec<u8>], seed: u64, time: Duration) -> u64 {
    let start = Instant::now();
    let mut dice = Dice(seed);
    let mut rounds = 0;
    while start.elapsed() < time {
        for file in files {
            let mut file = file.clone();
            damage(&mut file, &mut dice);
            let started = Instant::now();
            probe_bytes(file.clone());
            let took = started.elapsed();
            if took > Duration::from_secs(2) {
                let path = std::env::temp_dir().join(format!("slow-{seed}-{rounds}"));
                std::fs::write(&path, &file).unwrap();
                panic!("{took:?} for {path:?}");
            }
            rounds += 1;
        }
    }
    rounds
}

#[test]
fn damaged_files_do_no_harm() {
    let files: Vec<_> = samples()
        .iter()
        .map(|path| std::fs::read(path).unwrap())
        .collect();
    torment(&files, 0x5EED, Duration::from_secs(3));
}

#[test]
fn random_bytes_do_no_harm() {
    let mut dice = Dice(0xD1CE);
    for path in samples() {
        // Behind a real beginning, so that they reach the parsers.
        let start = std::fs::read(&path).unwrap()[..16].to_vec();
        for _ in 0..50 {
            let mut file = start.clone();
            file.extend((0..dice.roll(4096)).map(|_| dice.roll(256) as u8));
            probe_bytes(file);
        }
    }
}

/// `DUPE_FUZZ_FILES` lists files, one a line; `DUPE_FUZZ_SECONDS` is how long to go on.
#[test]
#[ignore = "for long runs over a collection of files"]
fn damaged_files_of_a_collection_do_no_harm() {
    let list = std::env::var("DUPE_FUZZ_FILES").expect("DUPE_FUZZ_FILES names a list of files");
    let seconds = std::env::var("DUPE_FUZZ_SECONDS")
        .ok()
        .and_then(|seconds| seconds.parse().ok())
        .unwrap_or(60);
    let start_of = |path: &str| {
        let mut bytes = Vec::new();
        let file = File::open(path).ok()?;
        file.take(128 * 1024).read_to_end(&mut bytes).ok()?;
        bytes.shrink_to_fit();
        Some(bytes)
    };
    let list = std::fs::read_to_string(list).unwrap();
    let files: Vec<Vec<u8>> = list.lines().filter_map(start_of).collect();
    let rounds: u64 = std::thread::scope(|scope| {
        let threads: Vec<_> = (1..=3)
            .map(|seed| {
                let files = &files;
                scope.spawn(move || torment(files, seed * 7919, Duration::from_secs(seconds)))
            })
            .collect();
        threads
            .into_iter()
            .map(|thread| thread.join().unwrap())
            .sum()
    });
    println!("{rounds} damaged copies of {} files", files.len());
}
