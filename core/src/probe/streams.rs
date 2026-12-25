//! Older videos: Windows Media, Flash, and the MPEG streams of camcorders and DVDs.

use super::{
    dates,
    source::{Parsed, Source, Stop, tolerate},
};
use crate::MediaInfo;

// Windows Media

const ASF_FILE: [u8; 16] = *b"\xA1\xDC\xAB\x8C\x47\xA9\xCF\x11\x8E\xE4\x00\xC0\x0C\x20\x53\x65";
const ASF_STREAM: [u8; 16] = *b"\x91\x07\xDC\xB7\xB7\xA9\xCF\x11\x8E\xE6\x00\xC0\x0C\x20\x53\x65";
const ASF_VIDEO: [u8; 16] = *b"\xC0\xEF\x19\xBC\x4D\x5B\xCF\x11\xA8\xFD\x00\x80\x5F\x5C\x44\x2B";

/// Tenths of a microsecond from 1601, where Windows clocks start, to 1970.
const WINDOWS_EPOCH: u64 = 116_444_736_000_000_000;

pub fn windows_media(source: &mut Source, info: &mut MediaInfo) -> Parsed<()> {
    let header = source.whole().first(source.u64le(16)?);
    let mut objects = header.skip(30);
    while objects.len() >= 24 {
        let id = source.bytes::<16>(objects.start)?;
        let len = source.u64le(objects.start + 16)?;
        if len < 24 {
            return Err(Stop::Damaged);
        }
        let at = objects.start + 24;
        if id == ASF_FILE {
            let created = source.u64le(at + 24)?;
            let played = source.u64le(at + 40)? / 10_000;
            let buffered = source.u64le(at + 56)?;
            info.duration_ms = played.checked_sub(buffered).filter(|&ms| ms > 0);
            info.taken_ms = created
                .checked_sub(WINDOWS_EPOCH)
                .and_then(|ticks| dates::unix_ms((ticks / 10_000) as i64));
        } else if id == ASF_STREAM && source.bytes::<16>(at)? == ASF_VIDEO {
            let size = (
                u64::from(source.u32le(at + 54)?),
                u64::from(source.u32le(at + 58)?),
            );
            super::set_size(info, Some(size), false);
        }
        objects = objects.skip(len);
    }
    Ok(())
}

// Flash

pub fn flash(source: &mut Source, info: &mut MediaInfo) -> Parsed<()> {
    let notes = source.some(source.whole(), 4096)?;
    // A name, a type (0 is a number), and the number.
    let number = |name: &str| {
        let key = [name.as_bytes(), &[0]].concat();
        let at = notes.windows(key.len()).position(|bytes| bytes == key)?;
        let value = notes.get(at + key.len()..)?.first_chunk::<8>()?;
        Some(f64::from_be_bytes(*value)).filter(|value| (0.001..1e9).contains(value))
    };
    info.duration_ms = number("duration").map(|seconds| (seconds * 1000.0).round() as u64);
    let size = number("width").zip(number("height"));
    super::set_size(info, size.map(|(w, h)| (w as u64, h as u64)), false);
    Ok(())
}

// MPEG

const HEAD: usize = 512 * 1024;
const TAIL: u64 = 1024 * 1024;
/// Ticks of the MPEG clock, which starts over after 33 bits.
const TICKS_PER_MS: u64 = 90;
const CLOCK_END: u64 = 1 << 33;

/// How the picture's bytes are spread over the file.
#[derive(Clone, Copy)]
pub enum Mpeg {
    /// Plain packets one after the other (`.mpg`, `.vob`).
    Program,
    /// Packets of 188 bytes, each after `extra` more (`.ts`, `.mts`, `.m2ts`).
    Transport { extra: usize },
}

pub fn mpeg(source: &mut Source, kind: Mpeg, info: &mut MediaInfo) -> Parsed<()> {
    let whole = source.whole();
    let head = source.some(whole, HEAD)?;
    let mut picture = Vec::new();
    let mut stream = None;
    let first = clock_times(&head, kind, &mut stream, Some(&mut picture))
        .into_iter()
        .take(8)
        .min();
    if let Some((size, pixel)) = mpeg2_size(&picture).or_else(|| h264_size(&picture)) {
        super::set_size(info, Some(super::square_pixels(size, pixel)), false);
    }

    let mut tail = whole.skip(whole.len().saturating_sub(TAIL));
    if let Mpeg::Transport { extra } = kind {
        let packet = 188 + extra as u64;
        tail.start = tail.start.next_multiple_of(packet);
    }
    let tail = source.some(tail, TAIL as usize)?;
    let times = clock_times(&tail, kind, &mut stream, None);
    info.duration_ms = first.and_then(|first| {
        let since_first = |time: u64| (time + CLOCK_END - first) % CLOCK_END;
        let longest = times.into_iter().map(since_first).max()?;
        // Half the clock's range or more: a tape stopped and started, not a length.
        Some(longest / TICKS_PER_MS).filter(|&ms| ms > 0 && longest < CLOCK_END / 2)
    });
    Ok(())
}

/// The times of the frames of the first video stream in `bytes`, whose own
/// bytes are added to `picture`.
fn clock_times(
    bytes: &[u8],
    kind: Mpeg,
    stream: &mut Option<u16>,
    mut picture: Option<&mut Vec<u8>>,
) -> Vec<u64> {
    let mut times = Vec::new();
    match kind {
        Mpeg::Program => {
            for (at, start) in bytes.windows(4).enumerate() {
                if let &[0, 0, 1, id @ 0xE0..=0xEF] = start
                    && *stream.get_or_insert(u16::from(id)) == u16::from(id)
                {
                    times.extend(packet_time(&bytes[at..]));
                }
            }
            if let Some(picture) = picture {
                picture.extend_from_slice(bytes);
            }
        }
        Mpeg::Transport { extra } => {
            for packet in bytes.chunks_exact(188 + extra) {
                let packet = &packet[extra..];
                if packet[0] != 0x47 {
                    break;
                }
                let id = u16::from_be_bytes([packet[1] & 0x1F, packet[2]]);
                let has_extra_fields = packet[3] & 0x20 != 0;
                let skipped = if has_extra_fields {
                    5 + usize::from(packet[4])
                } else {
                    4
                };
                let payload = packet.get(skipped..).unwrap_or_default();
                let starts = packet[1] & 0x40 != 0;
                if starts
                    && matches!(payload, [0, 0, 1, 0xE0..=0xEF, ..])
                    && *stream.get_or_insert(id) == id
                {
                    times.extend(packet_time(payload));
                }
                if *stream == Some(id)
                    && let Some(picture) = &mut picture
                {
                    picture.extend_from_slice(payload);
                }
            }
        }
    }
    times
}

/// When a packet's frame is shown, if it says.
fn packet_time(packet: &[u8]) -> Option<u64> {
    let mut fields = packet.get(6..)?;
    if fields.first()? & 0xC0 == 0x80 {
        if fields.get(1)? & 0x80 == 0 {
            return None;
        }
        fields = fields.get(3..)?;
    } else {
        // MPEG-1: padding, then sometimes a buffer size, before the time.
        let padding = fields.iter().take(16).take_while(|&&b| b == 0xFF).count();
        fields = fields.get(padding..)?;
        if fields.first()? & 0xC0 == 0x40 {
            fields = fields.get(2..)?;
        }
    }
    let &[a, b, c, d, e] = fields.first_chunk::<5>()?;
    if !matches!(a >> 4, 2 | 3) || a & c & e & 1 == 0 {
        return None;
    }
    let [a, b, c, d, e] = [a, b, c, d, e].map(u64::from);
    Some((a >> 1 & 7) << 30 | b << 22 | (c >> 1) << 15 | d << 7 | e >> 1)
}

type Shape = ((u64, u64), (u64, u64));

/// The picture's size and the shape of its pixels, from an MPEG-1 or MPEG-2 header.
fn mpeg2_size(picture: &[u8]) -> Option<Shape> {
    let at = picture
        .windows(4)
        .position(|start| start == [0, 0, 1, 0xB3])?;
    let &[a, b, c, d] = picture.get(at + 4..)?.first_chunk::<4>()?;
    let [a, b, c] = [a, b, c].map(u64::from);
    let size = (a << 4 | b >> 4, (b & 0xF) << 8 | c);
    // The shape of the whole picture; only MPEG-2, which has a further header, uses 2 to 4 so.
    let further = picture.get(at..)?.windows(4).take(256);
    let mpeg2 = further.into_iter().any(|start| start == [0, 0, 1, 0xB5]);
    let shape = match d >> 4 {
        2 if mpeg2 => (4, 3),
        3 if mpeg2 => (16, 9),
        _ => (size.0, size.1),
    };
    Some((size, (shape.0 * size.1, shape.1 * size.0)))
}

/// The same from an H.264 header.
fn h264_size(picture: &[u8]) -> Option<Shape> {
    let at = picture
        .windows(4)
        .position(|start| start[..3] == [0, 0, 1] && start[3] & 0x9F == 7)?;
    let header = picture.get(at + 4..)?;
    let mut bytes = Vec::new();
    for &byte in header.iter().take(256) {
        // A 3 after two zeros is there only to keep the data from looking like a header.
        if !(byte == 3 && bytes.ends_with(&[0, 0])) {
            bytes.push(byte);
        }
    }
    let mut bits = Bits {
        bytes: &bytes,
        at: 24,
    };
    let profile = *bytes.first()?;
    bits.number()?;
    let mut colour = 1;
    if matches!(
        profile,
        100 | 110 | 122 | 244 | 44 | 83 | 86 | 118 | 128 | 138 | 139 | 134
    ) {
        colour = bits.number()?;
        if colour == 3 {
            bits.take(1)?;
        }
        bits.number()?;
        bits.number()?;
        bits.take(1)?;
        if bits.take(1)? == 1 {
            for list in 0..if colour == 3 { 12 } else { 8 } {
                if bits.take(1)? == 1 {
                    bits.skip_scaling_list(if list < 6 { 16 } else { 64 })?;
                }
            }
        }
    }
    bits.number()?;
    match bits.number()? {
        0 => {
            bits.number()?;
        }
        1 => {
            bits.take(1)?;
            bits.number()?;
            bits.number()?;
            for _ in 0..bits.number()?.min(255) {
                bits.number()?;
            }
        }
        _ => {}
    }
    bits.number()?;
    bits.take(1)?;
    let width = (bits.number()? + 1) * 16;
    let rows = bits.number()? + 1;
    let fields = 2 - bits.take(1)?;
    if fields == 2 {
        bits.take(1)?;
    }
    bits.take(1)?;
    let height = rows * 16 * fields;
    let mut size = (width, height);
    if bits.take(1)? == 1 {
        let [left, right, top, bottom] = [
            bits.number()?,
            bits.number()?,
            bits.number()?,
            bits.number()?,
        ];
        let across = if matches!(colour, 1 | 2) { 2 } else { 1 };
        let down = if colour == 1 { 2 } else { 1 } * fields;
        size = (
            width.checked_sub((left + right) * across)?,
            height.checked_sub((top + bottom) * down)?,
        );
    }
    Some((size, bits.pixel_shape().unwrap_or((1, 1))))
}

struct Bits<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Bits<'_> {
    fn take(&mut self, count: usize) -> Option<u64> {
        let mut value = 0;
        for _ in 0..count {
            let byte = self.bytes.get(self.at / 8)?;
            value = value << 1 | u64::from(byte >> (7 - self.at % 8) & 1);
            self.at += 1;
        }
        Some(value)
    }

    /// A number of any size (Exp-Golomb): as many zeros as it has bits after its first.
    fn number(&mut self) -> Option<u64> {
        let mut zeros = 0;
        while self.take(1)? == 0 {
            zeros += 1;
        }
        if zeros > 31 {
            return None;
        }
        Some((1 << zeros) - 1 + self.take(zeros)?)
    }

    fn skip_scaling_list(&mut self, len: usize) -> Option<()> {
        let (mut last, mut next) = (8, 8);
        for _ in 0..len {
            if next != 0 {
                let number = self.number()? as i64;
                let change = if number % 2 == 1 {
                    (number + 1) / 2
                } else {
                    -number / 2
                };
                next = (last + change).rem_euclid(256);
            }
            if next != 0 {
                last = next;
            }
        }
        Some(())
    }

    fn pixel_shape(&mut self) -> Option<(u64, u64)> {
        const SHAPES: [(u64, u64); 16] = [
            (1, 1),
            (12, 11),
            (10, 11),
            (16, 11),
            (40, 33),
            (24, 11),
            (20, 11),
            (32, 11),
            (80, 33),
            (18, 11),
            (15, 11),
            (64, 33),
            (160, 99),
            (4, 3),
            (3, 2),
            (2, 1),
        ];
        if self.take(1)? == 0 || self.take(1)? == 0 {
            return None;
        }
        match self.take(8)? {
            255 => Some((self.take(16)?, self.take(16)?)),
            index => SHAPES.get((index as usize).checked_sub(1)?).copied(),
        }
    }
}

/// Which kind of MPEG stream starts with `head`, if any.
pub fn mpeg_kind(source: &mut Source) -> Parsed<Option<Mpeg>> {
    if source.bytes(0)? == [0, 0, 1, 0xBA] {
        return Ok(Some(Mpeg::Program));
    }
    for extra in [0, 4] {
        let mut all = true;
        for packet in 0..4 {
            let at = extra + packet * (188 + extra);
            all &= tolerate(source.u8(at))? == Some(0x47);
        }
        if all {
            return Ok(Some(Mpeg::Transport {
                extra: extra as usize,
            }));
        }
    }
    Ok(None)
}
