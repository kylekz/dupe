//! MKV and WebM videos.

use super::{
    dates,
    source::{Parsed, Source, Span, Stop, tolerate},
};
use crate::MediaInfo;

const SEGMENT: u32 = 0x1853_8067;
const SEEK_HEAD: u32 = 0x114D_9B74;
const SEEK: u32 = 0x4DBB;
const SEEK_ID: u32 = 0x53AB;
const SEEK_POSITION: u32 = 0x53AC;
const INFO: u32 = 0x1549_A966;
const TIMESTAMP_SCALE: u32 = 0x2A_D7B1;
const DURATION: u32 = 0x4489;
const DATE: u32 = 0x4461;
const TRACKS: u32 = 0x1654_AE6B;
const TRACK: u32 = 0xAE;
const VIDEO: u32 = 0xE0;
const WIDTH: u32 = 0xB0;
const HEIGHT: u32 = 0xBA;
const CROP: [u32; 4] = [0x54AA, 0x54BB, 0x54CC, 0x54DD];
const DISPLAY_WIDTH: u32 = 0x54B0;
const DISPLAY_HEIGHT: u32 = 0x54BA;
const PROJECTION: u32 = 0x7670;
const ROLL: u32 = 0x7675;
const CLUSTER: u32 = 0x1F43_B675;
const TIMESTAMP: u32 = 0xE7;
const SIMPLE_BLOCK: u32 = 0xA3;
const BLOCK_GROUP: u32 = 0xA0;
const BLOCK: u32 = 0xA1;

/// Milliseconds from 1970 to 2001, where this format's clock starts.
const EPOCH_MS: i64 = 978_307_200_000;
const DEFAULT_SCALE: u64 = 1_000_000;

struct Element {
    id: u32,
    body: Span,
}

/// A number whose first byte says how long it is. `keep` leaves that mark in, as IDs do.
fn varint(source: &mut Source, at: u64, keep: bool) -> Parsed<(u64, u64)> {
    let len = source.u8(at)?.leading_zeros() as usize + 1;
    if len > 8 {
        return Err(Stop::Damaged);
    }
    let mut bytes = [0; 8];
    source.read(at, &mut bytes[8 - len..])?;
    if !keep {
        bytes[8 - len] ^= 0x80 >> (len - 1);
    }
    Ok((u64::from_be_bytes(bytes), len as u64))
}

fn element(source: &mut Source, span: Span) -> Parsed<Option<Element>> {
    if span.len() < 2 {
        return Ok(None);
    }
    let (id, id_len) = varint(source, span.start, true)?;
    let (size, size_len) = varint(source, span.start + id_len, false)?;
    let body = span.skip(id_len + size_len);
    // All ones: a size not known when it was written, as in live recordings.
    let open = size == (1 << (size_len * 7)) - 1;
    Ok(Some(Element {
        id: u32::try_from(id).map_err(|_| Stop::Damaged)?,
        body: if open { body } else { body.first(size) },
    }))
}

fn each(
    source: &mut Source,
    mut span: Span,
    visit: &mut dyn FnMut(&mut Source, &Element) -> Parsed<()>,
) -> Parsed<()> {
    while let Some(element) = tolerate(element(source, span))?.flatten() {
        tolerate(visit(source, &element))?;
        span.start = element.body.end;
    }
    Ok(())
}

fn uint(source: &mut Source, body: Span) -> Parsed<u64> {
    let len = body.len().min(8) as usize;
    let mut bytes = [0; 8];
    source.read(body.start, &mut bytes[8 - len..])?;
    Ok(u64::from_be_bytes(bytes))
}

fn float(source: &mut Source, body: Span) -> Parsed<f64> {
    match body.len() {
        4 => Ok(f64::from(f32::from_bits(source.u32be(body.start)?))),
        8 => Ok(f64::from_bits(source.u64be(body.start)?)),
        _ => Err(Stop::Damaged),
    }
}

pub fn read(source: &mut Source, info: &mut MediaInfo) -> Parsed<()> {
    let mut segment = None;
    let whole = source.whole();
    each(source, whole, &mut |_, element| {
        if element.id == SEGMENT && segment.is_none() {
            segment = Some(element.body);
        }
        Ok(())
    })?;
    let segment = segment.ok_or(Stop::Damaged)?;

    let mut found = Found::default();
    let mut at = segment;
    let mut clusters = segment;
    while let Some(element) = tolerate(element(source, at))?.flatten() {
        if element.id == CLUSTER {
            clusters = at;
            break;
        }
        tolerate(found.visit(source, &element, info))?;
        at.start = element.body.end;
    }
    // Written after the video itself, and pointed to from the front.
    for (id, position) in std::mem::take(&mut found.elsewhere) {
        let missing = match id {
            INFO => found.scale.is_none(),
            TRACKS => info.width.is_none(),
            _ => false,
        };
        if missing
            && let Some(element) = tolerate(element(source, segment.skip(position)))?.flatten()
            && element.id == id
        {
            tolerate(found.visit(source, &element, info))?;
        }
    }

    let scale = found.scale.unwrap_or(DEFAULT_SCALE);
    let ticks = match found.duration {
        Some(ticks) => Some(ticks),
        None => tolerate(last_timestamp(source, clusters))?.map(|ticks| ticks as f64),
    };
    info.duration_ms = ticks
        .map(|ticks| ticks * scale as f64 / 1e6)
        .filter(|ms| (0.5..1e12).contains(ms))
        .map(|ms| ms.round() as u64);
    Ok(())
}

#[derive(Default)]
struct Found {
    scale: Option<u64>,
    duration: Option<f64>,
    elsewhere: Vec<(u32, u64)>,
}

impl Found {
    fn visit(
        &mut self,
        source: &mut Source,
        element: &Element,
        info: &mut MediaInfo,
    ) -> Parsed<()> {
        match element.id {
            SEEK_HEAD => each(source, element.body, &mut |source, seek| {
                let (mut id, mut position) = (0, None);
                if seek.id == SEEK && self.elsewhere.len() < 64 {
                    each(source, seek.body, &mut |source, field| {
                        match field.id {
                            SEEK_ID => id = uint(source, field.body)?,
                            SEEK_POSITION => position = Some(uint(source, field.body)?),
                            _ => {}
                        }
                        Ok(())
                    })?;
                }
                if let (Ok(id), Some(position)) = (u32::try_from(id), position) {
                    self.elsewhere.push((id, position));
                }
                Ok(())
            }),
            INFO => {
                self.scale = Some(DEFAULT_SCALE);
                each(source, element.body, &mut |source, field| {
                    match field.id {
                        TIMESTAMP_SCALE => self.scale = Some(uint(source, field.body)?.max(1)),
                        DURATION => {
                            self.duration =
                                Some(float(source, field.body)?).filter(|&ticks| ticks > 0.0);
                        }
                        DATE => {
                            let nanoseconds = uint(source, field.body)? as i64;
                            info.taken_ms = dates::unix_ms(nanoseconds / 1_000_000 + EPOCH_MS)
                                .filter(|&ms| ms != EPOCH_MS);
                        }
                        _ => {}
                    }
                    Ok(())
                })
            }
            TRACKS => each(source, element.body, &mut |source, track| {
                if track.id == TRACK {
                    each(source, track.body, &mut |source, field| {
                        if field.id == VIDEO {
                            video(source, field.body, info)?;
                        }
                        Ok(())
                    })?;
                }
                Ok(())
            }),
            _ => Ok(()),
        }
    }
}

fn video(source: &mut Source, body: Span, info: &mut MediaInfo) -> Parsed<()> {
    let mut size = (0, 0);
    let mut display = (0, 0);
    let mut crop = [0; 4];
    let mut sideways = false;
    each(source, body, &mut |source, field| {
        match field.id {
            WIDTH => size.0 = uint(source, field.body)?,
            HEIGHT => size.1 = uint(source, field.body)?,
            DISPLAY_WIDTH => display.0 = uint(source, field.body)?,
            DISPLAY_HEIGHT => display.1 = uint(source, field.body)?,
            PROJECTION => each(source, field.body, &mut |source, field| {
                if field.id == ROLL {
                    let turns = float(source, field.body)? / 90.0;
                    sideways = turns.round() as i64 % 2 != 0;
                }
                Ok(())
            })?,
            id => {
                if let Some(edge) = CROP.iter().position(|&edge| edge == id) {
                    crop[edge] = uint(source, field.body)?;
                }
            }
        }
        Ok(())
    })?;
    let [bottom, top, left, right] = crop;
    let size = (
        size.0.saturating_sub(left).saturating_sub(right),
        size.1.saturating_sub(top).saturating_sub(bottom),
    );
    // Whatever its unit, the display size gives the shape of the picture. Of the
    // stored size and that shape follows the shape of one pixel.
    let pixel = (
        display.0.checked_mul(size.1).unwrap_or(0),
        display.1.checked_mul(size.0).unwrap_or(0),
    );
    let shown = super::square_pixels(size, pixel);
    let area = shown.0.saturating_mul(shown.1);
    if info.pixels().is_none_or(|pixels| pixels < area) {
        super::set_size(info, Some(shown), sideways);
    }
    Ok(())
}

/// The last timestamp in a recording whose length was never written down.
fn last_timestamp(source: &mut Source, clusters: Span) -> Parsed<u64> {
    const TAIL: u64 = 2 * 1024 * 1024;
    const STEP: usize = 4096;
    let mut last = 0;
    let mut end = clusters.end.min(source.whole().end);
    let floor = clusters.start.max(end.saturating_sub(TAIL));
    while last == 0 && end > floor {
        let start = floor.max(end.saturating_sub(STEP as u64));
        // Overlapping, so as not to miss an ID cut in two.
        let bytes = source.some(
            Span {
                start,
                end: end + 3,
            },
            STEP + 3,
        )?;
        for (index, id) in bytes.windows(4).enumerate().rev() {
            if id == CLUSTER.to_be_bytes() {
                let at = Span {
                    start: start + index as u64,
                    end: clusters.end,
                };
                if let Some(ticks) = tolerate(cluster_end(source, at))? {
                    last = ticks;
                    break;
                }
            }
        }
        end = start;
    }
    Some(last).filter(|&ticks| ticks > 0).ok_or(Stop::Damaged)
}

fn cluster_end(source: &mut Source, at: Span) -> Parsed<u64> {
    let cluster = element(source, at)?.ok_or(Stop::Damaged)?;
    let mut started = None;
    let mut last = 0;
    each(source, cluster.body, &mut |source, element| {
        let mut block = |source: &mut Source, body: Span| -> Parsed<()> {
            let (_, track_len) = varint(source, body.start, false)?;
            last = last.max(u64::from(source.u16be(body.start + track_len)?));
            Ok(())
        };
        match element.id {
            TIMESTAMP => started = Some(uint(source, element.body)?),
            SIMPLE_BLOCK => block(source, element.body)?,
            BLOCK_GROUP => each(source, element.body, &mut |source, element| {
                if element.id == BLOCK {
                    block(source, element.body)?;
                }
                Ok(())
            })?,
            _ => {}
        }
        Ok(())
    })?;
    Ok(started.ok_or(Stop::Damaged)?.saturating_add(last))
}
