//! What a picture looks like, small enough to compare with thousands of others.

use std::path::Path;

use image::RgbImage;

use crate::Format;

mod decode;
#[cfg(test)]
mod tests;

pub(crate) use decode::{Cancel, decode};

/// The side of [`Fingerprint::gray`].
pub const SIDE: usize = 64;

/// The side a picture is stretched to on its way to a [`Fingerprint`].
const SQUARE: u32 = 2 * SIDE as u32;

/// The side of each half of [`Fingerprint::colour`].
pub const COLOUR_SIDE: usize = 16;

/// A picture boiled down: turned upright, stretched to a square.
#[derive(Debug, Clone, PartialEq)]
pub struct Fingerprint {
    /// A 64-bit difference hash, for finding candidates.
    pub hash: u64,
    /// `SIDE * SIDE` luma samples, for telling a re-save from a second shot.
    pub gray: Vec<u8>,
    /// Blue then red difference, `COLOUR_SIDE * COLOUR_SIDE` each: a black and
    /// white version has the same `gray` as the picture it was made from.
    pub colour: Vec<u8>,
    /// Width / height of the upright picture.
    pub aspect: f32,
    /// The upright picture's own width and height in pixels.
    pub size: (u32, u32),
}

#[derive(Debug)]
pub enum FingerprintError {
    /// dupe cannot decode this format (most RAW files), or the file holds more
    /// than one picture (an animation, a burst, a scan of many pages): compare
    /// it byte for byte only.
    Unsupported,
    /// The file is damaged or could not be read.
    Unreadable(String),
}

/// Decodes the photo at `path` (JPEG at a reduced scale) and fingerprints it.
pub fn photo(path: &Path, format: Format) -> Result<Fingerprint, FingerprintError> {
    photo_or_stop(path, format, &Cancel::default())
}

/// As [`photo`], giving up soon after `cancel` is set.
pub(crate) fn photo_or_stop(
    path: &Path,
    format: Format,
    cancel: &Cancel,
) -> Result<Fingerprint, FingerprintError> {
    let raster = decode(path, format, 4 * SIDE as u32, cancel)?;
    let square = raster.resized(SQUARE, SQUARE);
    Ok(Fingerprint::of(&Picture::from_image(
        &square,
        raster.size(),
        0,
    )))
}

/// Luma and the two colour differences of an 8-bit sRGB pixel (JPEG's own formula).
fn ycc(px: &[u8; 3]) -> [f32; 3] {
    let (r, g, b) = (f32::from(px[0]), f32::from(px[1]), f32::from(px[2]));
    let y = 0.299 * r + 0.587 * g + 0.114 * b;
    [y, 128.0 + (b - y) * 0.564_334, 128.0 + (r - y) * 0.713_267]
}

impl Fingerprint {
    pub(crate) fn of(picture: &Picture) -> Self {
        let luma = picture.luma.averaged(SIDE);
        let [blue, red] = &picture.colour;
        let round = |v: &f32| (v + 0.5) as u8;
        Self {
            hash: hash(&luma),
            gray: luma.iter().map(round).collect(),
            colour: [blue, red]
                .into_iter()
                .flat_map(|plane| plane.averaged(COLOUR_SIDE))
                .map(|v| round(&v))
                .collect(),
            aspect: picture.size.0 as f32 / picture.size.1.max(1) as f32,
            size: picture.size,
        }
    }
}

/// Whether each of 8 x 8 cells is brighter than the one to its left, on a 9 x 8 grid.
fn hash(luma: &[f32]) -> u64 {
    let mut cells = [[0f32; 9]; 8];
    for (y, row) in cells.iter_mut().enumerate() {
        for (x, cell) in row.iter_mut().enumerate() {
            let (left, right) = (x * SIDE / 9, (x + 1) * SIDE / 9);
            for line in luma.as_chunks::<SIDE>().0.iter().skip(y * 8).take(8) {
                *cell += line[left..right].iter().sum::<f32>() / (right - left) as f32;
            }
        }
    }
    let mut hash = 0;
    for row in cells {
        for pair in row.windows(2) {
            hash = hash << 1 | u64::from(pair[1] > pair[0]);
        }
    }
    hash
}

/// The most pixels a [`Picture`] holds.
const PICTURE_PIXELS: f64 = 2_250_000.0;

/// A picture kept large enough to see small differences in, upright, as luma
/// and half-size colour.
pub(crate) struct Picture {
    /// The picture's own size in pixels.
    pub(crate) size: (u32, u32),
    /// The size of its file in bytes, which bounds how much detail it can hold.
    pub(crate) file_size: u64,
    pub(crate) luma: Plane,
    /// Blue and red difference, at half the width and height of `luma`.
    pub(crate) colour: [Plane; 2],
}

/// One channel of a picture.
pub(crate) struct Plane {
    pub(crate) width: usize,
    pub(crate) height: usize,
    pub(crate) data: Vec<u8>,
}

impl Plane {
    /// Stretched to a square, each sample the average of what it covers.
    fn averaged(&self, side: usize) -> Vec<f32> {
        let across = decode::spans(self.width as f64, self.width, side);
        let down = decode::spans(self.height as f64, self.height, side);
        let mut out = vec![0f32; side * side];
        for (line, (y, ws)) in out.chunks_exact_mut(side).zip(&down) {
            for (row, &k) in self.data.chunks_exact(self.width).skip(*y).zip(ws) {
                for (o, (x, ws)) in line.iter_mut().zip(&across) {
                    let sum: f32 = row[*x..]
                        .iter()
                        .zip(ws)
                        .map(|(&v, &k)| f32::from(v) * k)
                        .sum();
                    *o += sum * k;
                }
            }
        }
        out
    }
}

impl Picture {
    pub(crate) fn load(
        path: &Path,
        format: Format,
        cancel: &Cancel,
    ) -> Result<Self, FingerprintError> {
        // Much more than the grid pictures are compared on (see `matching::detail`): a JPEG
        // decoded at a reduced scale differs from the same picture made smaller.
        let raster = decode(path, format, 3000, cancel)?;
        let file_size = std::fs::metadata(path)
            .map_err(|e| FingerprintError::Unreadable(e.to_string()))?
            .len();
        let size = raster.size();
        let pixels = f64::from(size.0) * f64::from(size.1);
        let k = (PICTURE_PIXELS / pixels).sqrt().min(1.0);
        let side = |length: u32| ((f64::from(length) * k).round() as u32).max(1);
        let image = raster.resized(side(size.0), side(size.1));
        Ok(Self::from_image(&image, size, file_size))
    }

    fn from_image(image: &RgbImage, size: (u32, u32), file_size: u64) -> Self {
        let (width, height) = (image.width() as usize, image.height() as usize);
        let (half_w, half_h) = (width.div_ceil(2), height.div_ceil(2));
        let mut luma = Vec::with_capacity(width * height);
        let mut sums = vec![[0f32; 3]; half_w * half_h];
        for (y, line) in image.as_raw().chunks_exact(width * 3).enumerate() {
            let sums = &mut sums[y / 2 * half_w..];
            for (x, px) in line.as_chunks::<3>().0.iter().enumerate() {
                let [l, cb, cr] = ycc(px);
                luma.push((l + 0.5) as u8);
                let sum = &mut sums[x / 2];
                *sum = [sum[0] + cb, sum[1] + cr, sum[2] + 1.0];
            }
        }
        let half = |channel: usize| Plane {
            width: half_w,
            height: half_h,
            data: sums
                .iter()
                .map(|s| (s[channel] / s[2] + 0.5) as u8)
                .collect(),
        };
        Self {
            size,
            file_size,
            colour: [half(0), half(1)],
            luma: Plane {
                width,
                height,
                data: luma,
            },
        }
    }

    /// Roughly the memory it takes.
    pub(crate) fn bytes(&self) -> usize {
        self.luma.data.len() * 3 / 2
    }
}
