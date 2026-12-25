use std::{fs, path::Path, time::Instant};

use image::{ImageFormat, Rgb, RgbImage, codecs::jpeg::JpegEncoder, imageops::FilterType};

use super::*;

/// Rings, stripes and dots that depend on `seed`, so that no two look alike.
fn picture(seed: u32, width: u32, height: u32) -> RgbImage {
    let number = |i: u32| {
        let mixed = (seed * 7919 + i * 104_729 + 1).wrapping_mul(2_654_435_761);
        (mixed >> 8) as f32 / (1 << 24) as f32
    };
    let dots: Vec<[f32; 6]> = (0..18)
        .map(|n| std::array::from_fn(|k| number(n * 6 + k as u32)))
        .collect();
    RgbImage::from_fn(width, height, |x, y| {
        let (u, v) = (
            (x as f32 + 0.5) / width as f32,
            (y as f32 + 0.5) / height as f32,
        );
        let wave = |k: u32| {
            let (a, b) = (number(200 + k) * 9.0, number(210 + k) * 9.0);
            0.5 + 0.25 * (u * a + v * b + k as f32).sin() + 0.1 * (u * a * 9.0 - v * b * 7.0).sin()
        };
        let mut colour = [wave(0), wave(1), wave(2)];
        for [cx, cy, r, red, green, blue] in &dots {
            let edge = ((0.03 + r * 0.1 - (u - cx).hypot(v - cy)) / 0.006 + 0.5).clamp(0.0, 1.0);
            for (c, fill) in colour.iter_mut().zip([red, green, blue]) {
                *c += (fill - *c) * edge;
            }
        }
        Rgb(colour.map(|c| (c.clamp(0.0, 1.0) * 255.0) as u8))
    })
}

fn jpeg(image: &RgbImage, quality: u8) -> Vec<u8> {
    let mut bytes = Vec::new();
    JpegEncoder::new_with_quality(&mut bytes, quality)
        .encode_image(image)
        .expect("a picture can be written as JPEG");
    bytes
}

fn png(image: &RgbImage) -> Vec<u8> {
    let mut bytes = io::Cursor::new(Vec::new());
    image
        .write_to(&mut bytes, ImageFormat::Png)
        .expect("a picture can be written as PNG");
    bytes.into_inner()
}

/// `jpeg` with the second it was taken at, as a camera writes it.
fn taken_at(jpeg: &[u8], second: u32) -> Vec<u8> {
    let mut tiff = b"II*\0\x08\0\0\0".to_vec();
    for (tag, kind, count, value) in [(0x8769u16, 4u16, 1u32, 26u32), (0x9003, 2, 20, 44)] {
        tiff.extend(1u16.to_le_bytes());
        tiff.extend(tag.to_le_bytes());
        tiff.extend(kind.to_le_bytes());
        tiff.extend(count.to_le_bytes());
        tiff.extend(value.to_le_bytes());
        tiff.extend(0u32.to_le_bytes());
    }
    tiff.extend(format!("2024:05:01 12:00:{second:02}\0").bytes());
    let mut bytes = jpeg[..2].to_vec();
    bytes.extend([0xFF, 0xE1, 0, tiff.len() as u8 + 8]);
    bytes.extend(b"Exif\0\0");
    bytes.extend(tiff);
    bytes.extend(&jpeg[2..]);
    bytes
}

struct Folder(tempfile::TempDir);

impl Folder {
    fn new() -> Self {
        Self(tempfile::tempdir().expect("a temporary folder can be made"))
    }

    fn put(&self, name: &str, bytes: &[u8]) {
        fs::write(self.path().join(name), bytes).expect("the test can write a file");
    }

    fn path(&self) -> &Path {
        self.0.path()
    }

    fn options(&self, level: MatchLevel) -> ScanOptions {
        ScanOptions {
            root: self.path().to_path_buf(),
            level,
            photos: true,
            videos: true,
            subfolders: true,
            skip_live_clips: false,
            exclude: Vec::new(),
            exclude_names: Vec::new(),
        }
    }

    fn scan(&self, level: MatchLevel) -> ScanReport {
        run_scan(&self.options(level), &Progress::new()).expect("the folder can be scanned")
    }
}

fn groups(report: &ScanReport) -> Vec<(MatchLevel, Vec<String>)> {
    report
        .groups
        .iter()
        .map(|g| {
            let names = g.files.iter().map(|&i| report.files[i].name()).collect();
            (g.level, names)
        })
        .collect()
}

fn group(level: MatchLevel, names: &[&str]) -> (MatchLevel, Vec<String>) {
    (level, names.iter().map(|n| (*n).to_owned()).collect())
}

/// A second shot beside a picture and its re-save leaves their group as it is, until
/// similar pictures are asked for.
#[test]
fn a_burst_shot_joins_only_when_asked_for() {
    let folder = Folder::new();
    let wide = picture(1, 660, 480);
    let shot = |x| image::imageops::crop_imm(&wide, x, 0, 640, 480).to_image();
    let smaller = image::imageops::resize(&shot(0), 480, 360, FilterType::Triangle);
    folder.put("a.jpg", &jpeg(&shot(0), 92));
    folder.put("a small.jpg", &jpeg(&smaller, 85));
    folder.put("b.jpg", &jpeg(&shot(8), 92));
    folder.put("c.jpg", &jpeg(&picture(2, 640, 480), 92));

    let report = folder.scan(MatchLevel::Resaved);
    assert_eq!(
        groups(&report),
        [group(MatchLevel::Resaved, &["a small.jpg", "a.jpg"])]
    );
    assert_eq!((report.scanned, report.files.len()), (4, 2));
    let report = folder.scan(MatchLevel::Similar);
    assert_eq!(
        groups(&report),
        [group(
            MatchLevel::Similar,
            &["a small.jpg", "a.jpg", "b.jpg"]
        )]
    );
}

/// The best copy lost its time, and two others say they are two shots: nobody can tell
/// which of them it was made from.
#[test]
fn a_copy_of_either_of_two_shots_is_left_alone() {
    let folder = Folder::new();
    let image = picture(3, 640, 480);
    folder.put("lost.png", &png(&image));
    folder.put("one.jpg", &taken_at(&jpeg(&image, 90), 1));
    folder.put("two.jpg", &taken_at(&jpeg(&image, 85), 2));
    assert_eq!(groups(&folder.scan(MatchLevel::Resaved)), []);
    folder.put("two again.jpg", &taken_at(&jpeg(&image, 80), 2));
    assert_eq!(
        groups(&folder.scan(MatchLevel::Resaved)),
        [group(MatchLevel::Resaved, &["two again.jpg", "two.jpg"])]
    );
    assert_eq!(
        groups(&folder.scan(MatchLevel::Similar)),
        [group(
            MatchLevel::Similar,
            &["lost.png", "one.jpg", "two again.jpg", "two.jpg"]
        )]
    );
}

/// However many threads there are, and in whatever order they finish.
#[test]
fn every_run_finds_the_same() {
    let folder = Folder::new();
    for seed in 0..4 {
        let image = picture(seed, 480, 360);
        folder.put(&format!("{seed}.png"), &png(&image));
        folder.put(&format!("{seed} (1).png"), &png(&image));
        folder.put(&format!("{seed}.jpg"), &jpeg(&image, 88));
        folder.put(&format!("{seed} rough.jpg"), &jpeg(&image, 60));
    }
    let first = folder.scan(MatchLevel::Similar);
    assert_eq!(first.groups.len(), 4);
    for threads in [1, 7] {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .expect("threads can be started");
        assert_eq!(pool.install(|| folder.scan(MatchLevel::Similar)), first);
    }
}

#[test]
fn damaged_and_odd_files_are_mentioned_and_the_rest_is_found() {
    let folder = Folder::new();
    let good = png(&picture(5, 480, 360));
    folder.put("good.png", &good);
    folder.put("good (1).png", &good);
    folder.put("good.jpg", &jpeg(&picture(5, 480, 360), 88));
    folder.put("cut.png", &good[..good.len() / 2]);
    folder.put("not a picture.jpg", b"hello");
    // Damaged, but copies of each other all the same.
    folder.put("bad.jpg", b"these bytes are no picture");
    folder.put("bad (1).jpg", b"these bytes are no picture");
    // 60000 x 60000 pixels in a few bytes.
    let mut bomb = png(&RgbImage::new(1, 1));
    bomb[16..24].copy_from_slice(&[0, 0, 0xEA, 0x60, 0, 0, 0xEA, 0x60]);
    folder.put("bomb.png", &bomb);

    let report = folder.scan(MatchLevel::Resaved);
    assert_eq!(
        groups(&report),
        [
            group(MatchLevel::Identical, &["bad (1).jpg", "bad.jpg"]),
            group(
                MatchLevel::Resaved,
                &["good (1).png", "good.jpg", "good.png"]
            ),
        ]
    );
    let skipped: Vec<_> = report
        .skipped
        .iter()
        .map(|s| s.path.file_name().unwrap_or_default().to_string_lossy())
        .collect();
    assert_eq!(skipped, ["cut.png", "not a picture.jpg"]);
}

/// The report never holds a file that is not as it was listed.
#[test]
fn files_that_change_during_the_scan_are_left_out() {
    let folder = Folder::new();
    let image = png(&picture(6, 320, 240));
    for name in ["a.png", "b.png", "c.png", "d.png"] {
        folder.put(name, &image);
    }
    let options = folder.options(MatchLevel::Identical);
    let progress = Progress::new();
    let listing = scan::list_media(&options, &progress).expect("the folder can be read");
    let mut files = listing.files;
    files.sort_by(|a, b| a.rel.cmp(&b.rel));
    let scan = Scan {
        infos: files.iter().map(|_| OnceLock::new()).collect(),
        meter: Meter::new(files.len(), &progress),
        cancel: Cancel::of(&progress),
        skipped: Mutex::default(),
        files,
        progress: &progress,
        find_ffmpeg: || None,
    };
    fs::remove_file(folder.path().join("b.png")).expect("the test can delete a file");
    folder.put("c.png", b"edited");
    let sets = scan.identical(&[0, 1, 2, 3]).expect("it was not cancelled");
    assert_eq!(sets, [vec![0, 3]]);
    let all = Group {
        level: MatchLevel::Identical,
        files: vec![0, 1, 2, 3],
    };
    let report = scan
        .report(&options, vec![all], false)
        .expect("it was not cancelled");
    assert_eq!(
        groups(&report),
        [group(MatchLevel::Identical, &["a.png", "d.png"])]
    );
    assert_eq!(report.skipped.len(), 2);
}

#[test]
fn cancelling_stops_in_the_middle_of_a_picture() {
    let folder = Folder::new();
    for seed in 0..3 {
        folder.put(&format!("{seed}.png"), &png(&picture(seed, 3000, 2000)));
    }
    let progress = Progress::new();
    let options = folder.options(MatchLevel::Similar);
    // Threads of its own: other tests keep the shared ones busy.
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(2)
        .build()
        .expect("threads can be started");
    std::thread::scope(|scope| {
        let running = scope.spawn(|| pool.install(|| run_scan(&options, &progress)));
        while progress.snapshot().stage < Stage::Photos && !running.is_finished() {
            std::thread::yield_now();
        }
        let asked = Instant::now();
        progress.cancel();
        let result = running.join().expect("the scan does not panic");
        assert!(matches!(result, Err(ScanError::Cancelled)), "{result:?}");
        // Mostly far less; machines that run tests can be busy.
        assert!(
            asked.elapsed().as_secs_f32() < 3.0,
            "took {:?}",
            asked.elapsed()
        );
    });
}

#[test]
fn videos_ask_for_ffmpeg_only_when_it_would_help() {
    /// The least an MP4 needs to say how long it is.
    fn mp4(milliseconds: u32, filling: u8) -> Vec<u8> {
        let part = |name: &[u8], body: &[u8]| {
            let mut part = (body.len() as u32 + 8).to_be_bytes().to_vec();
            part.extend(name);
            part.extend(body);
            part
        };
        let mut header = vec![0; 100];
        header[12..16].copy_from_slice(&1000u32.to_be_bytes());
        header[16..20].copy_from_slice(&milliseconds.to_be_bytes());
        let mut file = part(b"ftyp", b"isom\0\0\0\0isom");
        file.extend(part(b"moov", &part(b"mvhd", &header)));
        file.extend(part(b"mdat", &vec![filling; 50 + usize::from(filling)]));
        file
    }
    let need = |files: &[(&str, Vec<u8>)], level| {
        let folder = Folder::new();
        for (name, bytes) in files {
            folder.put(name, bytes);
        }
        run(&folder.options(level), &Progress::new(), || None)
            .expect("the folder can be scanned")
            .videos_need_ffmpeg
    };
    use MatchLevel::{Identical, Resaved};
    let (short, about, long) = (mp4(5_000, 1), mp4(5_040, 2), mp4(9_000, 3));
    let close = [("a.mp4", short.clone()), ("b.mp4", about)];
    assert!(need(&close, Resaved));
    assert!(!need(&close, Identical));
    assert!(!need(&[("a.mp4", short.clone()), ("b.mp4", long)], Resaved));
    // The same bytes need no look.
    assert!(!need(
        &[("a.mp4", short.clone()), ("b.mp4", short.clone())],
        Resaved
    ));
    // Nothing says how long the second one is.
    assert!(need(
        &[("a.mp4", short), ("b.flv", b"a video of a kind".to_vec())],
        Resaved
    ));
}

/// The count is of files, and the bar of work: three photos are read long before two
/// videos, but they are three of five.
#[test]
fn files_are_counted_and_work_is_shared_out() {
    static SEEN: Mutex<Option<Progress>> = Mutex::new(None);
    static AT_VIDEOS: Mutex<Option<Snapshot>> = Mutex::new(None);
    let folder = Folder::new();
    let photo = jpeg(&picture(1, 640, 480), 90);
    folder.put("a.jpg", &photo);
    folder.put("a (1).jpg", &photo);
    folder.put("b.jpg", &jpeg(&picture(2, 640, 480), 90));
    folder.put("a.mp4", b"not a video");
    folder.put("b.mp4", b"not a video either");
    let progress = Progress::new();
    *SEEN.lock().unwrap() = Some(progress.clone());
    let look = || {
        *AT_VIDEOS.lock().unwrap() = SEEN.lock().unwrap().as_ref().map(Progress::snapshot);
        None
    };
    run(&folder.options(MatchLevel::Resaved), &progress, look).expect("it can be scanned");
    let then = AT_VIDEOS
        .lock()
        .unwrap()
        .take()
        .expect("videos were looked at");
    assert_eq!((then.done, then.total, then.groups.len()), (3, 5, 1));
    assert!(then.share > 0.0 && then.share < 0.1, "{}", then.share);
    let end = progress.snapshot();
    assert_eq!((end.done, end.share), (5, 1.0));
}

/// Films of a moving picture, and what people do to them.
#[test]
fn videos_match_when_saved_again_and_not_when_changed() {
    let Some(ffmpeg) = Ffmpeg::find() else {
        eprintln!("not checked: ffmpeg is not installed");
        return;
    };
    let folder = Folder::new();
    let work = Folder::new();
    work.put("wide.png", &png(&picture(7, 1000, 420)));
    let wide = work.path().join("wide.png");
    let make = |input: &[&str], output: &[&str], name: &str| {
        let made = std::process::Command::new(&ffmpeg.ffmpeg)
            .args(["-nostdin", "-v", "error"])
            .args(input)
            .args(output)
            .arg(folder.path().join(name))
            .status()
            .expect("ffmpeg runs");
        assert!(made.success(), "ffmpeg could not make {name}");
        folder.path().join(name).to_string_lossy().into_owned()
    };
    let speech = "sine=f=300:d=4,volume='0.1+0.9*abs(sin(2.7*t)*cos(1.1*t))':eval=frame";
    let song = "sine=f=500:d=4,volume='0.1+0.9*abs(cos(3.9*t))':eval=frame";
    let film = |start: &str, sound: &str, name: &str| {
        let wide = wide.to_string_lossy();
        let pan = format!("crop=640:360:x=(t+{start})*70:y=30");
        let image = ["-loop", "1", "-framerate", "15", "-t", "4", "-i", &wide];
        let input = [&image[..], &["-f", "lavfi", "-i", sound]].concat();
        let output = ["-vf", &pan, "-c:v", "mpeg4", "-q:v", "3", "-c:a", "aac"];
        make(&input, &output, name)
    };
    let first = film("0", speech, "1 film.mp4");
    make(
        &["-i", &first],
        &["-vf", "scale=480:270", "-c:v", "mpeg4", "-q:v", "5"],
        "1 smaller.mkv",
    );
    // The same pan started a little later, the same film with music, and without sound.
    film("0.4", speech, "2 later.mp4");
    let copy = ["-map", "0:v", "-c:v", "copy", "-c:a", "aac"];
    make(
        &["-i", &first, "-f", "lavfi", "-i", song],
        &[&copy[..], &["-map", "1:a"]].concat(),
        "3 music.mp4",
    );
    make(&["-i", &first], &["-an", "-c:v", "copy"], "4 mute.mp4");

    let report = folder.scan(MatchLevel::Resaved);
    assert!(!report.videos_need_ffmpeg);
    assert_eq!(
        groups(&report),
        [group(MatchLevel::Resaved, &["1 film.mp4", "1 smaller.mkv"])]
    );
}
