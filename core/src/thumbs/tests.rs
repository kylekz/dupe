use image::{ImageFormat, Rgb, RgbImage};

use super::*;
use crate::{Format, MediaInfo};

fn file(path: PathBuf) -> MediaFile {
    let size = fs::metadata(&path).map_or(0, |m| m.len());
    MediaFile {
        rel: path.file_name().unwrap_or_default().into(),
        format: Format::of(&path).expect("a photo's or a video's name"),
        path,
        size,
        modified_ms: Some(1),
        info: MediaInfo::default(),
    }
}

fn picture(width: u32, height: u32) -> RgbImage {
    RgbImage::from_fn(width, height, |x, y| {
        Rgb([
            (x % 256) as u8,
            (y % 256) as u8,
            if x < width / 2 { 200 } else { 20 },
        ])
    })
}

fn size(path: &Path) -> (u32, u32) {
    image::image_dimensions(path).expect("a preview is a picture")
}

#[test]
fn previews_fit_and_are_made_once() {
    let folder = tempfile::tempdir().expect("a temporary folder can be made");
    let cache = folder.path().join("cache");
    let path = folder.path().join("a.png");
    picture(900, 600)
        .save_with_format(&path, ImageFormat::Png)
        .expect("a picture can be saved");
    let a = file(path);

    let small = preview(&a, 300, &cache, None).expect("a PNG can be shown");
    assert_eq!(size(&small), (300, 200));
    // Never enlarged.
    let large = preview(&a, 4000, &cache, None).expect("a PNG can be shown");
    assert_eq!(size(&large), (900, 600));
    assert_ne!(small, large);
    let seen = image::open(&small).expect("it is a picture").into_rgb8();
    assert!(seen.get_pixel(20, 20).0[2] > 150 && seen.get_pixel(280, 20).0[2] < 70);

    // Read from the cache, also when the original is gone.
    fs::remove_file(&a.path).expect("the test can delete a file");
    assert_eq!(preview(&a, 300, &cache, None), Some(small.clone()));
    // An edited file is another picture.
    let edited = MediaFile {
        modified_ms: Some(2),
        ..a
    };
    assert_eq!(preview(&edited, 300, &cache, None), None);
    let left = fs::read_dir(&cache).expect("the cache is there").count();
    assert_eq!(left, 2, "a half-made file was left");
}

#[test]
fn what_cannot_be_decoded_has_no_preview() {
    let folder = tempfile::tempdir().expect("a temporary folder can be made");
    for name in ["a.cr2", "a.jpg", "a.mp4"] {
        let path = folder.path().join(name);
        fs::write(&path, b"nothing to see").expect("the test can write a file");
        let ffmpeg = Ffmpeg::find();
        assert_eq!(
            preview(&file(path), 300, folder.path(), ffmpeg.as_ref()),
            None,
            "{name}"
        );
    }
}

#[test]
fn threads_can_ask_for_the_same_preview() {
    let folder = tempfile::tempdir().expect("a temporary folder can be made");
    let path = folder.path().join("a.jpg");
    picture(1200, 800)
        .save(&path)
        .expect("a picture can be saved");
    let a = file(path);
    let cache = folder.path().join("cache");
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| {
                let made = preview(&a, 256, &cache, None).expect("a JPEG can be shown");
                assert_eq!(size(&made), (256, 171));
            });
        }
    });
    assert_eq!(fs::read_dir(&cache).expect("the cache is there").count(), 1);
}

#[test]
fn a_video_shows_a_still() {
    let Some(ffmpeg) = Ffmpeg::find() else {
        eprintln!("not checked: ffmpeg is not installed");
        return;
    };
    let folder = tempfile::tempdir().expect("a temporary folder can be made");
    let path = folder.path().join("100 % a film.mp4");
    let made = std::process::Command::new(&ffmpeg.ffmpeg)
        .args(["-nostdin", "-v", "error", "-f", "lavfi", "-i"])
        .args(["testsrc=size=640x360:rate=10:duration=1", "-c:v", "mpeg4"])
        .arg(&path)
        .status()
        .expect("ffmpeg runs");
    assert!(made.success());
    let film = file(path);
    let still = preview(&film, 320, folder.path(), Some(&ffmpeg)).expect("a video can be shown");
    assert_eq!(size(&still), (320, 180));
    // Without ffmpeg there is nothing to make one with.
    assert_eq!(preview(&film, 100, folder.path(), None), None);
}

/// At full size every pixel stays where it is, and all but the last few levels too.
#[test]
fn large_previews_keep_the_detail() {
    let folder = tempfile::tempdir().expect("a temporary folder can be made");
    let path = folder.path().join("a.png");
    let sharp = RgbImage::from_fn(1200, 900, |x, y| {
        let on = (x / 2 + y / 3) % 2 == 0;
        Rgb(if on { [210, 200, 190] } else { [40, 50, 60] })
    });
    sharp.save(&path).expect("a picture can be saved");
    for side in [2048, 8192] {
        let shown = preview(&file(path.clone()), side, folder.path(), None);
        let shown = image::open(shown.expect("a PNG can be shown")).expect("it is a picture");
        let shown = shown.into_rgb8();
        assert_eq!(shown.dimensions(), sharp.dimensions());
        let far = shown.iter().zip(sharp.iter()).map(|(a, b)| a.abs_diff(*b));
        let mean = far.map(f64::from).sum::<f64>() / sharp.len() as f64;
        assert!(mean < 4.0, "off by {mean} on average");
    }
}

#[test]
fn copies_of_a_video_show_the_same_moment() {
    assert_eq!(moment(5_000), 1_500);
    assert_eq!(moment(4_984), moment(5_016));
    assert_eq!(moment(60_000), moment(60_080));
    assert_eq!(moment(400), 0);
}
