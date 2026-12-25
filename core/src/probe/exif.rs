//! TIFF structures: EXIF blocks, TIFF pictures and the RAW formats built on TIFF.

use super::{
    dates,
    source::{Parsed, Source, Span, Stop, tolerate},
};
use crate::MediaInfo;

/// More directories or entries than this and the file is not a picture.
const MAX_DIRECTORIES: usize = 24;
const MAX_ENTRIES: u64 = 1024;

const BIG_TIFF: u64 = 43;
const PANASONIC_RAW: u64 = 0x55;

const WIDTH: u16 = 0x0100;
const HEIGHT: u16 = 0x0101;
const MAKE: u16 = 0x010F;
const MODEL: u16 = 0x0110;
const ORIENTATION: u16 = 0x0112;
const SUB_DIRECTORIES: u16 = 0x014A;
const EXIF_DIRECTORY: u16 = 0x8769;
const GPS_DIRECTORY: u16 = 0x8825;
const TAKEN: u16 = 0x9003;
const DIGITIZED: u16 = 0x9004;
const TAKEN_FRACTION: u16 = 0x9291;
const DIGITIZED_FRACTION: u16 = 0x9292;
const EXIF_WIDTH: u16 = 0xA002;
const EXIF_HEIGHT: u16 = 0xA003;
const DNG_CROP: u16 = 0xC620;
const LATITUDE: u16 = 0x0002;
const LONGITUDE: u16 = 0x0004;

type Size = (u64, u64);

struct Tiff<'a> {
    source: &'a mut Source,
    span: Span,
    little: bool,
    /// 42, 43 for BigTIFF with its 64-bit offsets, or a RAW format's own.
    version: u64,
    /// Where the first directory is.
    first: u64,
}

struct Entry {
    tag: u16,
    kind: u16,
    count: u64,
    data: Span,
}

#[derive(Default)]
struct Directory {
    entries: Vec<Entry>,
    next: u64,
}

impl Directory {
    fn get(&self, tag: u16) -> Option<&Entry> {
        self.entries.iter().find(|entry| entry.tag == tag)
    }
}

impl<'a> Tiff<'a> {
    fn open(source: &'a mut Source, span: Span) -> Parsed<Self> {
        let little = match &source.bytes::<2>(span.start)? {
            b"II" => true,
            b"MM" => false,
            _ => return Err(Stop::Damaged),
        };
        let mut tiff = Self {
            source,
            span,
            little,
            version: 0,
            first: 0,
        };
        tiff.version = tiff.uint(span.skip(2), 2)?;
        tiff.first = match tiff.version {
            BIG_TIFF => tiff.uint(span.skip(8), 8)?,
            _ => tiff.uint(span.skip(4), 4)?,
        };
        Ok(tiff)
    }

    fn uint(&mut self, at: Span, size: u64) -> Parsed<u64> {
        if at.len() < size {
            return Err(Stop::Damaged);
        }
        let mut bytes = [0; 8];
        let used = &mut bytes[..size as usize];
        self.source.read(at.start, used)?;
        if !self.little {
            used.reverse();
        }
        Ok(u64::from_le_bytes(bytes))
    }

    /// A damaged directory gives the entries before the damage.
    fn directory(&mut self, offset: u64) -> Parsed<Directory> {
        let mut directory = Directory::default();
        tolerate(self.fill(self.span.skip(offset), &mut directory))?;
        Ok(directory)
    }

    fn fill(&mut self, at: Span, directory: &mut Directory) -> Parsed<()> {
        let (count_size, entry_size, word) = match self.version {
            BIG_TIFF => (8, 20, 8),
            _ => (2, 12, 4),
        };
        let count = self.uint(at, count_size)?;
        for index in 0..count.min(MAX_ENTRIES) {
            let entry = at.skip(count_size + index * entry_size);
            let tag = self.uint(entry, 2)? as u16;
            let kind = self.uint(entry.skip(2), 2)? as u16;
            let count = self.uint(entry.skip(4), word)?;
            let len = count.saturating_mul(size_of_kind(kind));
            let value = entry.skip(4 + word);
            let data = if len <= word {
                value.first(len)
            } else {
                let offset = self.uint(value, word)?;
                self.span.skip(offset).first(len)
            };
            directory.entries.push(Entry {
                tag,
                kind,
                count,
                data,
            });
        }
        if count <= MAX_ENTRIES {
            directory.next = self.uint(at.skip(count_size + count * entry_size), word)?;
        }
        Ok(())
    }

    /// The directory that `tag` in `parent` points to; empty when there is none.
    fn child(&mut self, parent: &Directory, tag: u16) -> Parsed<Directory> {
        match self.number(parent, tag)? {
            Some(offset) => self.directory(offset),
            None => Ok(Directory::default()),
        }
    }

    fn number(&mut self, directory: &Directory, tag: u16) -> Parsed<Option<u64>> {
        self.nth(directory, tag, 0)
    }

    /// The whole number at `index` in the value of `tag`, rounding fractions down.
    fn nth(&mut self, directory: &Directory, tag: u16, index: u64) -> Parsed<Option<u64>> {
        let Some(entry) = directory.get(tag).filter(|entry| index < entry.count) else {
            return Ok(None);
        };
        let size = size_of_kind(entry.kind);
        let at = entry.data.skip(index * size);
        tolerate(match entry.kind {
            // Signed kinds too: some writers use them for offsets.
            1 | 3 | 4 | 8 | 9 | 13 | 16 | 17 | 18 => self.uint(at, size),
            5 => {
                let (above, below) = (self.uint(at, 4)?, self.uint(at.skip(4), 4)?);
                above.checked_div(below).ok_or(Stop::Damaged)
            }
            _ => Err(Stop::Damaged),
        })
    }

    fn text(&mut self, directory: &Directory, tag: u16) -> Parsed<String> {
        match directory.get(tag) {
            Some(entry) => Ok(tolerate(self.source.text(entry.data, 64))?.unwrap_or_default()),
            None => Ok(String::new()),
        }
    }

    fn size(&mut self, directory: &Directory, tags: [u16; 2]) -> Parsed<Option<Size>> {
        let size = self
            .number(directory, tags[0])?
            .zip(self.number(directory, tags[1])?);
        Ok(size.filter(|&(width, height)| width > 0 && height > 0))
    }

    fn sideways(&mut self, directory: &Directory) -> Parsed<bool> {
        let orientation = self.number(directory, ORIENTATION)?;
        Ok(orientation.is_some_and(|turn| (5..=8).contains(&turn)))
    }

    fn read_camera(&mut self, directory: &Directory, info: &mut MediaInfo) -> Parsed<()> {
        info.has_camera |=
            !self.text(directory, MAKE)?.is_empty() || !self.text(directory, MODEL)?.is_empty();
        Ok(())
    }

    fn read_taken(&mut self, directory: &Directory, info: &mut MediaInfo) -> Parsed<()> {
        for (date, fraction) in [(TAKEN, TAKEN_FRACTION), (DIGITIZED, DIGITIZED_FRACTION)] {
            if info.taken_ms.is_none()
                && let Some(ms) = dates::exif_ms(&self.text(directory, date)?)
            {
                let fraction = dates::fraction_ms(&self.text(directory, fraction)?);
                info.taken_ms = Some(ms + fraction);
            }
        }
        Ok(())
    }

    /// Cameras without a fix write the directory anyway, with zeros or nothing in it.
    fn read_location(&mut self, directory: &Directory, info: &mut MediaInfo) -> Parsed<()> {
        let (mut both, mut any) = (true, false);
        for tag in [LATITUDE, LONGITUDE] {
            let degrees = directory
                .get(tag)
                .filter(|entry| matches!(entry.kind, 5 | 10));
            let mut parts = [0; 6];
            for (index, part) in parts.iter_mut().enumerate() {
                if let Some(entry) = degrees {
                    let at = entry.data.skip(index as u64 * 4);
                    *part = tolerate(self.uint(at, 4))?.unwrap_or(0);
                }
            }
            both &= parts[1] > 0;
            any |= parts[0] > 0 || parts[2] > 0 || parts[4] > 0;
        }
        info.has_location |= both && any;
        Ok(())
    }

    /// Everything but the size, from the main directory. Gives the EXIF directory.
    fn read_notes(&mut self, main: &Directory, info: &mut MediaInfo) -> Parsed<Directory> {
        self.read_camera(main, info)?;
        let exif = self.child(main, EXIF_DIRECTORY)?;
        self.read_taken(&exif, info)?;
        self.read_taken(main, info)?;
        let gps = self.child(main, GPS_DIRECTORY)?;
        self.read_location(&gps, info)?;
        Ok(exif)
    }
}

fn size_of_kind(kind: u16) -> u64 {
    match kind {
        3 | 8 => 2,
        4 | 9 | 11 | 13 => 4,
        5 | 10 | 12 | 16 | 17 | 18 => 8,
        _ => 1,
    }
}

/// Reads an EXIF block. Gives whether the picture is shown on its side.
pub fn notes(source: &mut Source, span: Span, info: &mut MediaInfo) -> Parsed<bool> {
    // Some writers keep the prefix that belongs to JPEG only.
    let prefixed = matches!(&source.bytes(span.start)?, b"Exif\0\0");
    let mut tiff = Tiff::open(source, if prefixed { span.skip(6) } else { span })?;
    let main = tiff.directory(tiff.first)?;
    tiff.read_notes(&main, info)?;
    tiff.sideways(&main)
}

/// Canon's CR3 keeps each directory in a TIFF structure of its own: `which` is
/// the number in the box's name.
pub fn canon_notes(source: &mut Source, span: Span, which: u8, info: &mut MediaInfo) -> Parsed<()> {
    let mut tiff = Tiff::open(source, span)?;
    let directory = tiff.directory(tiff.first)?;
    match which {
        b'1' => {
            tiff.read_camera(&directory, info)?;
            let size = tiff.size(&directory, [WIDTH, HEIGHT])?;
            let sideways = tiff.sideways(&directory)?;
            super::set_size(info, size, sideways);
            Ok(())
        }
        b'2' => tiff.read_taken(&directory, info),
        b'4' => tiff.read_location(&directory, info),
        _ => Ok(()),
    }
}

/// Reads a TIFF picture, or with `raw` a camera's RAW file built like one.
pub fn picture(source: &mut Source, raw: bool, info: &mut MediaInfo) -> Parsed<()> {
    let span = source.whole();
    let mut tiff = Tiff::open(source, span)?;
    let main = tiff.directory(tiff.first)?;
    let sideways = tiff.sideways(&main)?;
    let exif = tiff.read_notes(&main, info)?;
    let size = if raw {
        raw_size(&mut tiff, main, &exif)?
    } else {
        tiff.size(&main, [WIDTH, HEIGHT])?
    };
    super::set_size(info, size, sideways);
    Ok(())
}

/// The size of the photo in a RAW file, which also holds previews, and often a
/// sensor area a little larger than the photo the camera shows.
fn raw_size(tiff: &mut Tiff, main: Directory, exif: &Directory) -> Parsed<Option<Size>> {
    if tiff.version == PANASONIC_RAW {
        return panasonic_size(tiff, &main);
    }
    let shown = tiff.size(exif, [EXIF_WIDTH, EXIF_HEIGHT])?;
    let mut sizes = Vec::new();
    let mut waiting = vec![main];
    let mut seen = Vec::new();
    while let Some(directory) = waiting.pop() {
        if let Some(sensor) = tiff.size(&directory, [WIDTH, HEIGHT])? {
            let crop = tiff
                .nth(&directory, DNG_CROP, 0)?
                .zip(tiff.nth(&directory, DNG_CROP, 1)?)
                .filter(|crop| crop.0 > 0 && crop.1 > 0);
            sizes.push(crop.unwrap_or(sensor));
        }
        let mut offsets = vec![directory.next];
        for index in 0..MAX_DIRECTORIES as u64 {
            offsets.extend(tiff.nth(&directory, SUB_DIRECTORIES, index)?);
        }
        for offset in offsets {
            if offset > 0 && seen.len() < MAX_DIRECTORIES && !seen.contains(&offset) {
                seen.push(offset);
                waiting.push(tiff.directory(offset)?);
            }
        }
    }

    let area = |size: Size| size.0.saturating_mul(size.1);
    let largest = sizes.iter().copied().max_by_key(|&size| area(size));
    let size = match (largest, shown) {
        (Some(largest), Some(shown)) => {
            let (whole, part) = (area(largest), area(shown));
            let is_the_photo = part <= whole && part >= whole / 5 * 4;
            // Canon's smaller RAW sizes keep a full-size preview.
            let is_reduced = part >= whole / 5 && sizes.contains(&shown);
            // Phase One describes only its previews this way.
            let is_elsewhere = part / 4 > whole;
            Some(if is_the_photo || is_reduced || is_elsewhere {
                shown
            } else {
                largest
            })
        }
        (largest, shown) => largest.or(shown),
    };
    // With this many bytes to a pixel, only a preview was found.
    Ok(size.filter(|&size| tiff.span.len() / 64 <= area(size)))
}

/// Panasonic's RW2 gives the edges of the photo on the sensor, under numbers of its own.
fn panasonic_size(tiff: &mut Tiff, main: &Directory) -> Parsed<Option<Size>> {
    let mut edges = [0; 4];
    for (edge, tag) in edges.iter_mut().zip(4..) {
        let Some(value) = tiff.number(main, tag)? else {
            return Ok(None);
        };
        *edge = value;
    }
    let [top, left, bottom, right] = edges;
    Ok((right > left && bottom > top).then(|| (right - left, bottom - top)))
}
