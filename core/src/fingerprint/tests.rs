use std::{fs, path::PathBuf};

use image::{
    Delay, DynamicImage, Frame, ImageFormat, Rgb, RgbImage,
    codecs::{gif::GifEncoder, jpeg::JpegEncoder},
    imageops,
    metadata::Orientation,
};

use super::*;
use crate::session::Progress;

/// Different in every corner, so that no turn of it looks like another.
fn picture() -> RgbImage {
    RgbImage::from_fn(400, 300, |x, y| {
        let wave = ((x * x / 90 + y * 3) % 97) as u8;
        match (x < 200, y < 150) {
            (true, true) => Rgb([230, wave, 20]),
            (false, true) => Rgb([20, 200, wave]),
            (true, false) => Rgb([wave, 60, 160]),
            (false, false) => Rgb([90 + wave / 2, 90 + wave / 2, 90 + wave / 2]),
        }
    })
}

fn jpeg(image: &RgbImage) -> Vec<u8> {
    let mut bytes = Vec::new();
    JpegEncoder::new_with_quality(&mut bytes, 92)
        .encode_image(image)
        .expect("a picture can be written as JPEG");
    bytes
}

fn saved_as(image: &RgbImage, format: ImageFormat) -> Vec<u8> {
    let mut bytes = std::io::Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(image.clone())
        .write_to(&mut bytes, format)
        .expect("a picture can be encoded");
    bytes.into_inner()
}

struct Folder(tempfile::TempDir);

impl Folder {
    fn new() -> Self {
        Self(tempfile::tempdir().expect("a temporary folder can be made"))
    }

    fn put(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.0.path().join(name);
        fs::write(&path, bytes).expect("the test can write a file");
        path
    }

    fn look(&self, name: &str, bytes: &[u8]) -> Result<Fingerprint, FingerprintError> {
        let path = self.put(name, bytes);
        photo(&path, Format::of(&path).expect("a photo's name"))
    }
}

#[track_caller]
fn assert_alike(a: &Fingerprint, b: &Fingerprint) {
    assert_eq!((a.size, a.aspect), (b.size, b.aspect));
    let far = |a: &[u8], b: &[u8]| a.iter().zip(b).map(|(a, b)| a.abs_diff(*b)).max();
    assert!(
        far(&a.gray, &b.gray) < Some(12),
        "{:?}",
        far(&a.gray, &b.gray)
    );
    assert!(far(&a.colour, &b.colour) < Some(8));
}

#[test]
fn every_format_gives_the_same_look() {
    let folder = Folder::new();
    let image = picture();
    let first = folder.look("a.png", &saved_as(&image, ImageFormat::Png));
    let first = first.expect("a PNG can be read");
    assert_eq!(first.size, (400, 300));
    let options = heifer::EncodeOptions::new().with_quality(80);
    let heic = heifer::encode_rgb8(400, 300, &image, &options).expect("it can be encoded");
    for (name, bytes) in [
        ("a.jpg", jpeg(&image)),
        ("a.webp", saved_as(&image, ImageFormat::WebP)),
        ("a.bmp", saved_as(&image, ImageFormat::Bmp)),
        ("a.tif", saved_as(&image, ImageFormat::Tiff)),
        ("a.gif", saved_as(&image, ImageFormat::Gif)),
        ("a.heic", heic),
        // What a file is counts, and not what it is called.
        ("really a png.jpg", saved_as(&image, ImageFormat::Png)),
        ("really a jpeg.heic", jpeg(&image)),
    ] {
        let look = folder.look(name, &bytes);
        assert_alike(&first, &look.unwrap_or_else(|e| panic!("{name}: {e:?}")));
    }
}

#[test]
fn all_eight_ways_of_holding_a_camera_come_out_upright() {
    let folder = Folder::new();
    let upright = folder.look("upright.jpg", &jpeg(&picture()));
    let upright = upright.expect("a JPEG can be read");
    for tag in 1..=8u8 {
        // Stored so that turning it as the tag says gives the picture back.
        let undo = match tag {
            6 => Orientation::Rotate270,
            8 => Orientation::Rotate90,
            other => Orientation::from_exif(other).expect("a tag there is"),
        };
        let mut stored = DynamicImage::ImageRgb8(picture());
        stored.apply_orientation(undo);
        let bytes = jpeg(&stored.into_rgb8());
        let mut exif = b"Exif\0\0MM\0*\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0".to_vec();
        exif.extend([tag, 0, 0, 0, 0, 0, 0]);
        let mut file = bytes[..2].to_vec();
        file.extend([0xFF, 0xE1, 0, exif.len() as u8 + 2]);
        file.extend(exif);
        file.extend(&bytes[2..]);
        let look = folder
            .look("turned.jpg", &file)
            .expect("a JPEG can be read");
        assert_alike(&upright, &look);
    }
}

/// Its first picture alone would say that a clip is a copy of its first frame.
#[test]
fn files_with_more_than_one_picture_are_not_compared_by_looks() {
    let folder = Folder::new();
    let image = imageops::thumbnail(&picture(), 100, 75);
    let mut gif = Vec::new();
    {
        let mut encoder = GifEncoder::new(&mut gif);
        for turn in 0..2 {
            let mut frame = DynamicImage::ImageRgb8(image.clone());
            if turn == 1 {
                frame.invert();
            }
            let delay = Delay::from_numer_denom_ms(100, 1);
            encoder
                .encode_frame(Frame::from_parts(frame.into_rgba8(), 0, 0, delay))
                .expect("a frame can be encoded");
        }
    }
    // One TIFF of one page, and the same with a second page linked behind the first.
    let tiff = saved_as(&image, ImageFormat::Tiff);
    let first = u32::from_le_bytes([tiff[4], tiff[5], tiff[6], tiff[7]]) as usize;
    let entries = usize::from(u16::from_le_bytes([tiff[first], tiff[first + 1]]));
    let link = first + 2 + entries * 12;
    let mut pages = tiff.clone();
    let second = pages.len() as u32;
    pages.extend_from_within(first..link + 4);
    pages[link..link + 4].copy_from_slice(&second.to_le_bytes());

    assert!(folder.look("page.tif", &tiff).is_ok());
    for (name, bytes) in [("clip.gif", gif), ("pages.tif", pages)] {
        let look = folder.look(name, &bytes);
        assert!(
            matches!(look, Err(FingerprintError::Unsupported)),
            "{name}: {look:?}"
        );
    }
}

/// A download that broke off shows the top of a picture. It is no copy of the whole.
#[test]
fn a_file_cut_short_is_unreadable() {
    let folder = Folder::new();
    let image = picture();
    let options = heifer::EncodeOptions::new().with_quality(80);
    let heic = heifer::encode_rgb8(400, 300, &image, &options).expect("it can be encoded");
    for (name, bytes) in [
        ("cut.jpg", jpeg(&image)),
        ("cut.png", saved_as(&image, ImageFormat::Png)),
        ("cut.webp", saved_as(&image, ImageFormat::WebP)),
        ("cut.tif", saved_as(&image, ImageFormat::Tiff)),
        ("cut.heic", heic),
    ] {
        for part in [1, 10, 25, 50, 75, 90, 97] {
            let look = folder.look(name, &bytes[..bytes.len() * part / 100]);
            assert!(look.is_err(), "{part} % of {name}");
        }
    }
}

/// A file of 300 kB with 1,500 scans took a minute, and a larger one could take days.
#[test]
fn a_jpeg_of_countless_scans_is_left_to_its_bytes() {
    let folder = Folder::new();
    let bytes = jpeg(&picture());
    let start = bytes.windows(2).rposition(|two| two == [0xFF, 0xDA]);
    let scan = &bytes[start.expect("a JPEG has a scan")..bytes.len() - 2];
    let mut many = bytes[..bytes.len() - 2].to_vec();
    (0..200).for_each(|_| many.extend(scan));
    many.extend([0xFF, 0xD9]);
    let look = folder.look("many.jpg", &many);
    assert!(
        matches!(look, Err(FingerprintError::Unsupported)),
        "{look:?}"
    );

    // A phone's moving photo has a film behind its picture, with any bytes in it.
    let mut moving = bytes.clone();
    (0..500).for_each(|_| moving.extend(scan));
    assert!(folder.look("moving.jpg", &moving).is_ok());
}

/// Bytes flipped anywhere give an error or some picture, never a crash.
#[test]
fn damaged_files_do_no_harm() {
    let folder = Folder::new();
    let image = imageops::thumbnail(&picture(), 120, 90);
    let options = heifer::EncodeOptions::new().with_quality(60);
    let heic = heifer::encode_rgb8(120, 90, &image, &options).expect("it can be encoded");
    for (name, bytes) in [
        ("hurt.jpg", jpeg(&image)),
        ("hurt.png", saved_as(&image, ImageFormat::Png)),
        ("hurt.webp", saved_as(&image, ImageFormat::WebP)),
        ("hurt.gif", saved_as(&image, ImageFormat::Gif)),
        ("hurt.tif", saved_as(&image, ImageFormat::Tiff)),
        ("hurt.bmp", saved_as(&image, ImageFormat::Bmp)),
        ("hurt.heic", heic),
    ] {
        for step in 0..60 {
            let mut bytes = bytes.clone();
            // Close together in the headers, further apart after them.
            let at = (step * step * 7 + step) % bytes.len();
            bytes[at] ^= 1 << (step % 8);
            bytes[(at + 1) % step.max(1)] ^= 0x10;
            let _ = folder.look(name, &bytes);
        }
    }
}

#[test]
fn raw_files_are_left_to_their_bytes() {
    let folder = Folder::new();
    let look = folder.look("a.dng", &saved_as(&picture(), ImageFormat::Tiff));
    assert!(matches!(look, Err(FingerprintError::Unsupported)));
    let missing = photo(&folder.0.path().join("nowhere.jpg"), Format::Jpeg);
    assert!(matches!(missing, Err(FingerprintError::Unreadable(_))));
}

#[test]
fn a_cancelled_scan_stops_decoding() {
    let folder = Folder::new();
    let path = folder.put("a.png", &saved_as(&picture(), ImageFormat::Png));
    let progress = Progress::new();
    progress.cancel();
    let look = photo_or_stop(&path, Format::Png, &Cancel::of(&progress));
    assert!(matches!(look, Err(FingerprintError::Unreadable(_))));
}

/// What is see-through is white, as in the JPEG most programs make of it.
#[test]
fn transparency_is_white() {
    let folder = Folder::new();
    let mut clear = DynamicImage::ImageRgb8(picture()).into_rgba8();
    let mut white = picture();
    for (x, y, px) in clear.enumerate_pixels_mut() {
        if (x / 40 + y / 40) % 3 == 0 {
            px.0[3] = 0;
            white.put_pixel(x, y, Rgb([255; 3]));
        }
    }
    let mut bytes = std::io::Cursor::new(Vec::new());
    clear
        .write_to(&mut bytes, ImageFormat::Png)
        .expect("a picture can be encoded");
    let clear = folder.look("clear.png", &bytes.into_inner());
    let white = folder.look("white.png", &saved_as(&white, ImageFormat::Png));
    assert_eq!(
        clear.expect("a PNG can be read"),
        white.expect("a PNG can be read")
    );
}
