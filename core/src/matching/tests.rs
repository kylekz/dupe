//! Pictures made in code, saved again in the ways people save them, and changed in the
//! ways that make another picture. The first must mostly be found; the second never.

use std::{collections::BTreeMap, path::Path};

use image::{
    DynamicImage, ImageFormat, Rgb, RgbImage,
    codecs::jpeg::JpegEncoder,
    imageops::{self, FilterType},
};

use super::*;
use crate::{
    Format,
    fingerprint::{self, Picture},
};

struct Dice(u64);

impl Dice {
    fn roll(&mut self) -> f32 {
        // SplitMix64.
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) >> 40) as f32 / (1u64 << 24) as f32
    }

    fn below(&mut self, n: u32) -> u32 {
        (self.roll() * n as f32) as u32
    }

    /// Near enough to a normal distribution.
    fn grain(&mut self) -> f32 {
        (0..6).map(|_| self.roll()).sum::<f32>() - 3.0
    }
}

const W: u32 = 960;
const H: u32 = 720;

/// Something like a photo: soft light, texture at every size, things with edges, grain.
fn photo(seed: u64, light: f32) -> RgbImage {
    let mut dice = Dice(seed);
    let mut layers = Vec::new();
    for octave in 1..8u32 {
        let n = 1 << octave;
        let small = RgbImage::from_fn(n + 2, n + 2, |_, _| {
            let v = dice.roll();
            let mut tone = || ((v * 0.7 + dice.roll() * 0.3) * 255.0) as u8;
            Rgb([tone(), tone(), tone()])
        });
        let large = imageops::resize(&small, W, H, FilterType::CatmullRom);
        layers.push((large, 1.0 / 1.5f32.powi(octave as i32)));
    }
    let things: Vec<_> = (0..14)
        .map(|_| {
            let at = (dice.roll() * W as f32, dice.roll() * H as f32);
            let size = (20.0 + dice.roll() * 90.0, 20.0 + dice.roll() * 70.0);
            let colour = [0; 3].map(|_| dice.roll() * 235.0 + 10.0);
            (at, size, colour, dice.roll() < 0.5)
        })
        .collect();
    let mut grain = Dice(seed ^ 0xABCD);
    RgbImage::from_fn(W, H, |x, y| {
        let mut colour = [0f32; 3];
        let mut weight = 0.0;
        for (layer, k) in &layers {
            for (c, &v) in colour.iter_mut().zip(&layer.get_pixel(x, y).0) {
                *c += f32::from(v) * k;
            }
            weight += k;
        }
        let mut colour = colour.map(|c| (c / weight - 128.0) * 1.8 + 128.0);
        for (at, size, fill, round) in &things {
            let (u, v) = (
                (x as f32 - at.0).abs() / size.0,
                (y as f32 - at.1).abs() / size.1,
            );
            if if *round {
                u.hypot(v) < 1.0
            } else {
                u.max(v) < 1.0
            } {
                colour = std::array::from_fn(|c| colour[c] * 0.25 + fill[c] * 0.75);
            }
        }
        let noise = grain.grain() * 2.0;
        Rgb(colour.map(|c| (c * light + noise).clamp(0.0, 255.0) as u8))
    })
}

/// A page of made-up letters, or a dark screen of them. `change` puts another letter
/// (1) or another word (5) somewhere in the middle.
fn page(seed: u64, dark: bool, change: u32) -> RgbImage {
    let (paper, ink) = if dark {
        (Rgb([18, 18, 20]), Rgb([230, 230, 230]))
    } else {
        (Rgb([252, 252, 250]), Rgb([25, 25, 25]))
    };
    let mut dice = Dice(seed);
    // Letters are 6 x 8 dots of strokes, drawn 2 pixels a dot.
    let letters: Vec<u64> = (0..26)
        .map(|_| {
            let mut dots = 0u64;
            for _ in 0..4 {
                let (at, long) = (dice.below(5), dice.below(4) + 3);
                let upright = dice.roll() < 0.5;
                for i in 0..long {
                    let (x, y) = if upright {
                        (at, i + 1)
                    } else {
                        (i.min(4), at + 1)
                    };
                    dots |= 1 << (y * 6 + x);
                }
            }
            dots
        })
        .collect();
    let mut page = RgbImage::from_pixel(W, H, paper);
    let lines = (H - 80) / 24;
    for line in 0..lines {
        let mut x = 50;
        let end = W - 50 - dice.below(4) * 90;
        let mut left = dice.below(9) + 2;
        let mut n = 0;
        while x + 12 < end {
            let mut letter = dice.below(26) as usize;
            if left > 0 && line == lines / 2 {
                n += 1;
                if (20..20 + change).contains(&n) {
                    letter = (letter + 7) % 26;
                }
            }
            for dot in (0..48).filter(|d| left > 0 && letters[letter] >> d & 1 == 1) {
                for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    page.put_pixel(x + dot % 6 * 2 + dx, 40 + line * 24 + dot / 6 * 2 + dy, ink);
                }
            }
            if left == 0 {
                left = dice.below(9) + 2;
            } else {
                left -= 1;
            }
            x += 13;
        }
    }
    page
}

fn jpeg(image: &RgbImage, quality: u8) -> Vec<u8> {
    let mut bytes = Vec::new();
    JpegEncoder::new_with_quality(&mut bytes, quality)
        .encode_image(image)
        .expect("a picture can be written as JPEG");
    bytes
}

fn as_format(image: &RgbImage, format: ImageFormat) -> Vec<u8> {
    let mut bytes = std::io::Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(image.clone())
        .write_to(&mut bytes, format)
        .expect("a picture can be encoded");
    bytes.into_inner()
}

fn heic(image: &RgbImage, quality: u8) -> Vec<u8> {
    let options = heifer::EncodeOptions::new().with_quality(quality);
    heifer::encode_rgb8(image.width(), image.height(), image, &options)
        .expect("a picture can be encoded as HEIC")
}

fn sized(image: &RgbImage, part: f32, filter: FilterType) -> RgbImage {
    let side = |n: u32| (n as f32 * part).round() as u32;
    imageops::resize(image, side(image.width()), side(image.height()), filter)
}

/// `image` stored on its side, with the tag that says so.
fn turned(image: &RgbImage) -> Vec<u8> {
    let bytes = jpeg(&imageops::rotate270(image), 90);
    let mut exif = b"Exif\0\0II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0".to_vec();
    exif.extend([6, 0, 0, 0, 0, 0, 0, 0]);
    let mut out = bytes[..2].to_vec();
    out.extend([0xFF, 0xE1, 0, exif.len() as u8 + 2]);
    out.extend(exif);
    out.extend(&bytes[2..]);
    out
}

fn resaves(image: &RgbImage) -> Vec<(&'static str, &'static str, Vec<u8>)> {
    let half = sized(image, 0.5, FilterType::Lanczos3);
    let twice = image::load_from_memory(&jpeg(&sized(image, 0.8, FilterType::CatmullRom), 70))
        .expect("it was just made")
        .into_rgb8();
    vec![
        ("JPEG 30", "jpg", jpeg(image, 30)),
        ("JPEG 50", "jpg", jpeg(image, 50)),
        ("JPEG 75", "jpg", jpeg(image, 75)),
        ("JPEG 95", "jpg", jpeg(image, 95)),
        ("PNG", "png", as_format(image, ImageFormat::Png)),
        ("WebP", "webp", as_format(image, ImageFormat::WebP)),
        ("HEIC", "heic", heic(image, 60)),
        ("half size", "jpg", jpeg(&half, 80)),
        ("two hops", "jpg", jpeg(&twice, 75)),
        ("turned by a tag", "jpg", turned(image)),
    ]
}

/// Another look at the same scene: `f` changes a copy.
fn with(image: &RgbImage, f: impl FnOnce(&mut RgbImage)) -> RgbImage {
    let mut copy = image.clone();
    f(&mut copy);
    copy
}

fn each_pixel(image: &RgbImage, f: impl Fn([f32; 3]) -> [f32; 3]) -> RgbImage {
    with(image, |copy| {
        for px in copy.pixels_mut() {
            *px = Rgb(f(px.0.map(f32::from)).map(|v| v.round().clamp(0.0, 255.0) as u8));
        }
    })
}

/// What a sensor adds to each shot anew.
fn new_grain(image: &RgbImage, seed: u64, strength: f32) -> RgbImage {
    let mut dice = Dice(seed);
    with(image, |copy| {
        for px in copy.pixels_mut() {
            let noise = dice.grain() * strength;
            *px = Rgb(px
                .0
                .map(|v| (f32::from(v) + noise).round().clamp(0.0, 255.0) as u8));
        }
    })
}

fn others(image: &RgbImage) -> Vec<(&'static str, RgbImage)> {
    let window = |x, y, w, h| imageops::crop_imm(image, x, y, w, h).to_image();
    let gray = |[r, g, b]: [f32; 3]| 0.299 * r + 0.587 * g + 0.114 * b;
    let moved = with(image, |copy| {
        // A thing 5 % wide slides by a third of itself.
        let thing = window(430, 330, 48, 48);
        imageops::replace(copy, &thing, 446, 338);
    });
    let marked = with(image, |copy| {
        for (x, y) in (0..60).flat_map(|x| (0..9).map(move |y| (x, y))) {
            if (x * 5 + y * 3) % 7 < 3 && x % 10 < 7 {
                let px = copy.get_pixel_mut(W - 90 + x, H - 40 + y);
                *px = Rgb(px.0.map(|v| ((u32::from(v) + 255) / 2) as u8));
            }
        }
    });
    vec![
        ("hand shake", new_grain(&window(3, 2, W - 3, H - 2), 1, 1.0)),
        ("a tripod shot at night", new_grain(image, 2, 6.0)),
        ("crop 1 %", window(5, 4, W - 10, H - 8)),
        ("crop 3 %", window(14, 11, W - 28, H - 22)),
        ("a thing moved", moved),
        ("watermark", marked),
        ("brighter", each_pixel(image, |c| c.map(|v| v * 1.04 + 2.0))),
        ("mirrored", imageops::flip_horizontal(image)),
        ("black and white", each_pixel(image, |c| [gray(c); 3])),
        (
            "sepia",
            each_pixel(image, |c| [1.07, 0.95, 0.74].map(|k| gray(c) * k)),
        ),
        (
            "warmer",
            each_pixel(image, |[r, g, b]| [r * 1.1, g, b * 0.88]),
        ),
        (
            "more colour",
            each_pixel(image, |c| c.map(|v| gray(c) + (v - gray(c)) * 1.3)),
        ),
    ]
}

struct Folder(tempfile::TempDir);

impl Folder {
    fn new() -> Self {
        Self(tempfile::tempdir().expect("a temporary folder can be made"))
    }

    fn look(&self, name: &str, bytes: &[u8]) -> (Fingerprint, Picture) {
        let path = self.0.path().join(name);
        std::fs::write(&path, bytes).expect("the test can write a file");
        look(&path)
    }
}

fn look(path: &Path) -> (Fingerprint, Picture) {
    let format = Format::of(path).expect("a photo's name");
    let print = fingerprint::photo(path, format).expect("a photo dupe can read");
    let picture = Picture::load(path, format, &Cancel::default()).expect("a photo dupe can read");
    (print, picture)
}

/// What a scan says of two pictures without any metadata.
fn verdict(a: &(Fingerprint, Picture), b: &(Fingerprint, Picture)) -> Option<MatchLevel> {
    let none = MediaInfo::default();
    if (a.0.hash ^ b.0.hash).count_ones() > HASHES_APART {
        return None;
    }
    let level = compare_photos((&a.0, &none), (&b.0, &none))?;
    if level == MatchLevel::Resaved && !same_picture(&a.1, &b.1) {
        return Some(MatchLevel::Similar);
    }
    Some(level)
}

/// (pairs, called re-saved) by kind.
type Table = BTreeMap<&'static str, (usize, usize)>;

fn count(tables: Vec<Vec<(&'static str, bool)>>) -> Table {
    let mut all = Table::new();
    for (kind, matched) in tables.into_iter().flatten() {
        let row = all.entry(kind).or_default();
        row.0 += 1;
        row.1 += usize::from(matched);
    }
    for (kind, (pairs, matched)) in &all {
        println!("{kind:24} {matched:3} of {pairs:3}");
    }
    all
}

#[test]
fn resaves_match_and_other_pictures_never_do() {
    let mut pictures: Vec<RgbImage> = (0..8).map(|seed| photo(seed, 1.0)).collect();
    pictures.extend([photo(20, 0.2), photo(21, 1.35)]);
    let resaved = |level: Option<MatchLevel>| level == Some(MatchLevel::Resaved);

    let folder = Folder::new();
    let tables = pictures
        .par_iter()
        .enumerate()
        .map(|(n, image)| {
            let camera = folder.look(&format!("{n}.jpg"), &jpeg(image, 94));
            let kept = image::load_from_memory(&jpeg(image, 94))
                .expect("it was just made")
                .into_rgb8();
            let mut row = Vec::new();
            for (kind, extension, bytes) in resaves(&kept) {
                let other = folder.look(&format!("{n} {kind}.{extension}"), &bytes);
                row.push((kind, resaved(verdict(&camera, &other))));
            }
            row
        })
        .collect();
    for (kind, (pairs, matched)) in count(tables) {
        assert!(matched * 10 >= pairs * 7, "{kind}: {matched} of {pairs}");
    }

    let tables = pictures
        .par_iter()
        .enumerate()
        .map(|(n, image)| {
            let camera = folder.look(&format!("{n} first.jpg"), &jpeg(image, 94));
            let mut row = Vec::new();
            for (kind, other) in others(image) {
                let same_size = folder.look(&format!("{n} {kind}.jpg"), &jpeg(&other, 92));
                row.push((kind, resaved(verdict(&camera, &same_size))));
                if kind == "a tripod shot at night" {
                    // Made smaller, the noise that tells the shots apart is gone.
                    continue;
                }
                let small = sized(&other, 0.6, FilterType::Triangle);
                let smaller = folder.look(&format!("{n} {kind} small.jpg"), &jpeg(&small, 80));
                row.push((kind, resaved(verdict(&camera, &smaller))));
            }
            row
        })
        .collect();
    for (kind, (_, matched)) in count(tables) {
        assert_eq!(matched, 0, "{kind}");
    }
}

/// Someone who made a face smoother, or sharpened the whole picture, wants both files.
#[test]
fn retouching_makes_another_picture() {
    let folder = Folder::new();
    let tables = (0..6u64)
        .into_par_iter()
        .map(|n| {
            let image = photo(30 + n, 1.0);
            let first = folder.look(&format!("{n}.jpg"), &jpeg(&image, 94));
            let soft = imageops::blur(&image, 1.6);
            let face = with(&image, |copy| {
                let (x, y) = (260 + n as u32 * 60, 220 + n as u32 * 40);
                imageops::replace(
                    copy,
                    &imageops::crop_imm(&soft, x, y, 130, 170).to_image(),
                    x.into(),
                    y.into(),
                );
            });
            let sharp = imageops::unsharpen(&image, 1.6, 0);
            [("face", face), ("softer", soft), ("sharper", sharp)]
                .into_iter()
                .map(|(kind, other)| {
                    let other = folder.look(&format!("{n} {kind}.jpg"), &jpeg(&other, 94));
                    (kind, verdict(&first, &other) == Some(MatchLevel::Resaved))
                })
                .collect()
        })
        .collect();
    for (kind, (_, matched)) in count(tables) {
        assert_eq!(matched, 0, "{kind}");
    }
}

/// Saving a noisy picture again takes most of its grain away. A second shot from a tripod,
/// saved like that, lost the grain too, but what it has left is its own.
#[test]
fn a_copy_may_lose_its_grain_but_has_none_of_its_own() {
    let folder = Folder::new();
    let tables = (0..6u64)
        .into_par_iter()
        .map(|n| {
            let scene = photo(40 + n, 0.8);
            let shot = |seed| new_grain(&scene, seed, 4.0);
            let first = folder.look(&format!("{n}.jpg"), &jpeg(&shot(1), 95));
            let mut row = Vec::new();
            for (kind, image) in [("copy", shot(1)), ("shot", shot(2))] {
                for (name, bytes) in [
                    ("90.jpg", jpeg(&image, 90)),
                    ("70.jpg", jpeg(&image, 70)),
                    ("50.jpg", jpeg(&image, 50)),
                    ("80.heic", heic(&image, 80)),
                ] {
                    let other = folder.look(&format!("{n} {kind} {name}"), &bytes);
                    row.push((kind, verdict(&first, &other) == Some(MatchLevel::Resaved)));
                }
            }
            // Neither of these was made from the other.
            let saved = [85, 75].map(|q| folder.look(&format!("{n} {q}.jpg"), &jpeg(&scene, q)));
            let level = verdict(&saved[0], &saved[1]);
            row.push(("saved twice", level == Some(MatchLevel::Resaved)));
            row
        })
        .collect();
    let all = count(tables);
    assert!(all["saved twice"].1 >= 5);
    assert_eq!(all["shot"].1, 0);
    assert!(all["copy"].1 * 4 >= all["copy"].0 * 3);
}

/// Squares of strong colours, as in a drawing or a shop window. Most programs store colour
/// at half the size, and the pixels between two squares come out a little wrong.
#[test]
fn strong_colours_side_by_side_do_not_hide_a_copy() {
    let folder = Folder::new();
    let colours: [[u8; 3]; 4] = [[230, 20, 30], [20, 40, 220], [240, 220, 20], [20, 160, 60]];
    let scene = photo(50, 1.0);
    let painted = RgbImage::from_fn(W, H, |x, y| {
        let square = colours[((x + y / 9) / 61 * 3 + y / 53 * 5) as usize % 4];
        let light = scene.get_pixel(x, y).0;
        Rgb([0, 1, 2].map(|c| (u32::from(square[c]) * 3 / 4 + u32::from(light[c]) / 4) as u8))
    });
    // Brightness at full size, and colour in blocks of 2 x 2 pixels.
    let blocky = with(&painted, |copy| {
        for (x, y, px) in copy.enumerate_pixels_mut() {
            let from = painted.get_pixel(x / 2 * 2, y / 2 * 2).0.map(f32::from);
            let gray = |p: [f32; 3]| 0.299 * p[0] + 0.587 * p[1] + 0.114 * p[2];
            let change = gray(px.0.map(f32::from)) - gray(from);
            *px = Rgb(from.map(|c| (c + change).clamp(0.0, 255.0) as u8));
        }
    });
    let first = folder.look("first.png", &as_format(&painted, ImageFormat::Png));
    let copy = folder.look("copy.jpg", &jpeg(&blocky, 92));
    assert_eq!(verdict(&first, &copy), Some(MatchLevel::Resaved));
}

#[test]
fn a_changed_letter_makes_another_page() {
    let folder = Folder::new();
    let resaved = |level: Option<MatchLevel>| level == Some(MatchLevel::Resaved);
    let mut found = 0;
    for seed in 0..4 {
        let dark = seed % 2 == 1;
        let first = page(seed, dark, 0);
        let scan = folder.look("first.png", &as_format(&first, ImageFormat::Png));
        for quality in [60, 90] {
            let copy = folder.look("copy.jpg", &jpeg(&first, quality));
            found += usize::from(resaved(verdict(&scan, &copy)));
        }
        for change in [1, 5] {
            let other = page(seed, dark, change);
            assert!(first != other);
            for (name, bytes) in [
                ("other.png", as_format(&other, ImageFormat::Png)),
                ("other.jpg", jpeg(&other, 60)),
                (
                    "other half.jpg",
                    jpeg(&sized(&other, 0.5, FilterType::Lanczos3), 85),
                ),
                (
                    "other small.jpg",
                    jpeg(&sized(&other, 0.25, FilterType::Lanczos3), 90),
                ),
            ] {
                let other = folder.look(name, &bytes);
                assert!(
                    !resaved(verdict(&scan, &other)),
                    "page {seed}, {change} letters, {name}"
                );
            }
        }
        let next = folder.look(
            "next.png",
            &as_format(&page(seed + 9, dark, 0), ImageFormat::Png),
        );
        assert!(!resaved(verdict(&scan, &next)));
    }
    assert!(found >= 4, "only {found} of 8 re-saved pages were found");
}

/// Nothing in these says that they are one picture, even when they look it.
#[test]
fn blank_pictures_are_never_called_resaved() {
    let folder = Folder::new();
    let noisy = |level: f32, seed| {
        let mut dice = Dice(seed);
        RgbImage::from_fn(640, 480, |_, _| {
            Rgb([(level + dice.grain() * 1.5).clamp(0.0, 255.0) as u8; 3])
        })
    };
    let blanks = [
        RgbImage::from_pixel(640, 480, Rgb([0; 3])),
        RgbImage::from_pixel(640, 480, Rgb([255; 3])),
        noisy(3.0, 1),
        noisy(3.0, 2),
        noisy(246.0, 3),
        noisy(246.0, 4),
    ];
    let looks: Vec<_> = blanks
        .iter()
        .enumerate()
        .flat_map(|(n, image)| {
            [90, 60]
                .map(|quality| folder.look(&format!("{n}-{quality}.jpg"), &jpeg(image, quality)))
        })
        .collect();
    for (n, a) in looks.iter().enumerate() {
        for b in &looks[n + 1..] {
            assert!(!same_picture(&a.1, &b.1));
        }
    }
}

#[test]
fn different_taken_times_are_two_shots() {
    let at = |taken_ms| MediaInfo {
        taken_ms,
        ..MediaInfo::default()
    };
    let shots = |a, b| two_shots(&at(Some(a)), &at(Some(b)));
    assert!(shots(1_000, 2_000));
    assert!(shots(1_120, 1_370));
    assert!(!shots(1_120, 1_120));
    // One copy lost the part below a second.
    assert!(!shots(1_000, 1_370));
    assert!(shots(1_000, 2_370));
    assert!(!shots(-1_000, -400));
    assert!(!two_shots(&at(None), &at(Some(1_000))));

    // An exported video carries the day of the export, and no camera.
    let camera = MediaInfo {
        has_camera: true,
        ..at(Some(1_000))
    };
    assert!(two_takes(&at(Some(1_000)), &at(Some(9_000))));
    assert!(!two_takes(&camera, &at(Some(9_000))));

    let folder = Folder::new();
    let image = photo(3, 1.0);
    let (a, _) = folder.look("a.jpg", &jpeg(&image, 90));
    let (b, _) = folder.look("b.jpg", &jpeg(&image, 70));
    let level = |x, y| compare_photos((&a, &at(x)), (&b, &at(y)));
    assert_eq!(level(Some(1_000), Some(1_000)), Some(MatchLevel::Resaved));
    assert_eq!(level(None, Some(1_000)), Some(MatchLevel::Resaved));
    assert_eq!(level(Some(1_000), Some(9_000)), Some(MatchLevel::Similar));
}

/// Looking up bands finds exactly the pairs that comparing all with all does.
#[test]
fn no_near_hash_is_missed() {
    let mut dice = Dice(7);
    let mut hashes: Vec<u64> = Vec::new();
    for _ in 0..60 {
        let mut hash = (0..64).fold(0u64, |h, _| h << 1 | u64::from(dice.below(2)));
        for _ in 0..8 {
            hashes.push(hash);
            for _ in 0..dice.below(9) {
                hash ^= 1 << dice.below(64);
            }
        }
    }
    let prints: Vec<Option<Fingerprint>> = hashes
        .iter()
        .map(|&hash| {
            Some(Fingerprint {
                hash,
                gray: vec![0; SIDE * SIDE],
                colour: vec![0; COLOUR_SIDE * COLOUR_SIDE * 2],
                aspect: 1.0,
                size: (100, 100),
            })
        })
        .collect();
    let mut all = Vec::new();
    for i in 0..hashes.len() {
        for j in i + 1..hashes.len() {
            if (hashes[i] ^ hashes[j]).count_ones() <= HASHES_APART {
                all.push((i, j));
            }
        }
    }
    assert!(all.len() > 500);
    let found = candidates(&prints, MatchLevel::Resaved, &Cancel::default());
    let found: Vec<_> = found.into_iter().map(|(a, b, _)| (a, b)).collect();
    assert_eq!(found, all);
}

#[test]
fn hashes_tell_files_apart() {
    let folder = tempfile::tempdir().expect("a temporary folder can be made");
    let file = |name: &str, bytes: &[u8]| {
        let path = folder.path().join(name);
        std::fs::write(&path, bytes).expect("the test can write a file");
        path
    };
    let mut bytes: Vec<u8> = (0..3_000_000u32).map(|i| (i * 7 % 251) as u8).collect();
    let a = file("a", &bytes);
    bytes[1_100_000] ^= 1;
    let b = file("b", &bytes);
    // The pieces miss that byte; the whole file does not.
    let pieces = |path| pieces_hash(path).expect("it can be read");
    let whole = |path| content_hash(path).expect("it can be read");
    assert_eq!(pieces(&a), pieces(&b));
    assert_ne!(whole(&a), whole(&b));
    assert_eq!(
        whole(&a),
        *blake3::hash(&std::fs::read(&a).unwrap()).as_bytes()
    );
    assert!(content_hash(&folder.path().join("nowhere")).is_err());
}

#[test]
fn videos_pair_up_by_length() {
    let pairs = |lengths: &[u64]| -> Vec<(usize, usize, u64)> {
        let numbered: Vec<_> = lengths.iter().copied().zip(0..).collect();
        let pairs = about_as_long(&numbered);
        pairs.iter().map(|p| (p.a, p.b, p.length_ms)).collect()
    };
    assert_eq!(pairs(&[5_000, 5_250, 5_501]), [(0, 1, 5_000)]);
    assert_eq!(pairs(&[0, 0, 100, 3_000]), []);
    // One long run of lengths: neighbours still share a moment, and it is never the
    // one of a much shorter video.
    let run: Vec<u64> = (0..200).map(|n| 5_000 + n * 200).collect();
    let found = pairs(&run);
    assert_eq!(found.len(), 199);
    for (a, _, length) in found {
        assert!(length <= run[a] && run[a] <= length + length / 10);
    }
}
