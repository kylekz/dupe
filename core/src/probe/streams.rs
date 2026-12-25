//! Older videos: Windows Media, and the MPEG streams of camcorders and DVDs.

use super::source::{Parsed, Source, Stop, tolerate};
use crate::MediaInfo;

// Windows Media

const ASF_FILE: [u8; 16] = *b"\xA1\xDC\xAB\x8C\x47\xA9\xCF\x11\x8E\xE4\x00\xC0\x0C\x20\x53\x65";
const ASF_STREAM: [u8; 16] = *b"\x91\x07\xDC\xB7\xB7\xA9\xCF\x11\x8E\xE6\x00\xC0\x0C\x20\x53\x65";
const ASF_VIDEO: [u8; 16] = *b"\xC0\xEF\x19\xBC\x4D\x5B\xCF\x11\xA8\xFD\x00\x80\x5F\x5C\x44\x2B";

/// Its date is left out: these files come from converters, which write their own day.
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
            let played = source.u64le(at + 40)? / 10_000;
            let buffered = source.u64le(at + 56)?;
            info.duration_ms = played.checked_sub(buffered).filter(|&ms| ms > 0);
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

// MPEG

const HEAD: usize = 512 * 1024;
const PACKET: usize = 188;

/// Reads the size from the start of the video itself: these streams have no headers
/// of their own. ffmpeg has to tell how long they are.
pub fn mpeg(source: &mut Source, info: &mut MediaInfo) -> Parsed<()> {
    let picture = if source.bytes(0)? == [0, 0, 1, 0xBA] {
        // Plain packets one after the other (`.mpg`, `.vob`).
        source.some(source.whole(), HEAD)?
    } else if let Some(extra) = transport(source)? {
        video_in(&source.some(source.whole(), HEAD)?, extra)
    } else {
        return Ok(());
    };
    if let Some((size, pixel)) = mpeg2_size(&picture).or_else(|| h264_size(&picture)) {
        super::set_size(info, Some(super::square_pixels(size, pixel)), false);
    }
    Ok(())
}

/// Whether the file is made of small packets (`.mts`, `.m2ts`): if so, how many
/// bytes come before each.
fn transport(source: &mut Source) -> Parsed<Option<usize>> {
    for extra in [0, 4] {
        let mut all = true;
        for packet in 0..4 {
            let at = extra + packet * (PACKET + extra);
            all &= tolerate(source.u8(at as u64))? == Some(0x47);
        }
        if all {
            return Ok(Some(extra));
        }
    }
    Ok(None)
}

/// The first video stream in small packets.
fn video_in(bytes: &[u8], extra: usize) -> Vec<u8> {
    let mut video = Vec::new();
    let mut stream = None;
    for packet in bytes.chunks_exact(PACKET + extra) {
        let packet = &packet[extra..];
        if packet[0] != 0x47 {
            break;
        }
        let id = [packet[1] & 0x1F, packet[2]];
        let has_extra_fields = packet[3] & 0x20 != 0;
        let skipped = if has_extra_fields {
            5 + usize::from(packet[4])
        } else {
            4
        };
        let payload = packet.get(skipped..).unwrap_or_default();
        if stream.is_none() && matches!(payload, [0, 0, 1, 0xE0..=0xEF, ..]) {
            stream = Some(id);
        }
        if stream == Some(id) {
            video.extend_from_slice(payload);
        }
    }
    video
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
