//! Boxes within boxes: MP4 and MOV videos, HEIC and AVIF photos.

use std::io::{self, Cursor};

use heifer::ReadError;

use super::{
    dates, exif,
    source::{Parsed, Source, Span, Stop, tolerate},
};
use crate::MediaInfo;

/// Seconds from 1904, where these files' clocks start, to 1970.
const EPOCH: u64 = 2_082_844_800;

const PHOTO_BRANDS: [&[u8; 4]; 15] = [
    b"heic", b"heix", b"heim", b"heis", b"hevc", b"hevx", b"hevm", b"hevs", b"mif1", b"mif2",
    b"msf1", b"miaf", b"avif", b"avio", b"avis",
];

struct Atom {
    kind: [u8; 4],
    body: Span,
    /// Where the next box starts.
    end: u64,
}

/// The box at the start of `span`, or `None` where no box can be.
fn atom(source: &mut Source, span: Span) -> Parsed<Option<Atom>> {
    if span.len() < 8 {
        return Ok(None);
    }
    let size = source.u32be(span.start)?;
    let kind = source.bytes(span.start + 4)?;
    let (header, size) = match size {
        // The last box may leave its size open.
        0 => (8, span.len()),
        1 => (16, source.u64be(span.start + 8)?),
        size => (8, u64::from(size)),
    };
    if size < header {
        return Err(Stop::Damaged);
    }
    // A box cut short still has a beginning worth reading.
    let whole = span.first(size);
    Ok(Some(Atom {
        kind,
        body: whole.skip(header),
        end: whole.end,
    }))
}

/// Calls `visit` with every box in `span`, up to the first that cannot be one.
fn each(
    source: &mut Source,
    mut span: Span,
    visit: &mut dyn FnMut(&mut Source, &Atom) -> Parsed<()>,
) -> Parsed<()> {
    while let Some(atom) = tolerate(atom(source, span))?.flatten() {
        tolerate(visit(source, &atom))?;
        span.start = atom.end;
    }
    Ok(())
}

/// The first box of `kind` in `span`.
fn find(source: &mut Source, mut span: Span, kind: &[u8; 4]) -> Parsed<Option<Span>> {
    while let Some(atom) = tolerate(atom(source, span))?.flatten() {
        if &atom.kind == kind {
            return Ok(Some(atom.body));
        }
        span.start = atom.end;
    }
    Ok(None)
}

fn find_path(source: &mut Source, span: Span, path: &[&[u8; 4]]) -> Parsed<Span> {
    path.iter().try_fold(span, |span, kind| {
        find(source, span, kind)?.ok_or(Stop::Damaged)
    })
}

pub fn read(source: &mut Source, info: &mut MediaInfo) -> Parsed<()> {
    let whole = source.whole();
    let brands = match atom(source, whole)? {
        Some(atom) if &atom.kind == b"ftyp" => source.some(atom.body, 256)?,
        _ => Vec::new(),
    };
    let brands = brands.as_chunks::<4>().0;
    // Photos that move also hold a video, and the photo is what is shown.
    let photo = brands.iter().any(|brand| PHOTO_BRANDS.contains(&brand));
    if photo {
        picture(source, info)?;
        if info.width.is_some() {
            return Ok(());
        }
    }
    if let Some(moov) = find(source, whole, b"moov")? {
        tolerate(movie(source, moov, info))?;
    }
    // Canon's RAW files are built like a video of one second.
    if brands.first() == Some(b"crx ") {
        info.duration_ms = None;
    }
    Ok(())
}

// Photos

fn picture(source: &mut Source, info: &mut MediaInfo) -> Parsed<()> {
    fn parsed<T>(result: Result<T, ReadError>) -> Parsed<T> {
        result.map_err(|error| match error {
            ReadError::Io(error) if error.kind() != io::ErrorKind::UnexpectedEof => Stop::Io(error),
            _ => Stop::Damaged,
        })
    }
    if let Some(shown) = tolerate(parsed(heifer::read_info_reader(source.input())))? {
        let size = (u64::from(shown.width), u64::from(shown.height));
        super::set_size(info, Some(size), false);
    }
    let notes = tolerate(parsed(heifer::read_metadata_reader(source.input())))?;
    if let Some(block) = notes.and_then(|notes| notes.exif) {
        let len = block.len() as u64;
        let mut block = Source::new(Cursor::new(block), len);
        let whole = block.whole();
        // Its orientation repeats the turn already applied, or is out of date.
        tolerate(exif::notes(&mut block, whole, info))?;
    }
    Ok(())
}

// Videos

type Size = (u64, u64);

struct Track {
    size: Size,
    /// The shape of the pixels is nowhere to be found, and they may not be square.
    is_vague: bool,
    sideways: bool,
    enabled: bool,
}

fn movie(source: &mut Source, moov: Span, info: &mut MediaInfo) -> Parsed<()> {
    let mut sideways = false;
    let mut timescale = 0;
    let mut duration = 0;
    let mut created = None;
    let mut longest_track = 0;
    let mut tracks: Vec<Track> = Vec::new();
    each(source, moov, &mut |source, atom| {
        let body = atom.body;
        match &atom.kind {
            b"mvhd" => {
                let clock = clock(source, body)?;
                (timescale, duration) = (clock.timescale, clock.duration);
                created = created_ms(clock.created);
                sideways = tolerate(turned(source, body.start + clock.end + 16))? == Some(true);
            }
            b"trak" => {
                if let Some(ms) = tolerate(track_ms(source, body))?.flatten() {
                    longest_track = longest_track.max(ms);
                }
                tracks.extend(track(source, body)?);
            }
            b"meta" => listed_notes(source, body, info)?,
            b"udta" => user_notes(source, body, info)?,
            _ => {}
        }
        Ok(())
    })?;

    // Chapter pictures and thumbnails are video tracks too.
    let shown = tracks
        .iter()
        .max_by_key(|track| (track.enabled, track.size.0.saturating_mul(track.size.1)));
    if let Some(track) = shown.filter(|track| !track.is_vague) {
        super::set_size(info, Some(track.size), track.sideways != sideways);
    }
    if tolerate(is_converted(source, moov))? != Some(true) {
        info.taken_ms = info.taken_ms.or(created);
    }
    // Written in fragments, a video goes on after what its headers count.
    if find(source, moov, b"mvex")?.is_none() {
        info.duration_ms =
            milliseconds(duration, timescale).or(Some(longest_track).filter(|&ms| ms > 0));
    }
    Ok(())
}

/// Whether HandBrake wrote the file. It dates a video to when it was converted;
/// ffmpeg leaves the date out unless told otherwise.
fn is_converted(source: &mut Source, moov: Span) -> Parsed<bool> {
    let meta = find_path(source, moov, &[b"udta", b"meta"])?.skip(4);
    let tool = find_path(source, meta, &[b"ilst", b"\xA9too", b"data"])?.skip(8);
    Ok(source.text(tool, 16)?.starts_with("HandBrake"))
}

/// The start that `mvhd` and `mdhd` share.
struct Clock {
    created: u64,
    timescale: u64,
    duration: u64,
    /// Where these fields end, from the start of the box's body.
    end: u64,
}

fn clock(source: &mut Source, body: Span) -> Parsed<Clock> {
    let at = body.start;
    let clock = if source.u8(at)? == 0 {
        Clock {
            created: u64::from(source.u32be(at + 4)?),
            timescale: u64::from(source.u32be(at + 12)?),
            duration: u64::from(source.u32be(at + 16)?),
            end: 20,
        }
    } else {
        Clock {
            created: source.u64be(at + 4)?,
            timescale: u64::from(source.u32be(at + 20)?),
            duration: source.u64be(at + 24)?,
            end: 32,
        }
    };
    let unknown = [u64::from(u32::MAX), u64::MAX].contains(&clock.duration);
    Ok(Clock {
        duration: if unknown { 0 } else { clock.duration },
        ..clock
    })
}

fn milliseconds(duration: u64, timescale: u64) -> Option<u64> {
    let ms = (u128::from(duration) * 1000).checked_div(u128::from(timescale))?;
    u64::try_from(ms).ok().filter(|&ms| ms > 0)
}

fn created_ms(created: u64) -> Option<i64> {
    // Some writers count from 1970 instead; the numbers cannot be confused before 2036.
    let seconds = created.checked_sub(EPOCH).unwrap_or(created);
    dates::unix_ms(i64::try_from(seconds.checked_mul(1000)?).ok()?)
}

/// Whether the 3 by 3 matrix at `at` turns the picture on its side.
fn turned(source: &mut Source, at: u64) -> Parsed<bool> {
    let mut row = [0; 4];
    // a, b, (u), c, d
    for (value, offset) in row.iter_mut().zip([0, 4, 12, 16]) {
        *value = (source.u32be(at + offset)? as i32).unsigned_abs();
    }
    let [a, b, c, d] = row;
    Ok(b > a && c > d)
}

fn track_ms(source: &mut Source, trak: Span) -> Parsed<Option<u64>> {
    let header = find_path(source, trak, &[b"mdia", b"mdhd"])?;
    let clock = clock(source, header)?;
    Ok(milliseconds(clock.duration, clock.timescale))
}

/// The picture a track shows, or `None` when it is sound, text or anything else.
fn track(source: &mut Source, trak: Span) -> Parsed<Option<Track>> {
    let media = find_path(source, trak, &[b"mdia"])?;
    let handler = find_path(source, media, &[b"hdlr"])?;
    if &source.bytes(handler.start + 8)? != b"vide" {
        return Ok(None);
    }
    let header = find_path(source, trak, &[b"tkhd"])?.start;
    let matrix = if source.u8(header)? == 0 { 40 } else { 52 };
    let sideways = tolerate(turned(source, header + matrix))? == Some(true);
    let enabled = source.u8(header + 3)? & 1 == 1;

    // Whole pixels, from 16.16 fixed point.
    let planned = (
        u64::from(source.u16be(header + matrix + 36)?),
        u64::from(source.u16be(header + matrix + 40)?),
    );
    let (size, is_vague) = tolerate(coded_size(source, media, planned))?
        .filter(|(size, _)| size.0 > 0 && size.1 > 0)
        .unwrap_or((planned, false));
    Ok(Some(Track {
        size,
        is_vague,
        sideways,
        enabled,
    }))
}

/// The size of the stored picture, with the pixels made square, and whether that is
/// vague. Their shape is written down, or else follows from the size the track is
/// `planned` to take up.
fn coded_size(source: &mut Source, media: Span, planned: Size) -> Parsed<(Size, bool)> {
    const FIELDS: u64 = 78;
    let formats = find_path(source, media, &[b"minf", b"stbl", b"stsd"])?;
    let format = atom(source, formats.skip(8))?.ok_or(Stop::Damaged)?.body;
    let size = (
        u64::from(source.u16be(format.start + 24)?),
        u64::from(source.u16be(format.start + 26)?),
    );
    if let Some(shape) = find(source, format.skip(FIELDS), b"pasp")? {
        let pixel = (
            u64::from(source.u32be(shape.start)?),
            u64::from(source.u32be(shape.start + 4)?),
        );
        return Ok((super::square_pixels(size, pixel), false));
    }
    let shown = super::square_pixels(size, (planned.0 * size.1, planned.1 * size.0));
    Ok((shown, shown == size && super::is_of_tv(size)))
}

/// The notes phones leave in `moov/meta`: a list of values, each either under a
/// number that a list of names explains or under a short name of its own.
fn listed_notes(source: &mut Source, meta: Span, info: &mut MediaInfo) -> Parsed<()> {
    // QuickTime leaves out the version field that MP4 has.
    let versioned = &source.bytes(meta.start + 4)? != b"hdlr";
    let meta = if versioned { meta.skip(4) } else { meta };
    let values = find_path(source, meta, &[b"ilst"])?;
    let mut names = Vec::new();
    if let Some(keys) = find(source, meta, b"keys")? {
        each(source, keys.skip(8), &mut |source, atom| {
            if names.len() < 256 {
                names.push(source.text(atom.body, 64)?);
            }
            Ok(())
        })?;
    }
    each(source, values, &mut |source, atom| {
        let value = find_path(source, atom.body, &[b"data"])?.skip(8);
        let text = source.text(value, 64)?;
        let number = u32::from_be_bytes(atom.kind) as usize;
        match number.checked_sub(1).and_then(|index| names.get(index)) {
            Some(name) => {
                let name = name
                    .trim_start_matches("com.apple.quicktime.")
                    .trim_start_matches("com.android.");
                match name {
                    // Kept through edits and exports, which date the movie itself anew.
                    "creationdate" => info.taken_ms = dates::iso_ms(&text).or(info.taken_ms),
                    "make" | "manufacturer" | "model" => info.has_camera |= !text.is_empty(),
                    "location.ISO6709" | "location" => info.has_location |= is_place(&text),
                    _ => {}
                }
            }
            None => note(atom.kind, &text, info),
        }
        Ok(())
    })
}

fn note(kind: [u8; 4], text: &str, info: &mut MediaInfo) {
    match &kind {
        b"\xA9mak" | b"\xA9mod" => info.has_camera |= !text.is_empty(),
        b"\xA9xyz" => info.has_location |= is_place(text),
        b"\xA9day" => info.taken_ms = info.taken_ms.or_else(|| dates::iso_ms(text)),
        _ => {}
    }
}

/// The notes in `moov/udta`, of older cameras and Android phones.
fn user_notes(source: &mut Source, udta: Span, info: &mut MediaInfo) -> Parsed<()> {
    each(source, udta, &mut |source, atom| {
        match &atom.kind {
            b"meta" => listed_notes(source, atom.body, info)?,
            // Canon's: a version and a language come before the text.
            b"manu" | b"modl" => {
                info.has_camera |= !source.text(atom.body.skip(6), 64)?.is_empty();
            }
            // A length and a language come before the text.
            [0xA9, ..] => note(atom.kind, &source.text(atom.body.skip(4), 64)?, info),
            _ => {}
        }
        Ok(())
    })
}

/// Whether `+27.5916+086.5640/` names a place; phones without a fix write zeros.
fn is_place(text: &str) -> bool {
    text.bytes().any(|digit| (b'1'..=b'9').contains(&digit))
}
