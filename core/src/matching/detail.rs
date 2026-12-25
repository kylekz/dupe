//! Comparing two pictures closely enough to act on the answer without a person looking.
//!
//! Both are brought to one size, a little below the smaller one's. What is then
//! left between them is explained away step by step, and each step can say no:
//!
//! 1. A shift, a stretch or a turn is a second shot or a crop. It is measured to a
//!    hundredth of a pixel from the whole picture at once, so half a pixel is plenty.
//! 2. A change of brightness, contrast or colour over the whole picture is an edit. So is
//!    a change of sharpness, unless one of the two is smaller: programs shrink pictures
//!    with different filters.
//! 3. What remains must be the noise that saving again leaves. How strong that is
//!    differs from pair to pair, but within one picture it is about the same wherever
//!    the picture is about as busy. So each block is held against the others like it, and
//!    one that stands out is a detail that changed: a face that moved, a word, a watermark.
//! 4. Two shots of a scene where nothing moved still have grain of their own.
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
/// there is to it.
const MOVED: f32 = 0.25;

/// The side of the smallest block, in pixels compared.
const CELL: usize = 4;

/// Sides of the blocks that must not stand out, in cells, and by how many times: in a copy
/// of the same size, and in one made smaller, where filters differ along fine lines.
/// The small ones find a word or an eye, the large ones a face made smoother.
const BLOCKS: [(usize, f32, f32); 5] = [
    (1, 4.2, 5.4),
    (2, 3.2, 4.2),
    (4, 2.6, 3.6),
    (8, 2.6, 3.1),
    (16, 2.5, 3.0),
];

/// What is left between two pictures.
struct Difference {
    same_size: bool,
    /// How many pixels were compared, and how wide that is against the smaller picture.
    pixels: u32,
    scale: f32,
    /// How far the picture moved anywhere, in pixels compared.
    moved: f32,
    /// Change of contrast (parts) and of brightness (levels).
    contrast: f32,
    brightness: f32,
    /// The largest change of brightness among pixels of about one brightness.
    tone: f32,
    /// How bright the first picture is, and how much that varies over large blocks.
    level: f32,
    spread: f32,
    /// Change of sharpness: 1 is as much as a light blur.
    sharpness: f32,
    /// The typical noise in smooth places (levels), and in busy ones (parts of the texture).
    noise: f32,
    roughness: f32,
    /// By how many times the block that stands out most does, for each of [`BLOCKS`].
    stands_out: [f32; BLOCKS.len()],
    /// In the smoother places, as variances: what is left between the pictures, what there
    /// is to see in the smoother of the two, and how much of that the other one has not.
    grain: f32,
    fine: f32,
    own: f32,
    /// Change of colour: see [`Colour`].
    tint: f32,
    saturation: f32,
    patch: f32,
    spot: f32,
    /// Of 16 parts of the picture, how many have something in them to compare.
    parts: usize,
    /// It is a page of text, or a screen of it.
    page: bool,
    /// File size in bits for each pixel compared, of the smaller file.
    bits: f32,
    /// The smaller file's size against the larger one's.
    even: f32,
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
    /// At most `most` pixels of each.
    fn new(small: &Picture, large: &Picture, most: f64) -> Self {
        let (w, h) = (f64::from(small.size.0), f64::from(small.size.1));
        let k = SCALE.min((most / (w * h)).sqrt());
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
    /// How strong the change of sharpness is over the whole picture, in levels.
    sharpened: f64,
    /// What they do not explain, for each pixel.
    left: Vec<f32>,
}

impl Fit {
    /// Least squares over every other line, which is plenty. `None` when the picture does
    /// not determine it.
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
        for y in (1..h - 1).step_by(2) {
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
        let counted = (w * h) as f64 / 2.0;
        for i in 0..TERMS {
            // Keeps a term that nothing in the picture speaks for at zero.
            squares[i][i] += 1e-3 * counted;
            for j in 0..i {
                squares[i][j] = squares[j][i];
            }
        }
        let strength = [7, 8].map(|i| squares[i][i] / counted);
        let terms = solve(squares, change)?;
        let sharpened = terms[7].powi(2) * strength[0] + terms[8].powi(2) * strength[1];
        let small = terms.map(|t| t as f32);
        let mut left = vec![0f32; w * h];
        for y in 1..h - 1 {
            for x in 1..w - 1 {
                let explained: f32 = terms_at(x, y).iter().zip(small).map(|(a, b)| a * b).sum();
                left[y * w + x] = pair.b[y * w + x] - pair.a[y * w + x] - explained;
            }
        }
        Some(Self {
            terms,
            sharpened: sharpened.sqrt(),
            left,
        })
    }

    fn moved(&self) -> f32 {
        self.terms[..5].iter().fold(0f64, |m, t| m.max(t.abs())) as f32
    }

    /// 1 is as much as a light blur. Where there is little to be sharp but grain, losing
    /// that looks like a blur too, and counts for no more than anyone can see of it.
    fn sharpness(&self) -> f32 {
        let most = self.terms[7].abs().max(self.terms[8].abs());
        most.min(self.sharpened / 2.4) as f32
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

    /// (texture, difference) of each block, smoothest first.
    fn by_texture(&self) -> Vec<(f32, f32)> {
        let blocks = self.sums.iter();
        let mut order: Vec<_> = blocks.map(|s| (s.texture(), s.unexplained())).collect();
        order.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
        order
    }

    /// By how many times the difference of one block of `side` x `side` cells exceeds what
    /// is usual in blocks as busy as it.
    fn stands_out(&self, side: usize) -> f32 {
        /// Anything below counts as this much, so that nothing is made of the last bit.
        const FLOOR: f32 = 0.35;
        // So few of a size say nothing about what is usual.
        if side * 4 > self.across.min(self.down) {
            return 0.0;
        }
        let mut order = self.of(side, (side / 4).max(1)).by_texture();
        for (texture, difference) in &mut order {
            (*texture, *difference) = ((*texture + 1.0).ln(), (*difference + FLOOR).ln());
        }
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
}

fn median(values: &mut [f32]) -> f32 {
    if values.is_empty() {
        return 0.0;
    }
    let middle = values.len() / 2;
    *values.select_nth_unstable_by(middle, f32::total_cmp).1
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
        let apart = |a: &[Vec<f32>; 2], i: usize, b: &[Vec<f32>; 2], j: usize| {
            (b[0][j] - a[0][i]).hypot(b[1][j] - a[1][i])
        };
        // How much the colour changes from a small block to those around it.
        let across = w / 4;
        let edge = |means: &[Vec<f32>; 2], i: usize| {
            let near = [1, across - 1, across, across + 1];
            let near = near.map(|by| [i.checked_sub(by), Some(i + by)]);
            (near.into_iter().flatten().flatten())
                .filter(|&j| j < means[0].len())
                .fold(0f32, |most, j| most.max(apart(means, i, means, j)))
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
            patch: (0..a[0].len()).fold(0.0, |most, i| most.max(apart(&a, i, &b, i))),
            // Between two strong colours, programs that store colour at half the size and
            // then shrink it get it wrong by a little of what lies between them.
            spot: (0..fine_a[0].len()).fold(0.0, |most, i| {
                let between = edge(&fine_a, i).min(edge(&fine_b, i));
                most.max(apart(&fine_a, i, &fine_b, i) / (1.0 + between / 90.0))
            }),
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

/// Both pictures at one size with a `part` of the most pixels, what a few numbers for the
/// whole picture explain, and what is left in each cell.
fn explained(small: &Picture, large: &Picture, part: u32) -> Option<(Pair, Fit, Blocks)> {
    let pair = Pair::new(small, large, MOST_PIXELS / f64::from(part));
    let fit = Fit::of(&pair)?;
    let cells = Blocks::cells(&pair, &fit.left);
    Some((pair, fit, cells))
}

/// Everything there is to know about a pair. `None` when they are clearly not the same:
/// not one shape, or moved; and when one is too small to say anything.
fn difference(a: &Picture, b: &Picture) -> Option<Difference> {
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
    // Most shots of a burst differ enough to be told apart at a ninth of the pixels.
    if pixels(small) > MOST_PIXELS as u64 {
        let (_, fit, cells) = explained(small, large, 9)?;
        let changed = |&(side, _, limit): &(usize, f32, f32)| cells.stands_out(side) > 1.3 * limit;
        if fit.moved() > MOVED / 3.0 || BLOCKS[..3].iter().any(changed) {
            return None;
        }
    }
    let (pair, fit, cells) = explained(small, large, 1)?;
    if fit.moved() > MOVED {
        return None;
    }
    let blocks = cells.of(2, 1);
    let order = blocks.by_texture();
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
        same_size: small.size == large.size,
        pixels: (pair.width * pair.height) as u32,
        scale: pair.width as f32 / small.size.0 as f32,
        moved: fit.moved(),
        contrast: tone.contrast,
        brightness: tone.brightness,
        tone: tone.worst,
        level: tone.level,
        spread: tone.spread,
        sharpness: fit.sharpness(),
        noise: noise.sqrt(),
        roughness: roughness.sqrt(),
        stands_out: BLOCKS.map(|(side, ..)| cells.stands_out(side)),
        grain: grain as f32,
        fine: va.min(vb) as f32,
        own: ((grain - (va - vb).abs()) / 2.0) as f32,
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
        self.worst() + self.noise + self.moved + self.brightness.abs()
    }

    /// The block that stands out most, against its limit in [`BLOCKS`].
    fn worst(&self) -> f32 {
        let blocks = self.stands_out.iter().zip(BLOCKS);
        blocks.fold(0.0, |worst, (by, (_, limit, _))| worst.max(by / limit))
    }

    /// Whether all that is left is what saving a photo again leaves.
    fn is_noise(&self) -> bool {
        !self.blank()
            && self.is_still(0.07)
            && if self.same_size {
                // Nothing makes a copy of the same size sharper or softer but a little loss
                // of the finest detail, of which less is seen the smaller it is compared.
                self.sharpness <= 0.6 * self.scale && self.worst() <= 1.0 && self.has_no_own_grain()
            } else {
                self.sharpness <= 0.6 && self.shrinking_explains_it() && self.grain_is_kept()
            }
    }

    /// The same for a frame of a video. Those are encoded far more roughly, and five
    /// have to match.
    fn is_noise_of_video(&self) -> bool {
        !self.blank() && self.is_still(MOVED) && self.sharpness <= 1.2 && self.worst() <= 1.65
    }

    /// Steps 1 and 2: nothing changed over the whole picture.
    fn is_still(&self, moved: f32) -> bool {
        self.moved <= moved
            && self.contrast.abs() <= 0.012
            && self.brightness.abs() <= 1.0
            && self.tone <= 1.8
            // In the dark, less colour is as much of a change.
            && self.tint <= 0.75 * (self.level / 64.0).clamp(0.3, 1.0)
            && self.saturation.abs() <= 0.06
            && self.patch <= 3.5
            && self.spot <= 9.0
    }

    /// Whether no block stands out more than one does in a copy made smaller. A changed
    /// detail shows less there, the more so the fewer pixels are left to show it and the
    /// more noise there is.
    fn shrinking_explains_it(&self) -> bool {
        // A digit of small print can change without leaving a trace.
        !self.page && {
            let few = (self.pixels as f32 / 400_000.0).sqrt().clamp(0.4, 1.0);
            let clear = 2.2 / (self.noise + 20.0 * self.roughness).max(0.1);
            let small = few * clear.clamp(1.0, 1.6);
            let mut blocks = self.stands_out.iter().zip(BLOCKS);
            blocks.all(|(&by, (side, _, limit))| by <= if side < 4 { limit * small } else { limit })
        }
    }

    /// The grain of a photo is new in every shot, and copied by every copy. Saving again
    /// takes some of it away and rounds the rest, so what is left between the two is mostly
    /// what the copy lost. Two shots each have grain that the other has not.
    fn has_no_own_grain(&self) -> bool {
        // Two files of one weight that differ at all came from the camera that way. Rounding
        // shows less the smaller the pictures are compared, and is never much of what the
        // copy still has.
        let times = if self.even > 0.9 { 1.0 } else { 7.0 };
        let rounding = times * self.scale.powi(3).max(self.fine / 600.0);
        self.own <= rounding.min((0.18 * self.fine).max(0.4))
    }

    /// The same for a copy made smaller, which has less grain anyway: how much of it can be
    /// gone depends on how small the file is, by half for about each bit less for a pixel.
    fn grain_is_kept(&self) -> bool {
        let lost = (1.1 * (-1.15 * (self.bits - 1.2)).exp2()).max(0.02);
        self.grain <= (self.fine * lost).max(0.4)
    }
}

/// Of 16 parts of a picture, those that must have something in them.
const FEWEST_PARTS: usize = 4;
