//! Dimensions, duration and metadata, from a file's headers.
//!
//! The parsers are dupe's own. The crates for these formats load a whole TIFF or
//! RAW file into memory, miss the photo behind a RAW file's preview, take a HEIC's
//! size from the wrong part, or trust the lengths a damaged file gives. Here every
//! byte comes through [`source::Source`], which stops at a fixed amount of work,
//! and nothing is allocated by a size read from the file.

use std::{
    fs::File,
    io,
    panic::{AssertUnwindSafe, catch_unwind},
    path::Path,
};

use crate::{Format, MediaInfo};

mod ciff;
mod dates;
mod ebml;
mod exif;
mod isobmff;
mod riff;
mod source;
mod streams;
#[cfg(test)]
mod tests;

use source::{Parsed, Source, Span, Stop, tolerate};

/// Reads what the headers say. Fields it cannot tell stay `None`; errors only
/// when the file cannot be opened or read.
///
/// The content decides what kind of file it is, and a wrong extension does no
/// harm. A photo's `taken_ms` is the camera's clock; a video's is UTC, which is
/// all most of them record.
pub fn probe(path: &Path, format: Format) -> io::Result<MediaInfo> {
    let file = File::open(path)?;
    // It may have gone to the cloud since it was listed.
    if crate::scan::is_cloud_only(&file.metadata()?) {
        return Err(io::Error::other(
            "This file is in the cloud only, and reading it would download it.",
        ));
    }
    let source = Source::of_file(file)?;
    // No file is known to cause a panic, but one that did would end every scan of
    // its folder. It costs only its own details instead.
    let read = AssertUnwindSafe(|| probe_source(source, format));
    catch_unwind(read).unwrap_or_else(|_| Ok(MediaInfo::default()))
}

fn probe_source(mut source: Source, format: Format) -> io::Result<MediaInfo> {
    let mut info = MediaInfo::default();
    match read(&mut source, format, &mut info) {
        Ok(()) | Err(Stop::Damaged) => Ok(info),
        Err(Stop::Io(error)) => Err(error),
    }
}

fn read(source: &mut Source, format: Format, info: &mut MediaInfo) -> Parsed<()> {
    let whole = source.whole();
    let head = source.some(whole, 16)?;
    let kind = head.get(4..8).unwrap_or_default();
    match head.as_slice() {
        [0xFF, 0xD8, 0xFF, ..] => jpeg(source, whole, info).map(|_| ()),
        [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1A, b'\n', ..] => png(source, info),
        [b'G', b'I', b'F', b'8', ..] => {
            let size = (u64::from(source.u16le(6)?), u64::from(source.u16le(8)?));
            set_size(info, Some(size), false);
            Ok(())
        }
        [b'B', b'M', ..] => {
            let size = bitmap_size(source, 14)?;
            set_size(info, Some(size), false);
            Ok(())
        }
        [b'R', b'I', b'F', b'F', _, _, _, _, rest @ ..] => match rest.get(..4) {
            Some(b"WEBP") => riff::webp(source, info),
            Some(b"AVI ") => riff::avi(source, info),
            _ => Ok(()),
        },
        [0x1A, 0x45, 0xDF, 0xA3, ..] => ebml::read(source, info),
        [0x30, 0x26, 0xB2, 0x75, 0x8E, 0x66, 0xCF, 0x11, ..] => {
            streams::windows_media(source, info)
        }
        [b'F', b'L', b'V', 1, ..] => streams::flash(source, info),
        _ if head.starts_with(b"FUJIFILMCCD-RAW ") => fuji(source, info),
        _ if head.get(6..14) == Some(b"HEAPCCDR") => ciff::read(source, info),
        [b'I', b'I', ..] | [b'M', b'M', ..] => exif::picture(source, format == Format::Raw, info),
        // QuickTime files from before MP4 have no `ftyp`.
        _ if matches!(
            kind,
            b"ftyp" | b"moov" | b"mdat" | b"wide" | b"free" | b"skip" | b"pnot"
        ) =>
        {
            isobmff::read(source, info)
        }
        _ => match streams::mpeg_kind(source)? {
            Some(kind) => streams::mpeg(source, kind, info),
            None => Ok(()),
        },
    }
}

/// Sets the size as shown, unless a side is missing or absurd.
fn set_size(info: &mut MediaInfo, size: Option<(u64, u64)>, sideways: bool) {
    let side = |length: u64| {
        let length = u32::try_from(length).ok()?;
        (1..=i32::MAX as u32).contains(&length).then_some(length)
    };
    if let Some((width, height)) = size
        && let Some(size) = side(width).zip(side(height))
    {
        let (width, height) = if sideways { (size.1, size.0) } else { size };
        info.width = Some(width);
        info.height = Some(height);
    }
}

/// The size once pixels of another shape (`pixel`, width to height) are made
/// square, by stretching: DVD and camcorder videos are stored squeezed.
fn square_pixels(size: (u64, u64), pixel: (u64, u64)) -> (u64, u64) {
    let (across, down) = (u128::from(pixel.0), u128::from(pixel.1));
    let (longer, shorter) = (across.max(down), across.min(down));
    // Real shapes are between these: less is rounding, and more is nonsense.
    if shorter == 0 || longer * 100 < shorter * 103 || longer > shorter * 4 {
        return size;
    }
    let stretch = |length: u64| {
        let length = (u128::from(length) * longer + shorter / 2) / shorter;
        u64::try_from(length).unwrap_or(0)
    };
    if across > down {
        (stretch(size.0), size.1)
    } else {
        (size.0, stretch(size.1))
    }
}

/// Reads a JPEG up to its size. Gives whether it is shown on its side.
fn jpeg(source: &mut Source, span: Span, info: &mut MediaInfo) -> Parsed<bool> {
    let mut sideways = false;
    let mut at = span.start + 2;
    loop {
        // Some writers leave stray bytes before a marker, or several 0xFF.
        while source.u8(at)? != 0xFF {
            at += 1;
        }
        while source.u8(at)? == 0xFF {
            at += 1;
        }
        let marker = source.u8(at)?;
        let body = at + 3;
        // These stand alone, with no length after them.
        if matches!(marker, 0x00 | 0x01 | 0xD0..=0xD8) {
            at += 1;
            continue;
        }
        if matches!(marker, 0xD9 | 0xDA) {
            return Ok(sideways);
        }
        let len = u64::from(source.u16be(at + 1)?);
        let segment = Span {
            start: body,
            end: (at + 1 + len.max(2)).min(span.end),
        };
        match marker {
            0xC0..=0xCF if !matches!(marker, 0xC4 | 0xC8 | 0xCC) => {
                let height = u64::from(source.u16be(body + 1)?);
                let width = u64::from(source.u16be(body + 3)?);
                set_size(info, Some((width, height)), sideways);
                return Ok(sideways);
            }
            0xE1 if tolerate(source.bytes(body))? == Some(*b"Exif\0\0") => {
                sideways = tolerate(exif::notes(source, segment, info))?.unwrap_or(sideways);
            }
            _ => {}
        }
        at = segment.end;
    }
}

fn png(source: &mut Source, info: &mut MediaInfo) -> Parsed<()> {
    let size = (u64::from(source.u32be(16)?), u64::from(source.u32be(20)?));
    set_size(info, Some(size), false);
    let mut chunks = source.whole().skip(8);
    while chunks.len() >= 8 {
        let len = u64::from(source.u32be(chunks.start)?);
        let kind = source.bytes::<4>(chunks.start + 4)?;
        match &kind {
            b"eXIf" => {
                let sideways = exif::notes(source, chunks.skip(8).first(len), info)?;
                set_size(info, Some(size), sideways);
                break;
            }
            // The picture itself: walking on would cost a read for every 8 KB of it.
            b"IDAT" => {
                if let Some(late) = late_png_notes(source)? {
                    // Viewers have begun to draw by then, and leave the picture as it is.
                    exif::notes(source, late, info)?;
                }
                break;
            }
            _ => {}
        }
        chunks = chunks.skip(len + 12);
    }
    Ok(())
}

/// The EXIF block that some converters write after the picture: one of the last
/// chunks, from which the others lead exactly to the end of the file.
fn late_png_notes(source: &mut Source) -> Parsed<Option<Span>> {
    const TAIL: u64 = 8 * 1024;
    let whole = source.whole();
    let tail = whole.skip(whole.len().saturating_sub(TAIL));
    let bytes = source.some(tail, TAIL as usize)?;
    let places = bytes
        .windows(4)
        .enumerate()
        .filter(|(_, kind)| kind == b"eXIf");
    for (index, _) in places {
        let Some(start) = (tail.start + index as u64).checked_sub(4) else {
            continue;
        };
        let mut chunk = Span { start, ..whole };
        let mut ended = false;
        while !ended && chunk.len() >= 12 {
            let len = u64::from(source.u32be(chunk.start)?);
            ended = &source.bytes(chunk.start + 4)? == b"IEND";
            chunk = chunk.skip(len + 12);
        }
        if ended && chunk.len() == 0 {
            let len = u64::from(source.u32be(start)?);
            return Ok(Some(Span { start, ..whole }.skip(8).first(len)));
        }
    }
    Ok(None)
}

/// The size in a Windows bitmap header, which AVI videos have too.
fn bitmap_size(source: &mut Source, at: u64) -> Parsed<(u64, u64)> {
    // The header's own length, which tells its version.
    match source.u32le(at)? {
        12 => {
            return Ok((
                u64::from(source.u16le(at + 4)?),
                u64::from(source.u16le(at + 6)?),
            ));
        }
        16..256 => {}
        _ => return Err(Stop::Damaged),
    }
    let width = source.u32le(at + 4)?;
    // Negative when the rows run from the top down.
    let height = source.u32le(at + 8)? as i32;
    Ok((u64::from(width), u64::from(height.unsigned_abs())))
}

/// Fujifilm's RAF: a finished JPEG with all the notes, and the sensor's data with its size.
fn fuji(source: &mut Source, info: &mut MediaInfo) -> Parsed<()> {
    const CROPPED_SIZE: u16 = 0x0111;
    let part = |source: &mut Source, at: u64| -> Parsed<Span> {
        let start = u64::from(source.u32be(at)?);
        let len = u64::from(source.u32be(at + 4)?);
        Ok(source.whole().skip(start).first(len))
    };
    let preview = part(source, 84)?;
    let sideways = tolerate(jpeg(source, preview, info))?.unwrap_or(false);
    let sensor = part(source, 92)?;
    let count = source.u32be(sensor.start)?;
    let mut at = sensor.start + 4;
    for _ in 0..count.min(1024) {
        let tag = source.u16be(at)?;
        let len = u64::from(source.u16be(at + 2)?);
        if tag == CROPPED_SIZE {
            let height = u64::from(source.u16be(at + 4)?);
            let width = u64::from(source.u16be(at + 6)?);
            set_size(info, Some((width, height)), sideways);
            break;
        }
        at += 4 + len;
    }
    Ok(())
}
