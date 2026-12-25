//! From a file to upright sRGB pixels, for every photo format dupe can decode.
//!
//! Files come from anywhere, so every decoder runs with its memory counted
//! ([`Budget`]), its panics caught, and a way to stop it in the middle.

use std::{
    fs::File,
    io::{self, BufReader, Cursor, Read, Seek, SeekFrom},
    panic::{AssertUnwindSafe, catch_unwind},
    path::Path,
    sync::{Condvar, Mutex, PoisonError},
    time::Duration,
};

use image::{
    AnimationDecoder, DynamicImage, ImageDecoder, ImageReader, RgbImage, metadata::Orientation,
};

use super::FingerprintError;
use crate::{Format, session::Progress};

/// Tells long work to stop. Cheap to clone.
#[derive(Clone, Default)]
pub(crate) struct Cancel(Option<Progress>);

impl Cancel {
    pub(crate) fn of(progress: &Progress) -> Self {
        Self(Some(progress.clone()))
    }

    pub(crate) fn is_set(&self) -> bool {
        self.0.as_ref().is_some_and(Progress::is_cancelled)
    }
}

/// The memory all decoders together may hold: a few huge pictures at once
/// would otherwise take the machine down.
struct Budget {
    free: Mutex<u64>,
    freed: Condvar,
}

const MEMORY: u64 = 1536 << 20;

static BUDGET: Budget = Budget {
    free: Mutex::new(MEMORY),
    freed: Condvar::new(),
};

struct Permit(u64);

impl Budget {
    /// Waits until `bytes` are free. `None` when they never will be, or on cancel.
    fn take(&self, bytes: u64, cancel: &Cancel) -> Option<Permit> {
        if bytes > MEMORY {
            return None;
        }
        let mut free = self.free.lock().unwrap_or_else(PoisonError::into_inner);
        while *free < bytes {
            if cancel.is_set() {
                return None;
            }
            free = self
                .freed
                .wait_timeout(free, Duration::from_millis(100))
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        *free -= bytes;
        Some(Permit(bytes))
    }
}

impl Drop for Permit {
    fn drop(&mut self) {
        *BUDGET.free.lock().unwrap_or_else(PoisonError::into_inner) += self.0;
        BUDGET.freed.notify_all();
    }
}

/// A decoded picture, not yet turned upright.
pub(crate) struct Raster {
    /// 8-bit sRGB, `width * height * 3` bytes.
    rgb: Vec<u8>,
    width: usize,
    height: usize,
    /// How much of the buffer the picture covers. A JPEG decoded at a reduced
    /// scale rounds its size up, and that sliver would shift everything.
    cover: (f64, f64),
    /// The picture's own size, before turning.
    full: (u32, u32),
    turn: Orientation,
}

impl Raster {
    fn whole(image: RgbImage, turn: Orientation) -> Self {
        let (width, height) = image.dimensions();
        Self {
            rgb: image.into_raw(),
            width: width as usize,
            height: height as usize,
            cover: (f64::from(width), f64::from(height)),
            full: (width, height),
            turn,
        }
    }

    fn sideways(&self) -> bool {
        matches!(
            self.turn,
            Orientation::Rotate90
                | Orientation::Rotate270
                | Orientation::Rotate90FlipH
                | Orientation::Rotate270FlipH
        )
    }

    /// The picture's own size, upright.
    pub(crate) fn size(&self) -> (u32, u32) {
        let (w, h) = self.full;
        if self.sideways() { (h, w) } else { (w, h) }
    }

    /// The picture upright at `width` x `height`, each pixel the average of what it covers.
    pub(crate) fn resized(&self, width: u32, height: u32) -> RgbImage {
        let (w, h) = if self.sideways() {
            (height, width)
        } else {
            (width, height)
        };
        let shrunk = shrink(
            &self.rgb,
            (self.width, self.height),
            self.cover,
            (w as usize, h as usize),
        );
        let mut image = DynamicImage::ImageRgb8(
            RgbImage::from_raw(w, h, shrunk).expect("shrink fills the size it was given"),
        );
        image.apply_orientation(self.turn);
        image.into_rgb8()
    }
}

/// Where each output pixel starts and how much of each input pixel it takes.
pub(super) fn spans(cover: f64, from: usize, to: usize) -> Vec<(usize, Vec<f32>)> {
    let step = cover / to as f64;
    (0..to)
        .map(|i| {
            let (start, end) = (i as f64 * step, (i + 1) as f64 * step);
            let first = (start.floor() as usize).min(from - 1);
            let last = ((end.ceil() as usize).max(first + 1)).min(from);
            let mut weights: Vec<f32> = (first..last)
                .map(|x| ((end.min(x as f64 + 1.0) - start.max(x as f64)).max(0.0)) as f32)
                .collect();
            let sum: f32 = weights.iter().sum();
            if sum > 0.0 {
                weights.iter_mut().for_each(|w| *w /= sum);
            } else {
                weights[0] = 1.0;
            }
            (first, weights)
        })
        .collect()
}

/// Area averaging of interleaved RGB.
fn shrink(rgb: &[u8], (w, h): (usize, usize), cover: (f64, f64), to: (usize, usize)) -> Vec<u8> {
    if (w, h) == to && cover == (w as f64, h as f64) {
        return rgb.to_vec();
    }
    let across = spans(cover.0, w, to.0);
    let down = spans(cover.1, h, to.1);
    let mut out = Vec::with_capacity(to.0 * to.1 * 3);
    let mut row = vec![0f32; to.0 * 3];
    let mut sum = vec![0f32; to.0 * 3];
    let mut have = usize::MAX;
    for (first, weights) in &down {
        sum.fill(0.0);
        for (i, &weight) in weights.iter().enumerate() {
            if have != first + i {
                have = first + i;
                let line = &rgb[have * w * 3..(have + 1) * w * 3];
                for (px, (x, ws)) in row.as_chunks_mut::<3>().0.iter_mut().zip(&across) {
                    let mut p = [0f32; 3];
                    for (s, &k) in line[x * 3..].as_chunks::<3>().0.iter().zip(ws) {
                        p[0] += f32::from(s[0]) * k;
                        p[1] += f32::from(s[1]) * k;
                        p[2] += f32::from(s[2]) * k;
                    }
                    *px = p;
                }
            }
            for (s, &v) in sum.iter_mut().zip(&row) {
                *s += v * weight;
            }
        }
        out.extend(sum.iter().map(|&v| (v + 0.5) as u8));
    }
    out
}

/// Reads through to `inner` until cancelled: the one way to stop a decoder that
/// has no switch of its own.
struct Stoppable<R> {
    inner: R,
    cancel: Cancel,
}

impl<R: Read> Read for Stoppable<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.cancel.is_set() {
            return Err(io::Error::other("cancelled"));
        }
        // Small bites, so that a slow disk or a whole file in memory still stops soon.
        let n = buf.len().min(1 << 20);
        self.inner.read(&mut buf[..n])
    }
}

impl<R: Seek> Seek for Stoppable<R> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.inner.seek(to)
    }
}

/// What a file really is: names lie (a `.jpg` from a web page is often a WebP).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Jpeg,
    Png,
    Gif,
    Webp,
    Bmp,
    Tiff,
    Heif,
}

fn kind(head: &[u8]) -> Option<Kind> {
    Some(match head {
        [0xFF, 0xD8, 0xFF, ..] => Kind::Jpeg,
        [0x89, b'P', b'N', b'G', ..] => Kind::Png,
        [b'G', b'I', b'F', b'8', ..] => Kind::Gif,
        [
            b'R',
            b'I',
            b'F',
            b'F',
            _,
            _,
            _,
            _,
            b'W',
            b'E',
            b'B',
            b'P',
            ..,
        ] => Kind::Webp,
        [b'B', b'M', ..] => Kind::Bmp,
        [b'I', b'I', 42 | 43, 0, ..] | [b'M', b'M', 0, 42 | 43, ..] => Kind::Tiff,
        [_, _, _, _, b'f', b't', b'y', b'p', ..] => Kind::Heif,
        _ => return None,
    })
}

fn unreadable(error: impl std::fmt::Display) -> FingerprintError {
    FingerprintError::Unreadable(error.to_string())
}

/// Decodes `path` at `side` pixels or more on its long side, or whole when it is smaller.
pub(crate) fn decode(
    path: &Path,
    format: Format,
    side: u32,
    cancel: &Cancel,
) -> Result<Raster, FingerprintError> {
    // Some RAW files are TIFFs inside, and would "decode" to their tiny thumbnail.
    if format == Format::Raw {
        return Err(FingerprintError::Unsupported);
    }
    let mut file = Stoppable {
        inner: File::open(path).map_err(unreadable)?,
        cancel: cancel.clone(),
    };
    let length = file.inner.metadata().map_err(unreadable)?.len();
    let mut head = [0u8; 16];
    let read = file.read(&mut head).map_err(unreadable)?;
    let kind = kind(&head[..read]).ok_or_else(|| unreadable("not a picture"))?;
    file.seek(SeekFrom::Start(0)).map_err(unreadable)?;
    let size = catch(|| imagesize::reader_size(BufReader::new(&mut file)).map_err(unreadable))?;
    if size.width == 0 || size.height == 0 {
        return Err(unreadable("no size"));
    }
    let pixels = (size.width as u64).saturating_mul(size.height as u64);
    let per_pixel = match kind {
        // A progressive JPEG keeps its coefficients; the pixels, twice, are at a reduced scale.
        Kind::Jpeg => {
            let long = size.width.max(size.height) as u64;
            let eighths = [1, 2, 4]
                .into_iter()
                .find(|k| long * k >= u64::from(side) * 8);
            3 + 6 * eighths.unwrap_or(8u64).pow(2) / 64
        }
        // Decoded tile by tile when it is a grid, whole when it is not.
        Kind::Heif => 6,
        _ => 7,
    };
    let need = pixels.saturating_mul(per_pixel).saturating_add(length);
    let _permit = match BUDGET.take(need, cancel) {
        Some(permit) => permit,
        None if cancel.is_set() => return Err(unreadable("cancelled")),
        None => return Err(FingerprintError::Unsupported),
    };
    let mut bytes = Vec::with_capacity(length as usize);
    file.seek(SeekFrom::Start(0)).map_err(unreadable)?;
    file.read_to_end(&mut bytes).map_err(unreadable)?;
    drop(file);
    catch(|| match kind {
        Kind::Jpeg => jpeg(&bytes, side, cancel),
        Kind::Heif => heif(&bytes, side, cancel),
        _ => plain(&bytes, kind, cancel),
    })
}

/// Turns a decoder's panic into an unreadable file.
fn catch<T>(work: impl FnOnce() -> Result<T, FingerprintError>) -> Result<T, FingerprintError> {
    catch_unwind(AssertUnwindSafe(work)).unwrap_or_else(|_| Err(unreadable("decoder failed")))
}

/// Each scan of a progressive JPEG goes over the whole picture once more. Programs write
/// about ten; a small file with thousands of them would take hours.
const MOST_SCANS: usize = 100;

/// How many scans a JPEG has.
fn scans(bytes: &[u8]) -> usize {
    let mut scans = 0;
    // Behind the two bytes that every JPEG starts with.
    let mut rest = bytes.get(2..).unwrap_or_default();
    loop {
        match rest {
            [0xFF, 0xFF, ..] => rest = &rest[1..],
            // The end of the picture, which a phone may have put a film behind.
            [0xFF, 0xD9, ..] => return scans,
            [0xFF, marker, high, low, ..] => {
                let length = 2 + usize::from(u16::from_be_bytes([*high, *low]));
                rest = rest.get(length..).unwrap_or_default();
                if *marker == 0xDA {
                    scans += 1;
                    let is_next = |two: &[u8]| two[0] == 0xFF && !matches!(two[1], 0 | 0xD0..=0xD7);
                    let next = rest.windows(2).position(is_next);
                    rest = &rest[next.unwrap_or(rest.len())..];
                }
            }
            _ => return scans,
        }
    }
}

fn jpeg(bytes: &[u8], side: u32, cancel: &Cancel) -> Result<Raster, FingerprintError> {
    use jpeg_decoder::{Decoder, Error, PixelFormat};
    if scans(bytes) > MOST_SCANS {
        return Err(FingerprintError::Unsupported);
    }
    let mut decoder = Decoder::new(Stoppable {
        inner: Cursor::new(bytes),
        cancel: cancel.clone(),
    });
    let run = |decoder: &mut Decoder<_>| -> Result<_, Error> {
        decoder.read_info()?;
        let full = decoder.info().map_or((0, 0), |i| (i.width, i.height));
        let long = f64::from(full.0.max(full.1)).max(1.0);
        let k = (f64::from(side) / long).min(1.0);
        let ask = |length: u16| (f64::from(length) * k).ceil() as u16;
        decoder.scale(ask(full.0), ask(full.1))?;
        Ok((full, decoder.decode()?))
    };
    let (full, pixels) = match run(&mut decoder) {
        Ok(done) => done,
        // CMYK variants and rare codings.
        Err(Error::Unsupported(_)) => return plain(bytes, Kind::Jpeg, cancel),
        Err(error) => return Err(unreadable(error)),
    };
    let info = decoder.info().ok_or_else(|| unreadable("no size"))?;
    let mut rgb = match info.pixel_format {
        PixelFormat::RGB24 => pixels,
        PixelFormat::L8 => pixels.iter().flat_map(|&v| [v; 3]).collect(),
        PixelFormat::L16 | PixelFormat::CMYK32 => return plain(bytes, Kind::Jpeg, cancel),
    };
    if info.pixel_format == PixelFormat::RGB24
        && let Some(profile) = decoder.icc_profile()
    {
        to_srgb(&mut rgb, &profile);
    }
    let turn = decoder
        .exif_data()
        .and_then(|exif| {
            // The marker's data starts at the TIFF header.
            Orientation::from_exif_chunk(exif)
        })
        .unwrap_or(Orientation::NoTransforms);
    let (width, height) = (usize::from(info.width), usize::from(info.height));
    // The scale is one of 1/8, 1/4, 1/2 and 1, with the size rounded up.
    let eighths = [1.0, 2.0, 4.0, 8.0]
        .into_iter()
        .find(|k| (f64::from(full.0) * k / 8.0).ceil() as usize >= width)
        .unwrap_or(8.0);
    Ok(Raster {
        rgb,
        width,
        height,
        cover: (
            f64::from(full.0) * eighths / 8.0,
            f64::from(full.1) * eighths / 8.0,
        ),
        full: (u32::from(full.0), u32::from(full.1)),
        turn,
    })
}

fn heif(bytes: &[u8], side: u32, cancel: &Cancel) -> Result<Raster, FingerprintError> {
    use heifer::{DecodeControl, Error, Options, PreviewOptions};
    let failed = |error: Error| match error {
        Error::Unsupported(_) => FingerprintError::Unsupported,
        error => unreadable(error),
    };
    // A burst or an animation is more than the one picture we would compare.
    if heifer::HeifFile::parse(bytes)
        .map_err(unreadable)?
        .top_level_image_ids()
        .len()
        > 1
        || heifer::read_sequence(bytes)
            .ok()
            .flatten()
            .is_some_and(|s| s.frames.len() > 1)
    {
        return Err(FingerprintError::Unsupported);
    }
    let info = heifer::read_info(bytes).map_err(failed)?;
    let (w, h) = (info.width, info.height);
    // Only a whole divisor averages every pixel evenly.
    let by = (1..=(w.max(h) / side.max(1)).max(1))
        .rev()
        .find(|k| w % k == 0 && h % k == 0)
        .unwrap_or(1);
    let options = PreviewOptions::new(w / by, h / by).with_decode_options(
        Options::new()
            .with_max_threads(1)
            .with_fallback_to_coded_color(true),
    );
    let stop = DecodeControl::new();
    let control = {
        let (stop, cancel) = (stop.clone(), cancel.clone());
        stop.clone().with_progress(move |_| {
            if cancel.is_set() {
                stop.cancel();
            }
        })
    };
    let image =
        heifer::decode_preview_rgba8_with_control(bytes, &options, &control).map_err(failed)?;
    let (width, height) = (image.width, image.height);
    let mut rgb = Vec::with_capacity(width as usize * height as usize * 3);
    rgb.extend(image.data.as_chunks::<4>().0.iter().flat_map(on_white));
    Ok(Raster {
        rgb,
        width: width as usize,
        height: height as usize,
        cover: (f64::from(width), f64::from(height)),
        full: (w, h),
        turn: Orientation::NoTransforms,
    })
}

/// Everything the `image` crate reads, always whole.
fn plain(bytes: &[u8], kind: Kind, cancel: &Cancel) -> Result<Raster, FingerprintError> {
    use image::ImageFormat;
    let failed = |error: image::ImageError| match error {
        image::ImageError::Unsupported(_) | image::ImageError::Limits(_) => {
            FingerprintError::Unsupported
        }
        error => unreadable(error),
    };
    let source = || Stoppable {
        inner: Cursor::new(bytes),
        cancel: cancel.clone(),
    };
    let (format, moves) = match kind {
        Kind::Jpeg => (ImageFormat::Jpeg, false),
        Kind::Bmp => (ImageFormat::Bmp, false),
        Kind::Tiff => (ImageFormat::Tiff, more_pages(bytes)),
        Kind::Png => (
            ImageFormat::Png,
            image::codecs::png::PngDecoder::new(BufReader::new(source()))
                .and_then(|d| d.is_apng())
                .map_err(failed)?,
        ),
        Kind::Webp => (
            ImageFormat::WebP,
            image::codecs::webp::WebPDecoder::new(BufReader::new(source()))
                .map_err(failed)?
                .has_animation(),
        ),
        Kind::Gif => (
            ImageFormat::Gif,
            image::codecs::gif::GifDecoder::new(BufReader::new(source()))
                .map_err(failed)?
                .into_frames()
                .take(2)
                .count()
                > 1,
        ),
        Kind::Heif => return Err(FingerprintError::Unsupported),
    };
    // Its first frame or page alone says nothing about the others.
    if moves {
        return Err(FingerprintError::Unsupported);
    }
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(MEMORY);
    let mut reader = ImageReader::with_format(BufReader::new(source()), format);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(failed)?;
    if decoder.total_bytes() > MEMORY {
        return Err(FingerprintError::Unsupported);
    }
    let turn = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let profile = decoder.icc_profile().ok().flatten();
    let grey = !decoder.color_type().has_color();
    let image = DynamicImage::from_decoder(decoder).map_err(failed)?;
    let mut rgb = if image.color().has_alpha() {
        let rgba = image.into_rgba8();
        let (w, h) = rgba.dimensions();
        let flat = rgba
            .as_raw()
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(on_white)
            .collect();
        RgbImage::from_raw(w, h, flat).ok_or_else(|| unreadable("wrong size"))?
    } else {
        image.into_rgb8()
    };
    if let (Some(profile), false) = (profile, grey) {
        to_srgb(&mut rgb, &profile);
    }
    Ok(Raster::whole(rgb, turn))
}

/// One RGBA pixel over white, as most programs save a transparent picture to JPEG.
fn on_white(px: &[u8; 4]) -> [u8; 3] {
    let a = u32::from(px[3]);
    let over = |v: u8| ((u32::from(v) * a + 255 * (255 - a) + 127) / 255) as u8;
    [over(px[0]), over(px[1]), over(px[2])]
}

/// Converts pixels from the colours of `profile`. Phones save in Display P3, and
/// the copies other programs make are mostly sRGB. Left as they are when the
/// profile makes no sense.
fn to_srgb(rgb: &mut [u8], profile: &[u8]) {
    use moxcms::{ColorProfile, DataColorSpace, Layout, TransformOptions};
    let Ok(from) = ColorProfile::new_from_slice(profile) else {
        return;
    };
    if from.color_space != DataColorSpace::Rgb {
        return;
    }
    let Ok(transform) = from.create_transform_8bit(
        Layout::Rgb,
        &ColorProfile::new_srgb(),
        Layout::Rgb,
        TransformOptions::default(),
    ) else {
        return;
    };
    let mut converted = Vec::new();
    for part in rgb.chunks_mut(3 << 14) {
        converted.resize(part.len(), 0);
        if transform.transform(part, &mut converted).is_err() {
            return;
        }
        part.copy_from_slice(&converted);
    }
}

/// Whether a TIFF holds a second page that is not just a thumbnail of the first.
fn more_pages(bytes: &[u8]) -> bool {
    let little = bytes.first() == Some(&b'I');
    let number = |at: u64, length: usize| -> Option<u64> {
        let at = usize::try_from(at).ok()?;
        let field = bytes.get(at..at.checked_add(length)?)?;
        let add = |n: u64, b: &u8| n << 8 | u64::from(*b);
        Some(if little {
            field.iter().rev().fold(0, add)
        } else {
            field.iter().fold(0, add)
        })
    };
    let look = || -> Option<bool> {
        let big = number(2, 2)? == 43;
        // Sizes of: an offset, the entry count, one entry.
        let (offset, count, entry) = if big { (8, 8, 20) } else { (4, 2, 12) };
        let first = number(if big { 8 } else { 4 }, offset)?;
        let entries = number(first, count)?;
        let after = first
            .checked_add(count as u64)?
            .checked_add(entries.checked_mul(entry)?)?;
        let second = number(after, offset)?;
        if second == 0 {
            return Some(false);
        }
        let entries = number(second, count)?.min(200);
        let reduced = (0..entries).any(|i| {
            let at = second + count as u64 + i * entry;
            let value = at + if big { 12 } else { 8 };
            // NewSubfileType, with the bit for "a smaller version of another page".
            number(at, 2) == Some(254) && number(value, 4).is_some_and(|v| v & 1 == 1)
        });
        Some(!reduced)
    };
    look().unwrap_or(false)
}
