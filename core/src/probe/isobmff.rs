//! Boxes within boxes: MP4 and MOV videos, HEIC and AVIF photos, Canon's CR3.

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
    if brands.first() == Some(b"crx ") {
        return canon(source, info);
    }
    // Photos that move also hold a video, and the photo is what is shown.
    let photo = brands.iter().any(|brand| PHOTO_BRANDS.contains(&brand));
    if photo && let Some(meta) = find(source, whole, b"meta")? {
        tolerate(picture(source, meta, info))?;
        if info.width.is_some() {
            return Ok(());
        }
    }
    if let Some(moov) = find(source, whole, b"moov")? {
        movie(source, moov, info)?;
    }
    Ok(())
}

// Photos

fn picture(source: &mut Source, meta: Span, info: &mut MediaInfo) -> Parsed<()> {
    let meta = meta.skip(4);
    let primary = find_path(source, meta, &[b"pitm"])?;
    let main = match source.u8(primary.start)? {
        0 => u32::from(source.u16be(primary.start + 4)?),
        _ => source.u32be(primary.start + 4)?,
    };
    tolerate(picture_size(source, meta, main, info))?;
    if let Some(block) = tolerate(exif_block(source, meta))? {
        // Its orientation repeats the turn already applied, or is out of date.
        tolerate(exif::notes(source, block, info))?;
    }
    Ok(())
}

fn picture_size(source: &mut Source, meta: Span, main: u32, info: &mut MediaInfo) -> Parsed<()> {
    let properties = find_path(source, meta, &[b"iprp"])?;
    let list = find_path(source, properties, &[b"ipco"])?;
    let mut atoms = Vec::new();
    each(source, list, &mut |_, atom| {
        atoms.push((atom.kind, atom.body));
        Ok(())
    })?;

    let mut order = Vec::new();
    each(source, properties, &mut |source, atom| {
        if &atom.kind == b"ipma" && order.is_empty() {
            order = properties_of(source, atom.body, main)?;
        }
        Ok(())
    })?;

    let mut size = None;
    let mut sideways = false;
    for index in order {
        let Some((kind, body)) = usize::from(index).checked_sub(1).and_then(|i| atoms.get(i))
        else {
            continue;
        };
        match kind {
            b"ispe" => {
                let width = source.u32be(body.start + 4)?;
                let height = source.u32be(body.start + 8)?;
                size = Some((u64::from(width), u64::from(height)));
            }
            b"clap" => {
                let crop = (
                    ratio(source, body.start)?.filter(|&width| width > 0),
                    ratio(source, body.start + 8)?.filter(|&height| height > 0),
                );
                if let ((Some(width), Some(height)), Some(full)) = (crop, size)
                    && width <= full.0
                    && height <= full.1
                {
                    size = Some((width, height));
                }
            }
            b"irot" => sideways ^= source.u8(body.start)? & 1 == 1,
            _ => {}
        }
    }
    super::set_size(info, size, sideways);
    Ok(())
}

fn ratio(source: &mut Source, at: u64) -> Parsed<Option<u64>> {
    let above = u64::from(source.u32be(at)?);
    let below = u64::from(source.u32be(at + 4)?);
    Ok(above.checked_div(below))
}

/// The numbers of the properties of `item`, in the order they apply.
fn properties_of(source: &mut Source, ipma: Span, item: u32) -> Parsed<Vec<u16>> {
    let version = source.u8(ipma.start)?;
    let wide = source.u8(ipma.start + 3)? & 1 == 1;
    let count = source.u32be(ipma.start + 4)?;
    let mut at = ipma.start + 8;
    for _ in 0..count {
        let id = if version == 0 {
            at += 2;
            u32::from(source.u16be(at - 2)?)
        } else {
            at += 4;
            source.u32be(at - 4)?
        };
        let properties = source.u8(at)?;
        at += 1;
        let mut found = Vec::new();
        for _ in 0..properties {
            // The top bit says whether a reader must understand the property.
            if wide {
                found.push(source.u16be(at)? & 0x7FFF);
                at += 2;
            } else {
                found.push(u16::from(source.u8(at)? & 0x7F));
                at += 1;
            }
        }
        if id == item {
            return Ok(found);
        }
    }
    Ok(Vec::new())
}

/// Where the EXIF block is, past the count that says how far in it starts.
fn exif_block(source: &mut Source, meta: Span) -> Parsed<Span> {
    let items = find_path(source, meta, &[b"iinf"])?;
    let entries = match source.u8(items.start)? {
        0 => items.skip(6),
        _ => items.skip(8),
    };
    let mut exif = None;
    each(source, entries, &mut |source, atom| {
        let at = atom.body.start;
        let (id, kind) = match source.u8(at)? {
            2 => (u32::from(source.u16be(at + 4)?), at + 8),
            3 => (source.u32be(at + 4)?, at + 10),
            _ => return Ok(()),
        };
        if exif.is_none() && &source.bytes(kind)? == b"Exif" {
            exif = Some(id);
        }
        Ok(())
    })?;
    let block = place_of(source, meta, exif.ok_or(Stop::Damaged)?)?;
    let skipped = u64::from(source.u32be(block.start)?);
    Ok(block.skip(4 + skipped))
}

/// Where the first piece of `item` is in the file.
fn place_of(source: &mut Source, meta: Span, item: u32) -> Parsed<Span> {
    let table = find_path(source, meta, &[b"iloc"])?;
    let version = source.u8(table.start)?;
    let sizes = source.u16be(table.start + 4)?;
    let [offset_size, len_size, base_size, index_size] =
        [12, 8, 4, 0].map(|shift| u64::from(sizes >> shift & 0xF));
    let index_size = if version == 0 { 0 } else { index_size };
    if [offset_size, len_size, base_size, index_size]
        .iter()
        .any(|&size| size > 8)
    {
        return Err(Stop::Damaged);
    }
    let mut at = table.start + 6;
    let mut next = |source: &mut Source, size: u64| -> Parsed<u64> {
        let mut bytes = [0; 8];
        source.read(at, &mut bytes[8 - size as usize..])?;
        at += size;
        Ok(u64::from_be_bytes(bytes))
    };
    let id_size = if version < 2 { 2 } else { 4 };
    let count = next(source, id_size)?;
    for _ in 0..count {
        let id = next(source, id_size)?;
        let method = if version == 0 {
            0
        } else {
            next(source, 2)? & 0xF
        };
        next(source, 2)?;
        let base = next(source, base_size)?;
        let pieces = next(source, 2)?;
        for piece in 0..pieces {
            next(source, index_size)?;
            let offset = next(source, offset_size)?;
            let len = next(source, len_size)?;
            if id == u64::from(item) && piece == 0 {
                let within = match method {
                    0 => source.whole(),
                    1 => find_path(source, meta, &[b"idat"])?,
                    _ => return Err(Stop::Damaged),
                };
                let start = within.skip(base.saturating_add(offset));
                return Ok(if len == 0 { start } else { start.first(len) });
            }
        }
    }
    Err(Stop::Damaged)
}

fn canon(source: &mut Source, info: &mut MediaInfo) -> Parsed<()> {
    const NOTES: [u8; 16] = [
        0x85, 0xC0, 0xB6, 0x87, 0x82, 0x0F, 0x11, 0xE0, 0x81, 0x11, 0xF4, 0xCE, 0x46, 0x2B, 0x6A,
        0x48,
    ];
    let whole = source.whole();
    let movie = find_path(source, whole, &[b"moov"])?;
    each(source, movie, &mut |source, atom| {
        if &atom.kind != b"uuid" || source.bytes(atom.body.start)? != NOTES {
            return Ok(());
        }
        each(
            source,
            atom.body.skip(16),
            &mut |source, atom| match atom.kind {
                [b'C', b'M', b'T', which] => exif::canon_notes(source, atom.body, which, info),
                _ => Ok(()),
            },
        )
    })
}

// Videos

type Size = (u64, u64);

struct Track {
    size: Size,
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
    if let Some(track) = shown {
        super::set_size(info, Some(track.size), track.sideways != sideways);
    }
    info.taken_ms = info.taken_ms.or(created);
    // Written in fragments, a video goes on after what its headers count.
    let fragments = match find(source, moov, b"mvex")? {
        Some(extends) => tolerate(fragments_ms(source, moov, extends, timescale))?.flatten(),
        None => None,
    };
    info.duration_ms = milliseconds(duration, timescale)
        .or(Some(longest_track).filter(|&ms| ms > 0))
        .max(fragments);
    Ok(())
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
    let size = tolerate(coded_size(source, media, planned))?
        .filter(|size| size.0 > 0 && size.1 > 0)
        .unwrap_or(planned);
    Ok(Some(Track {
        size,
        sideways,
        enabled,
    }))
}

/// The size of the stored picture, with the pixels made square. Their shape is
/// written down, or else follows from the size the track is `planned` to take up.
fn coded_size(source: &mut Source, media: Span, planned: Size) -> Parsed<Size> {
    const FIELDS: u64 = 78;
    let formats = find_path(source, media, &[b"minf", b"stbl", b"stsd"])?;
    let format = atom(source, formats.skip(8))?.ok_or(Stop::Damaged)?.body;
    let size = (
        u64::from(source.u16be(format.start + 24)?),
        u64::from(source.u16be(format.start + 26)?),
    );
    let pixel = match find(source, format.skip(FIELDS), b"pasp")? {
        Some(shape) => (
            u64::from(source.u32be(shape.start)?),
            u64::from(source.u32be(shape.start + 4)?),
        ),
        None => (planned.0 * size.1, planned.1 * size.0),
    };
    Ok(super::square_pixels(size, pixel))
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
            b"loci" => {
                // The place's name, however long, then its position.
                let notes = source.some(atom.body.skip(6), 256)?;
                let end = notes.iter().position(|&byte| byte == 0);
                let position = end.and_then(|end| notes.get(end + 2..end + 10));
                info.has_location |=
                    position.is_some_and(|position| position.iter().any(|&byte| byte != 0));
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

/// Where the last of a video's fragments ends.
fn fragments_ms(
    source: &mut Source,
    moov: Span,
    extends: Span,
    movie_scale: u64,
) -> Parsed<Option<u64>> {
    if let Some(header) = find(source, extends, b"mehd")? {
        let duration = match source.u8(header.start)? {
            0 => u64::from(source.u32be(header.start + 4)?),
            _ => source.u64be(header.start + 4)?,
        };
        if let Some(ms) = milliseconds(duration, movie_scale) {
            return Ok(Some(ms));
        }
    }
    let scales = track_scales(source, moov, extends)?;
    let whole = source.whole();
    let rest = Span {
        start: tolerate(last_fragment(source))?.unwrap_or(moov.end),
        ..whole
    };
    // Sound and picture can take turns, so the very last fragment is not enough.
    let mut last = [None; 4];
    each(source, rest, &mut |_, atom| {
        if &atom.kind == b"moof" {
            last.rotate_left(1);
            last[3] = Some(atom.body);
        }
        Ok(())
    })?;
    let mut longest = None;
    for fragment in last.into_iter().flatten() {
        each(source, fragment, &mut |source, atom| {
            if &atom.kind == b"traf" {
                longest = longest.max(tolerate(fragment_end_ms(source, atom.body, &scales))?);
            }
            Ok(())
        })?;
    }
    // Out of patience, the last fragment seen may not be the last there is.
    Ok(longest.filter(|_| !source.is_spent()))
}

/// Track numbers with their time scales and usual frame lengths.
fn track_scales(source: &mut Source, moov: Span, extends: Span) -> Parsed<Vec<(u32, u64, u64)>> {
    let mut scales = Vec::new();
    each(source, moov, &mut |source, atom| {
        if &atom.kind == b"trak" && scales.len() < 64 {
            let header = find_path(source, atom.body, &[b"tkhd"])?.start;
            let id = if source.u8(header)? == 0 { 12 } else { 20 };
            let id = source.u32be(header + id)?;
            let media = find_path(source, atom.body, &[b"mdia", b"mdhd"])?;
            scales.push((id, clock(source, media)?.timescale, 0));
        }
        Ok(())
    })?;
    each(source, extends, &mut |source, atom| {
        if &atom.kind == b"trex" {
            let id = source.u32be(atom.body.start + 4)?;
            let frame = source.u32be(atom.body.start + 12)?;
            for scale in scales.iter_mut().filter(|scale| scale.0 == id) {
                scale.2 = u64::from(frame);
            }
        }
        Ok(())
    })?;
    Ok(scales)
}

/// Where the last fragment is, from the index some writers leave at the very end.
fn last_fragment(source: &mut Source) -> Parsed<u64> {
    let end = source.whole().end;
    let tail = end.checked_sub(16).ok_or(Stop::Damaged)?;
    if &source.bytes(tail + 4)? != b"mfro" {
        return Err(Stop::Damaged);
    }
    let len = u64::from(source.u32be(tail + 12)?);
    let index = Span {
        start: end.checked_sub(len).ok_or(Stop::Damaged)?,
        end,
    };
    let index = find_path(source, index, &[b"mfra"])?;
    let mut last = 0;
    each(source, index, &mut |source, atom| {
        if &atom.kind != b"tfra" {
            return Ok(());
        }
        let at = atom.body.start;
        let long = source.u8(at)? != 0;
        let sizes = source.u32be(at + 8)?;
        let count = u64::from(source.u32be(at + 12)?);
        let words = if long { 16 } else { 8 };
        let entry = words
            + (0..3)
                .map(|n| u64::from(sizes >> (n * 2) & 3) + 1)
                .sum::<u64>();
        let entry = atom.body.skip(16 + entry * count.saturating_sub(1)).start;
        let offset = if long {
            source.u64be(entry + 8)?
        } else {
            u64::from(source.u32be(entry + 4)?)
        };
        last = last.max(offset);
        Ok(())
    })?;
    Some(last).filter(|&at| at > 0).ok_or(Stop::Damaged)
}

/// When a track's part of a fragment ends.
fn fragment_end_ms(source: &mut Source, traf: Span, scales: &[(u32, u64, u64)]) -> Parsed<u64> {
    let header = find_path(source, traf, &[b"tfhd"])?.start;
    let flags = source.u32be(header)?;
    let id = source.u32be(header + 4)?;
    let &(_, scale, usual) = scales
        .iter()
        .find(|scale| scale.0 == id)
        .ok_or(Stop::Damaged)?;
    let usual = if flags & 8 != 0 {
        let before = [(1, 8), (2, 4)]
            .iter()
            .filter(|(flag, _)| flags & flag != 0);
        u64::from(source.u32be(header + 8 + before.map(|(_, size)| size).sum::<u64>())?)
    } else {
        usual
    };
    let started = find_path(source, traf, &[b"tfdt"])?.start;
    let mut end = match source.u8(started)? {
        0 => u64::from(source.u32be(started + 4)?),
        _ => source.u64be(started + 4)?,
    };
    each(source, traf, &mut |source, atom| {
        if &atom.kind != b"trun" {
            return Ok(());
        }
        let flags = source.u32be(atom.body.start)?;
        let count = u64::from(source.u32be(atom.body.start + 4)?);
        if flags & 0x100 == 0 {
            end = end.saturating_add(count.saturating_mul(usual));
            return Ok(());
        }
        let fields = u64::from((flags >> 8 & 0xF).count_ones()) * 4;
        let before = u64::from((flags & 5).count_ones()) * 4;
        for sample in 0..count {
            let at = atom.body.skip(8 + before + sample * fields);
            end = end.saturating_add(u64::from(source.u32be(at.start)?));
        }
        Ok(())
    })?;
    milliseconds(end, scale).ok_or(Stop::Damaged)
}
