//! AVI videos and WebP photos.

use super::{
    dates, exif,
    source::{Parsed, Source, Span, tolerate},
};
use crate::MediaInfo;

struct Chunk {
    kind: [u8; 4],
    body: Span,
}

fn each(
    source: &mut Source,
    mut span: Span,
    visit: &mut dyn FnMut(&mut Source, &Chunk) -> Parsed<()>,
) -> Parsed<()> {
    while span.len() >= 8 {
        let Some(kind) = tolerate(source.bytes(span.start))? else {
            break;
        };
        let Some(len) = tolerate(source.u32le(span.start + 4))? else {
            break;
        };
        let len = u64::from(len);
        let body = span.skip(8).first(len);
        tolerate(visit(source, &Chunk { kind, body }))?;
        // Chunks start at even positions.
        span = span.skip(8 + len + len % 2);
    }
    Ok(())
}

pub fn webp(source: &mut Source, info: &mut MediaInfo) -> Parsed<()> {
    let mut size = None;
    let mut sideways = false;
    let chunks = source.whole().skip(12);
    each(source, chunks, &mut |source, chunk| {
        let at = chunk.body.start;
        match &chunk.kind {
            b"VP8X" => {
                let [w0, w1, w2, h0, h1, h2] = source.bytes(at + 4)?;
                let side = |bytes: [u8; 3]| {
                    let [a, b, c] = bytes.map(u64::from);
                    (a | b << 8 | c << 16) + 1
                };
                size = Some((side([w0, w1, w2]), side([h0, h1, h2])));
            }
            b"VP8 " if size.is_none() => {
                let width = source.u16le(at + 6)? & 0x3FFF;
                let height = source.u16le(at + 8)? & 0x3FFF;
                size = Some((u64::from(width), u64::from(height)));
            }
            b"VP8L" if size.is_none() => {
                let bits = u64::from(source.u32le(at + 1)?);
                size = Some(((bits & 0x3FFF) + 1, (bits >> 14 & 0x3FFF) + 1));
            }
            b"EXIF" => sideways = exif::notes(source, chunk.body, info)?,
            _ => {}
        }
        Ok(())
    })?;
    super::set_size(info, size, sideways);
    Ok(())
}

/// One stream's header: enough to tell its length.
#[derive(Default)]
struct Stream {
    video: bool,
    scale: u64,
    rate: u64,
    frames: u64,
}

pub fn avi(source: &mut Source, info: &mut MediaInfo) -> Parsed<()> {
    let chunks = source.whole().skip(12);
    each(
        source,
        chunks,
        &mut |source, list| match (&list.kind, source.bytes::<4>(list.body.start)?) {
            (b"LIST", kind) if &kind == b"hdrl" => headers(source, list.body.skip(4), info),
            (b"LIST", kind) if &kind == b"INFO" => {
                each(source, list.body.skip(4), &mut |source, chunk| {
                    if &chunk.kind == b"ICRD" {
                        let text = source.text(chunk.body, 64)?;
                        info.taken_ms = info.taken_ms.or_else(|| date_ms(&text));
                    }
                    Ok(())
                })
            }
            _ => Ok(()),
        },
    )
}

fn headers(source: &mut Source, span: Span, info: &mut MediaInfo) -> Parsed<()> {
    let mut main = None;
    let mut stream = Stream::default();
    let mut all_frames = 0;
    each(source, span, &mut |source, chunk| {
        let at = chunk.body.start;
        match &chunk.kind {
            b"avih" => {
                let microseconds = u64::from(source.u32le(at)?);
                let frames = u64::from(source.u32le(at + 16)?);
                let size = (
                    u64::from(source.u32le(at + 32)?),
                    u64::from(source.u32le(at + 36)?),
                );
                super::set_size(info, Some(size), false);
                main = Some((microseconds, frames));
            }
            b"IDIT" => {
                let text = source.text(chunk.body, 64)?;
                info.taken_ms = date_ms(&text);
            }
            b"LIST" => match &source.bytes::<4>(at)? {
                b"strl" if !stream.video => {
                    stream = stream_header(source, chunk.body.skip(4), info)?;
                }
                b"odml" => each(source, chunk.body.skip(4), &mut |source, chunk| {
                    if &chunk.kind == b"dmlh" {
                        all_frames = u64::from(source.u32le(chunk.body.start)?);
                    }
                    Ok(())
                })?,
                _ => {}
            },
            _ => {}
        }
        Ok(())
    })?;

    // Past 1 GB a file has several parts, and some writers count only the first.
    let frames = stream.frames.max(all_frames);
    let by_stream = (u128::from(frames) * 1000 * u128::from(stream.scale))
        .checked_div(u128::from(stream.rate))
        .and_then(|ms| u64::try_from(ms).ok())
        .filter(|&ms| stream.video && ms > 0);
    let by_main = main.map(|(microseconds, frames)| microseconds.saturating_mul(frames) / 1000);
    info.duration_ms = by_stream.or(by_main).filter(|&ms| ms > 0);
    Ok(())
}

fn stream_header(source: &mut Source, span: Span, info: &mut MediaInfo) -> Parsed<Stream> {
    let mut stream = Stream::default();
    each(source, span, &mut |source, chunk| {
        let at = chunk.body.start;
        match &chunk.kind {
            b"strh" => {
                stream = Stream {
                    video: &source.bytes(at)? == b"vids",
                    scale: u64::from(source.u32le(at + 20)?),
                    rate: u64::from(source.u32le(at + 24)?),
                    frames: u64::from(source.u32le(at + 32)?),
                };
            }
            b"strf" if stream.video => {
                let size = super::bitmap_size(source, at)?;
                super::set_size(info, Some(size), false);
            }
            _ => {}
        }
        Ok(())
    })?;
    Ok(stream)
}

fn date_ms(text: &str) -> Option<i64> {
    dates::asctime_ms(text).or_else(|| dates::exif_ms(text))
}
