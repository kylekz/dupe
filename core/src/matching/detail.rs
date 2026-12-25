//! Comparing two pictures closely enough to act on the answer without a person looking.
//!
//! Both are brought to one size, a little below the smaller one's. What is then
//! left between them is explained away step by step, and each step can say no:
//!
//! 1. A shift, a stretch or a turn is a second shot or a crop. It is measured to a
//!    hundredth of a pixel from the whole picture at once, so half a pixel is plenty.
//! 2. A change of brightness, contrast or colour over the whole picture is an edit.
//!    A change of sharpness is not: programs shrink pictures with different filters.
//! 3. What remains must be the noise that saving again leaves. How strong that is
//!    differs from pair to pair, but within one picture it is about the same wherever
//!    the picture is about as busy. So each small block is held against the others like
//!    it, and one that stands out is a detail that changed: a face that moved, a word,
//!    a watermark.
//!
//! A picture with too little in it for these steps to mean anything (a blank page, the
//! inside of a lens cap, the moon) is never said to be the same.

use crate::{
    fingerprint::{Picture, Plane},
    video::Clip,
};

/// Pictures are compared at this part of the smaller one's width and height. Near its
/// own size, the shrinking filter and the JPEG blocks of a small copy are too loud.
const SCALE: f64 = 0.7;

/// The most pixels compared.
const MOST_PIXELS: f64 = 750_000.0;

/// A thumbnail with fewer pixels than this does not show which shot of a burst it is of.
const THUMBNAIL: u64 = 40_000;

/// What moved further than this, in pixels compared, is another picture whatever else
/// there is to it. Most shots of a burst are told apart here, at half the work.
const MOVED: f32 = 0.25;

/// The side of the smallest block, in pixels compared.
const CELL: usize = 4;

/// Sides of the blocks that must not stand out, in cells, and by how many times.
const BLOCKS: [(usize, f32); 3] = [(1, 3.6), (2, 2.8), (4, 2.4)];

/// What is left between two pictures.
#[derive(Debug, Default, Clone, Copy)]
pub(super) struct Difference {
    /// The smaller picture's width against the larger one's, and how many pixels were compared.
    pub(super) scale: f32,
    pub(super) pixels: u32,
    /// How far the picture moved anywhere, in pixels compared.
    pub(super) moved: f32,
    /// Change of contrast (parts) and of brightness (levels).
    pub(super) contrast: f32,
    pub(super) brightness: f32,
    /// The largest change of brightness among pixels of about one brightness.
    pub(super) tone: f32,
    /// How bright the first picture is, and how much that varies over large blocks.
    pub(super) level: f32,
    pub(super) spread: f32,
    /// Change of sharpness: 1 is as much as a light blur.
    pub(super) sharpness: f32,
    /// The typical noise in smooth places (levels), and in busy ones (parts of the texture).
    pub(super) noise: f32,
    pub(super) roughness: f32,
    /// The block that stands out most, against its limit in [`BLOCKS`].
    pub(super) worst: f32,
    /// In the smoother places, as variances: what is left between the pictures, and what
    /// there is to see in the smoother of the two.
    pub(super) grain: f32,
    pub(super) fine: f32,
    /// Change of colour: see [`Colour`].
    pub(super) tint: f32,
    pub(super) saturation: f32,
    pub(super) patch: f32,
    pub(super) spot: f32,
    /// Of 16 parts of the picture, how many have something in them to compare.
    pub(super) parts: usize,
    /// It is a page of text, or a screen of it.
    pub(super) page: bool,
    /// File size in bits for each pixel compared, of the smaller file.
    pub(super) bits: f32,
    /// The smaller file's size against the larger one's.
    pub(super) even: f32,
}

/// Both pictures at one size.
struct Pair {
    width: usize,
    height: usize,
    a: Vec<f32>,
    b: Vec<f32>,
    /// What is in both: their average.
    both: Vec<f32>,
}

impl Pair {
    fn new(small: &Picture, large: &Picture) -> Self {
        let (w, h) = (f64::from(small.size.0), f64::from(small.size.1));
        let k = SCALE.min((MOST_PIXELS / (w * h)).sqrt());
        let side = |length: f64| ((length * k).round() as usize).max(8 * CELL);
        let (width, height) = (side(w), side(h));
        let a = resample(&small.luma, width, height);
        let b = resample(&large.luma, width, height);
        let both = a.iter().zip(&b).map(|(a, b)| (a + b) / 2.0).collect();
        Self {
            width,
            height,
            a,
            b,
            both,
        }
    }
}

/// Whether both sizes are one shape: rounding to whole pixels is all that may differ.
fn one_shape(a: (u32, u32), b: (u32, u32)) -> bool {
    let [aw, ah, bw, bh] = [a.0, a.1, b.0, b.1].map(f64::from);
    let off = |w: f64, h: f64, by_w: f64, by_h: f64| {
        // The best guess of one side from the other three.
        (w - h * by_w / by_h).abs().min((h - w * by_h / by_w).abs())
    };
    off(aw, ah, bw, bh).min(off(bw, bh, aw, ah)) <= 1.01
}

const TERMS: usize = 9;

/// The change from one picture to the other that a few numbers for the whole picture explain.
struct Fit {
    /// Shift right and down, stretch across and down, turn, contrast, brightness, and
    /// two bands of sharpness.
    terms: [f64; TERMS],
    /// What they do not explain, for each pixel.
    left: Vec<f32>,
}

impl Fit {
    /// Least squares over all pixels. `None` when the picture does not determine it.
    fn of(pair: &Pair) -> Option<Self> {
        let (w, h) = (pair.width, pair.height);
        let soft = blurred(&pair.both, w, h);
        let softer = blurred(&soft, w, h);
        let (half_w, half_h) = (w as f32 / 2.0, h as f32 / 2.0);
        let terms_at = |x: usize, y: usize| -> [f32; TERMS] {
            let i = y * w + x;
            let slope_x = (pair.both[i + 1] - pair.both[i - 1]) / 2.0;
            let slope_y = (pair.both[i + w] - pair.both[i - w]) / 2.0;
            // From the middle, in half widths, so that each term is in pixels at the edge.
            let u = (x as f32 + 0.5 - half_w) / half_w;
            let v = (y as f32 + 0.5 - half_h) / half_w;
            [
                slope_x,
                slope_y,
                slope_x * u,
                slope_y * v,
                slope_y * u - slope_x * v,
                pair.both[i] - 128.0,
                1.0,
                pair.both[i] - soft[i],
                soft[i] - softer[i],
            ]
        };
        let mut squares = [[0f64; TERMS]; TERMS];
        let mut change = [0f64; TERMS];
        for y in 1..h - 1 {
            // A row at a time in single precision, which is much faster and exact enough.
            let mut row = [[0f32; TERMS]; TERMS];
            let mut row_change = [0f32; TERMS];
            for x in 1..w - 1 {
                let terms = terms_at(x, y);
                let d = pair.b[y * w + x] - pair.a[y * w + x];
                for i in 0..TERMS {
                    for j in i..TERMS {
                        row[i][j] += terms[i] * terms[j];
                    }
                    row_change[i] += terms[i] * d;
                }
            }
            for i in 0..TERMS {
                for j in i..TERMS {
                    squares[i][j] += f64::from(row[i][j]);
                }
                change[i] += f64::from(row_change[i]);
            }
        }
        for i in 0..TERMS {
            // Keeps a term that nothing in the picture speaks for at zero.
            squares[i][i] += 1e-3 * (w * h) as f64;
            for j in 0..i {
                squares[i][j] = squares[j][i];
            }
        }
        let terms = solve(squares, change)?;
        let small = terms.map(|t| t as f32);
        let mut left = vec![0f32; w * h];
        for y in 1..h - 1 {
            for x in 1..w - 1 {
                let explained: f32 = terms_at(x, y).iter().zip(small).map(|(a, b)| a * b).sum();
                left[y * w + x] = pair.b[y * w + x] - pair.a[y * w + x] - explained;
            }
        }
        Some(Self { terms, left })
    }

    fn moved(&self) -> f32 {
        self.terms[..5].iter().fold(0f64, |m, t| m.max(t.abs())) as f32
    }

    fn sharpness(&self) -> f32 {
        self.terms[7].abs().max(self.terms[8].abs()) as f32
    }
}

/// Gaussian elimination with the largest pivot.
fn solve(mut m: [[f64; TERMS]; TERMS], mut v: [f64; TERMS]) -> Option<[f64; TERMS]> {
    for c in 0..TERMS {
        let pivot = (c..TERMS).max_by(|&a, &b| m[a][c].abs().total_cmp(&m[b][c].abs()))?;
        if m[pivot][c].abs() < 1e-9 {
            return None;
        }
        m.swap(c, pivot);
        v.swap(c, pivot);
        for r in 0..TERMS {
            if r != c {
                let factor = m[r][c] / m[c][c];
                for k in c..TERMS {
                    m[r][k] -= factor * m[c][k];
                }
                v[r] -= factor * v[c];
            }
        }
    }
    Some(std::array::from_fn(|i| v[i] / m[i][i]))
}

/// Smooths by one pixel each way; the outermost pixels stay as they are.
fn blurred(from: &[f32], w: usize, h: usize) -> Vec<f32> {
    let mut across = from.to_vec();
    for (line, out) in from.chunks_exact(w).zip(across.chunks_exact_mut(w)) {
        for (three, out) in line.windows(3).zip(&mut out[1..]) {
            *out = (three[0] + 2.0 * three[1] + three[2]) / 4.0;
        }
    }
    let mut both = across.clone();
    for y in 1..h - 1 {
        for x in 0..w {
            let i = y * w + x;
            both[i] = (across[i - w] + 2.0 * across[i] + across[i + w]) / 4.0;
        }
    }
    both
}

/// Scales a plane with a triangle filter as wide as two output pixels, which most
/// other filters agree with once a picture is made this much smaller.
fn resample(plane: &Plane, width: usize, height: usize) -> Vec<f32> {
    fn taps(from: usize, to: usize) -> Vec<(usize, Vec<f32>)> {
        let step = from as f64 / to as f64;
        let reach = step.max(1.0);
        (0..to)
            .map(|i| {
                let middle = (i as f64 + 0.5) * step - 0.5;
                let first = (middle - reach).ceil().max(0.0) as usize;
                let last = ((middle + reach).floor() as usize).min(from - 1);
                let mut weights: Vec<f32> = (first..=last)
                    .map(|x| (1.0 - (x as f64 - middle).abs() / reach).max(0.0) as f32)
                    .collect();
                let sum: f32 = weights.iter().sum();
                weights.iter_mut().for_each(|w| *w /= sum);
                (first, weights)
            })
            .collect()
    }
    if (plane.width, plane.height) == (width, height) {
        return plane.data.iter().map(|&v| f32::from(v)).collect();
    }
    let mut rows = vec![0f32; width * plane.height];
    let across = taps(plane.width, width);
    let lines = plane.data.chunks_exact(plane.width);
    for (line, out) in lines.zip(rows.chunks_exact_mut(width)) {
        for (out, (first, weights)) in out.iter_mut().zip(&across) {
            let taken = line[*first..].iter().zip(weights);
            *out = taken.map(|(&v, &w)| f32::from(v) * w).sum();
        }
    }
    let mut out = vec![0f32; width * height];
    for (line, (first, weights)) in out.chunks_exact_mut(width).zip(taps(plane.height, height)) {
        for (row, weight) in rows.chunks_exact(width).skip(first).zip(weights) {
            for (out, &v) in line.iter_mut().zip(row) {
                *out += v * weight;
            }
        }
    }
    out
}

/// Sums over a block of pixels, from which its averages and variances follow.
#[derive(Clone, Copy, Default)]
struct Sums {
    n: f64,
    left_squared: f64,
    a: f64,
    b: f64,
    aa: f64,
    bb: f64,
}

impl Sums {
    fn add(&mut self, other: &Self) {
        self.n += other.n;
        self.left_squared += other.left_squared;
        self.a += other.a;
        self.b += other.b;
        self.aa += other.aa;
        self.bb += other.bb;
    }

    /// Variance of the first picture and of the second.
    fn variances(&self) -> [f64; 2] {
        let (a, b) = (self.a / self.n, self.b / self.n);
        [self.aa / self.n - a * a, self.bb / self.n - b * b]
    }

    /// How busy the block is, as a variance.
    fn texture(&self) -> f32 {
        let [a, b] = self.variances();
        ((a + b) / 2.0).max(0.0) as f32
    }

    /// The unexplained difference, as a variance.
    fn unexplained(&self) -> f32 {
        (self.left_squared / self.n) as f32
    }
}

/// A grid of blocks.
struct Blocks {
    across: usize,
    down: usize,
    sums: Vec<Sums>,
}

impl Blocks {
    fn cells(pair: &Pair, left: &[f32]) -> Self {
        let (across, down) = (pair.width / CELL, pair.height / CELL);
        let mut sums = vec![Sums::default(); across * down];
        for y in 0..down * CELL {
            for x in 0..across * CELL {
                let i = y * pair.width + x;
                let (a, b) = (f64::from(pair.a[i]), f64::from(pair.b[i]));
                sums[y / CELL * across + x / CELL].add(&Sums {
                    n: 1.0,
                    left_squared: f64::from(left[i] * left[i]),
                    a,
                    b,
                    aa: a * a,
                    bb: b * b,
                });
            }
        }
        Self { across, down, sums }
    }

    /// Blocks of `side` x `side` cells, one starting every `step` cells.
    fn of(&self, side: usize, step: usize) -> Self {
        let across = (self.across - side) / step + 1;
        let down = (self.down - side) / step + 1;
        let mut sums = Vec::with_capacity(across * down);
        for y in 0..down {
            for x in 0..across {
                let mut sum = Sums::default();
                for line in 0..side {
                    let start = (y * step + line) * self.across + x * step;
                    self.sums[start..start + side]
                        .iter()
                        .for_each(|s| sum.add(s));
                }
                sums.push(sum);
            }
        }
        Self { across, down, sums }
    }
}

fn median(values: &mut [f32]) -> f32 {
    if values.is_empty() {
        return 0.0;
    }
    let middle = values.len() / 2;
    *values.select_nth_unstable_by(middle, f32::total_cmp).1
}

/// By how many times the difference of one block exceeds what is usual in blocks as
/// busy as it. `points` are (texture, difference) of each block; anything below
/// `floor` counts as that much, so that nothing is made of the last bit.
fn stands_out(points: &[(f32, f32)], floor: f32) -> f32 {
    let mut order: Vec<(f32, f32)> = points
        .iter()
        .map(|&(texture, difference)| ((texture + 1.0).ln(), (difference + floor).ln()))
        .collect();
    order.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    let parts = (order.len() / 40).clamp(1, 24);
    let usual: Vec<(f32, f32)> = (0..parts)
        .map(|p| {
            let part = &order[order.len() * p / parts..order.len() * (p + 1) / parts];
            let mut differences: Vec<f32> = part.iter().map(|p| p.1).collect();
            (part[part.len() / 2].0, median(&mut differences))
        })
        .collect();
    let expected = |texture: f32| {
        let after = usual.partition_point(|p| p.0 < texture);
        match (after.checked_sub(1).map(|i| usual[i]), usual.get(after)) {
            (Some(a), Some(&b)) => a.1 + (b.1 - a.1) * (texture - a.0) / (b.0 - a.0).max(1e-6),
            // Beyond the busiest, noise keeps growing with the texture.
            (Some(last), None) => last.1 + (texture - last.0).max(0.0),
            (None, first) => first.map_or(0.0, |p| p.1),
        }
    };
    let worst = order
        .iter()
        .map(|&(texture, difference)| difference - expected(texture))
        .fold(0f32, f32::max);
    (worst / 2.0).exp()
}

/// The brightness of large blocks, and how it changed.
struct Tone {
    contrast: f32,
    brightness: f32,
    worst: f32,
    /// The mean and the spread of the first picture's.
    level: f32,
    spread: f32,
}

/// The mean change of brightness of large blocks: contrast and brightness as a line
/// through all of them, and the largest change among those of about one brightness.
/// Large blocks, because sharpening alone changes the contrast of small ones.
fn tone(blocks: &Blocks) -> Tone {
    let points: Vec<(f64, f64)> = blocks.sums.iter().map(|s| (s.a / s.n, s.b / s.n)).collect();
    let n = points.len() as f64;
    let (mean_a, mean_b) = points
        .iter()
        .fold((0.0, 0.0), |m, p| (m.0 + p.0 / n, m.1 + p.1 / n));
    let (mut spread, mut together) = (0.0, 0.0);
    let mut bands = [(0f64, 0usize); 16];
    for (a, b) in &points {
        spread += (a - mean_a) * (a - mean_a);
        together += (a - mean_a) * (b - mean_b);
        let band = &mut bands[((a + b) / 32.0).clamp(0.0, 15.0) as usize];
        *band = (band.0 + b - a, band.1 + 1);
    }
    let contrast = if spread / n > 25.0 {
        together / spread - 1.0
    } else {
        0.0
    };
    let few = (points.len() / 50).max(3);
    let worst = bands
        .iter()
        .filter(|b| b.1 >= few)
        .map(|b| (b.0 / b.1 as f64).abs())
        .fold(0.0, f64::max);
    Tone {
        contrast: contrast as f32,
        brightness: (mean_b - mean_a) as f32,
        worst: worst as f32,
        level: mean_a as f32,
        spread: (spread / n).sqrt() as f32,
    }
}

/// Changes of colour between two pictures.
struct Colour {
    /// Overall.
    tint: f32,
    /// How much more or less colourful, in parts.
    saturation: f32,
    /// Of the worst large block and the worst small one.
    patch: f32,
    spot: f32,
}

impl Colour {
    fn of(small: &Picture, large: &Picture, pair: &Pair) -> Self {
        let (w, h) = ((pair.width / 2).max(16), (pair.height / 2).max(16));
        // Blue and red difference, of each picture, as means over blocks of `side`.
        let means = |picture: &Picture, side: usize| -> [Vec<f32>; 2] {
            let (across, down) = (w / side, h / side);
            [0, 1].map(|c| {
                let plane = resample(&picture.colour[c], w, h);
                let mut means = vec![0f32; across * down];
                for (y, line) in plane.chunks_exact(w).take(down * side).enumerate() {
                    for (x, part) in line.chunks_exact(side).enumerate() {
                        means[y / side * across + x] += part.iter().sum::<f32>();
                    }
                }
                let n = (side * side) as f32;
                means.iter_mut().for_each(|m| *m = *m / n - 128.0);
                means
            })
        };
        let worst = |a: &[Vec<f32>; 2], b: &[Vec<f32>; 2]| {
            (0..a[0].len())
                .map(|i| (b[0][i] - a[0][i]).hypot(b[1][i] - a[1][i]))
                .fold(0f32, f32::max)
        };
        let (fine_a, fine_b) = (means(small, 4), means(large, 4));
        let (a, b) = (means(small, 16), means(large, 16));
        let mean = |v: &[f32]| v.iter().sum::<f32>() / v.len() as f32;
        let tint = [0, 1].map(|c| (mean(&b[c]) - mean(&a[c])).abs());
        let (mut own, mut shared, mut n) = (0f32, 0f32, 0f32);
        for (a, b) in a.iter().flatten().zip(b.iter().flatten()) {
            own += a * a;
            shared += a * b;
            n += 1.0;
        }
        Self {
            tint: tint[0].max(tint[1]),
            // Hardly any colour has no more or less of it.
            saturation: if own / n > 2.25 {
                shared / own - 1.0
            } else {
                0.0
            },
            patch: worst(&a, &b),
            spot: worst(&fine_a, &fine_b),
        }
    }
}

/// Whether a picture is mostly one even tone, and what is not is hard edges: print,
/// or the text of a screen.
fn is_page(luma: &Plane) -> bool {
    const BLOCK: usize = 8;
    let mut tones = [0usize; 256];
    luma.data.iter().for_each(|&v| tones[usize::from(v)] += 1);
    let even = tones.windows(17).map(|w| w.iter().sum::<usize>()).max();
    if even.unwrap_or(0) * 100 < luma.data.len() * 45 {
        return false;
    }
    let (mut busy, mut hard) = (0usize, 0usize);
    for y in (0..luma.height - luma.height % BLOCK).step_by(BLOCK) {
        for x in (0..luma.width - luma.width % BLOCK).step_by(BLOCK) {
            let (mut sum, mut squares) = (0u32, 0u32);
            for line in y..y + BLOCK {
                let start = line * luma.width + x;
                for &v in &luma.data[start..start + BLOCK] {
                    sum += u32::from(v);
                    squares += u32::from(v) * u32::from(v);
                }
            }
            let n = (BLOCK * BLOCK) as f32;
            let variance = squares as f32 / n - (sum as f32 / n).powi(2);
            busy += usize::from(variance > 25.0);
            hard += usize::from(variance > 900.0);
        }
    }
    hard * 100 >= busy * 35
}

/// Everything there is to know about a pair. `None` when they are clearly not the same:
/// not one shape, or moved; and when one is too small to say anything.
pub(super) fn difference(a: &Picture, b: &Picture) -> Option<Difference> {
    let pixels = |p: &Picture| u64::from(p.size.0) * u64::from(p.size.1);
    let (small, large) = if pixels(a) <= pixels(b) {
        (a, b)
    } else {
        (b, a)
    };
    if !one_shape(small.size, large.size) || small.size.0.min(small.size.1) < 48 {
        return None;
    }
    if pixels(small) < pixels(large).min(THUMBNAIL) {
        return None;
    }
    let pair = Pair::new(small, large);
    let fit = Fit::of(&pair)?;
    if fit.moved() > MOVED {
        return None;
    }
    let cells = Blocks::cells(&pair, &fit.left);
    let mut worst = 0f32;
    for (side, limit) in BLOCKS {
        let blocks = cells.of(side, 1);
        let points: Vec<(f32, f32)> = blocks
            .sums
            .iter()
            .map(|s| (s.texture(), s.unexplained()))
            .collect();
        worst = worst.max(stands_out(&points, 0.35) / limit);
    }
    let blocks = cells.of(2, 1);
    let mut order: Vec<(f32, f32)> = blocks
        .sums
        .iter()
        .map(|s| (s.texture(), s.unexplained()))
        .collect();
    order.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    let smooth = &order[..(order.len() * 3 / 10).max(1)];
    let noise = median(&mut smooth.iter().map(|p| p.1).collect::<Vec<_>>());
    let busy = &order[order.len() * 8 / 10..];
    let roughness = median(
        &mut busy
            .iter()
            .map(|p| (p.1 - noise).max(0.0) / p.0.max(1e-3))
            .collect::<Vec<_>>(),
    );
    // Parts of the picture with a few blocks that are clearly more than noise.
    let mut something = [0usize; 16];
    for (i, sum) in blocks.sums.iter().enumerate() {
        if sum.texture() > (16.0 * noise).max(9.0) {
            let (x, y) = (i % blocks.across, i / blocks.across);
            something[y * 4 / blocks.down * 4 + x * 4 / blocks.across] += 1;
        }
    }
    let mut quiet = cells.of(2, 2).sums;
    quiet.sort_by(|a, b| a.texture().total_cmp(&b.texture()));
    quiet.truncate(quiet.len() * 6 / 10);
    let n = quiet.len().max(1) as f64;
    let [va, vb, grain] = quiet.iter().fold([0.0; 3], |sum, s| {
        let [a, b] = s.variances();
        [
            sum[0] + a / n,
            sum[1] + b / n,
            sum[2] + s.left_squared / s.n / n,
        ]
    });
    let tone = tone(&cells.of(4, 4));
    let colour = Colour::of(small, large, &pair);
    Some(Difference {
        scale: (pixels(small) as f64 / pixels(large) as f64).sqrt() as f32,
        pixels: (pair.width * pair.height) as u32,
        moved: fit.moved(),
        contrast: tone.contrast,
        brightness: tone.brightness,
        tone: tone.worst,
        level: tone.level,
        spread: tone.spread,
        sharpness: fit.sharpness(),
        noise: noise.sqrt(),
        roughness: roughness.sqrt(),
        worst,
        grain: grain as f32,
        fine: va.min(vb) as f32,
        tint: colour.tint,
        saturation: colour.saturation,
        patch: colour.patch,
        spot: colour.spot,
        parts: something.iter().filter(|&&n| n >= 3).count(),
        page: is_page(&large.luma),
        bits: small.file_size.min(large.file_size) as f32 * 8.0 / (pair.width * pair.height) as f32,
        even: small.file_size.min(large.file_size) as f32
            / small.file_size.max(large.file_size).max(1) as f32,
    })
}

/// Whether two pictures are the same one, saved twice.
pub(crate) fn same_picture(a: &Picture, b: &Picture) -> bool {
    difference(a, b).is_some_and(|d| d.is_noise())
}

/// Whether two videos of one length are the same one, saved twice.
///
/// Every place looked at must match, at least three must show something, and the sound
/// must be the same. When nothing moves in the picture, the frames are one piece of
/// evidence and not five, so then the sound has to say it too.
pub(crate) fn same_clip(a: &Clip, b: &Clip) -> bool {
    let mut shown = Vec::new();
    for (a, b) in a.places.iter().zip(&b.places) {
        let Some(frame) = a.get(a.len() / 2) else {
            return false;
        };
        // The copy may be a frame or two off.
        let closest = b
            .iter()
            .filter_map(|other| difference(frame, other))
            .min_by(|a, b| a.left().total_cmp(&b.left()));
        match closest {
            Some(d) if d.blank() => {}
            Some(d) if d.is_noise_of_video() => shown.push(frame),
            _ => return false,
        }
    }
    if shown.len() < 3 {
        return false;
    }
    let heard = match (&a.sound, &b.sound) {
        (None, None) => false,
        (Some(a), Some(b)) => match same_sound(a, b) {
            Some(false) => return false,
            heard => heard.is_some(),
        },
        // One of them lost its sound.
        _ => return false,
    };
    let moves = shown
        .iter()
        .any(|frame| difference(shown[0], frame).is_none_or(|d| !d.is_noise_of_video()));
    moves || heard
}

/// The most the sound of a copy may lag, in loudness samples (25 ms each).
const LAG: usize = 4;

/// Whether two recordings get louder and quieter together. `None` when they are too even
/// (silence, a hum) to tell.
fn same_sound(a: &[Vec<f32>], b: &[Vec<f32>]) -> Option<bool> {
    let mut heard = None;
    for (a, b) in a.iter().zip(b) {
        let length = a.len().min(b.len());
        if length < 8 * LAG {
            continue;
        }
        let middle = &a[LAG..length - LAG];
        let n = middle.len() as f32;
        let centred = |v: &[f32]| -> (Vec<f32>, f32) {
            let mean = v.iter().sum::<f32>() / n;
            let v: Vec<f32> = v.iter().map(|x| x - mean).collect();
            let spread = (v.iter().map(|x| x * x).sum::<f32>() / n).sqrt();
            (v, spread)
        };
        let (x, spread_x) = centred(middle);
        let (alike, spread_y) = (0..=2 * LAG)
            .map(|lag| {
                let (y, spread_y) = centred(&b[lag..lag + middle.len()]);
                let shared = x.iter().zip(&y).map(|(x, y)| x * y).sum::<f32>() / n;
                (shared / (spread_x * spread_y).max(1e-6), spread_y)
            })
            .max_by(|a, b| a.0.total_cmp(&b.0))?;
        // Less than 1.5 dB up and down is as good as even.
        match (spread_x > 1.5, spread_y > 1.5) {
            (true, true) if alike >= 0.9 => heard = heard.or(Some(true)),
            (false, false) => {}
            _ => return Some(false),
        }
    }
    heard
}

impl Difference {
    /// Too little in it to compare: nothing in most parts, or only grain.
    fn blank(&self) -> bool {
        self.parts < FEWEST_PARTS || self.spread < 2.0
    }

    /// How much is left, for choosing the closest of a few frames.
    fn left(&self) -> f32 {
        self.worst + self.noise + self.moved + self.brightness.abs()
    }

    /// Whether all that is left is what saving a photo again leaves.
    fn is_noise(&self) -> bool {
        !self.blank() && self.is_still(0.07) && self.worst <= self.limit() && self.grain_is_kept()
    }

    /// The same for a frame of a video. Those are encoded far more roughly, and five
    /// have to match.
    fn is_noise_of_video(&self) -> bool {
        !self.blank() && self.is_still(MOVED) && self.worst <= 1.9
    }

    /// Steps 1 and 2: nothing changed over the whole picture.
    fn is_still(&self, moved: f32) -> bool {
        self.moved <= moved
            && self.contrast.abs() <= 0.012
            && self.brightness.abs() <= 1.0
            && self.tone <= 1.8
            && self.sharpness <= 1.2
            // In the dark, less colour is as much of a change.
            && self.tint <= 0.75 * (self.level / 64.0).clamp(0.3, 1.0)
            && self.saturation.abs() <= 0.06
            && self.patch <= 3.5
            && self.spot <= 9.0
    }

    fn same_size(&self) -> bool {
        self.scale > 0.97
    }

    /// How far a block may stand out. In a copy made smaller a changed detail stands out
    /// less, the more so the fewer pixels are left to show it and the more noise there is.
    fn limit(&self) -> f32 {
        let pixels = self.pixels as f32;
        if self.same_size() {
            return (2.0 * (pixels / 150_000.0).sqrt()).clamp(1.0, 2.0);
        }
        if self.page {
            // A digit of small print can change without leaving a trace.
            return 0.0;
        }
        let clear = 2.2 / (self.noise + 20.0 * self.roughness).max(0.1);
        (1.5 * (pixels / 400_000.0).sqrt()).clamp(0.6, 1.5) * clear.clamp(1.0, 1.6)
    }

    /// The grain of a photo is new in every shot, and copied by every copy. A copy loses
    /// it only where its file is too small to hold it, which it is by half for about each
    /// bit less there is for a pixel.
    fn grain_is_kept(&self) -> bool {
        const UNSEEN: f32 = 0.4;
        // A copy as good as its original is as good as equal to it. Two files of one
        // size and one weight that differ all over came from the camera that way.
        if self.same_size() && self.even > 0.85 {
            return self.grain <= UNSEEN;
        }
        let least = if self.same_size() { 0.006 } else { 0.02 };
        let lost = (1.1 * (-1.15 * (self.bits - 1.2)).exp2()).max(least);
        self.grain <= (self.fine * lost).max(UNSEEN)
    }
}

/// Of 16 parts of a picture, those that must have something in them.
const FEWEST_PARTS: usize = 4;
