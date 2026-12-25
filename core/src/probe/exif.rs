//! TIFF structures: EXIF blocks, TIFF pictures and the RAW formats built on TIFF.

use super::{
    dates,
    source::{Parsed, Source, Span, Stop, tolerate},
};
use crate::MediaInfo;

/// More directories or entries than this and the file is not a picture.
const MAX_DIRECTORIES: usize = 24;
const MAX_ENTRIES: u64 = 1024;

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
const LATITUDE: u16 = 0x0002;
const LONGITUDE: u16 = 0x0004;

type Size = (u64, u64);

struct Tiff<'a> {
    source: &'a mut Source,
    span: Span,
    little: bool,
    /// BigTIFF, with 64-bit offsets.
    big: bool,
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
            big: false,
            first: 0,
        };
        // 42 in others, or a RAW format's own number.
        tiff.big = tiff.uint(span.skip(2), 2)? == 43;
        tiff.first = if tiff.big {
            tiff.uint(span.skip(8), 8)?
        } else {
            tiff.uint(span.skip(4), 4)?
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
        let (count_size, entry_size, word) = if self.big { (8, 20, 8) } else { (2, 12, 4) };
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

    fn size(&mut self, directory: &Directory) -> Parsed<Option<Size>> {
        let width = self.number(directory, WIDTH)?;
        Ok(width.zip(self.number(directory, HEIGHT)?))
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

    /// Everything but the size, from the main directory.
    fn read_notes(&mut self, main: &Directory, info: &mut MediaInfo) -> Parsed<()> {
        self.read_camera(main, info)?;
        let exif = self.child(main, EXIF_DIRECTORY)?;
        self.read_taken(&exif, info)?;
        self.read_taken(main, info)?;
        let gps = self.child(main, GPS_DIRECTORY)?;
        self.read_location(&gps, info)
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

/// Reads a TIFF picture, or a camera's RAW file built like one.
pub fn picture(source: &mut Source, info: &mut MediaInfo) -> Parsed<()> {
    let span = source.whole();
    let mut tiff = Tiff::open(source, span)?;
    let main = tiff.directory(tiff.first)?;
    let sideways = tiff.sideways(&main)?;
    tiff.read_notes(&main, info)?;
    let size = largest(&mut tiff, main)?;
    super::set_size(info, size, sideways);
    Ok(())
}

/// The size of the largest picture in the file. The first one can be a preview, by
/// which the photo behind it would lose to any copy.
fn largest(tiff: &mut Tiff, main: Directory) -> Parsed<Option<Size>> {
    let area = |size: Size| size.0.saturating_mul(size.1);
    let mut largest = (0, 0);
    let mut waiting = vec![main];
    let mut seen = Vec::new();
    while let Some(directory) = waiting.pop() {
        if let Some(size) = tiff.size(&directory)? {
            largest = std::cmp::max_by_key(largest, size, |&size| area(size));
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
    // With this many bytes to a pixel, only previews were found.
    Ok(Some(largest).filter(|&size| tiff.span.len() / 64 <= area(size)))
}
