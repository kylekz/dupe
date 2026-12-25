//! CRW, the RAW files of Canon's cameras before 2004: a heap of records, with
//! the list of them at its end.

use super::{
    dates,
    source::{Parsed, Source, Span, Stop, tolerate},
};
use crate::MediaInfo;

const TAKEN: u16 = 0x180E;
const PICTURE: u16 = 0x1810;
const CAMERA: u16 = 0x080A;

pub fn read(source: &mut Source, info: &mut MediaInfo) -> Parsed<()> {
    let header = u64::from(source.u32le(2)?);
    let heap = source.whole().skip(header);
    list(source, heap, 0, info)
}

fn list(source: &mut Source, heap: Span, depth: u8, info: &mut MediaInfo) -> Parsed<()> {
    let tail = heap.end.checked_sub(4).ok_or(Stop::Damaged)?;
    let records = heap.skip(u64::from(source.u32le(tail)?));
    let count = source.u16le(records.start)?;
    for index in 0..u64::from(count) {
        let record = records.skip(2 + index * 10).start;
        let kind = source.u16le(record)?;
        // Short values are in the list itself.
        let body = if kind & 0x4000 != 0 {
            Span {
                start: record + 2,
                end: record + 10,
            }
        } else {
            let len = u64::from(source.u32le(record + 2)?);
            heap.skip(u64::from(source.u32le(record + 6)?)).first(len)
        };
        let is_heap = matches!(kind & 0x3800, 0x2800 | 0x3000);
        if is_heap && depth < 4 {
            tolerate(list(source, body, depth + 1, info))?;
        }
        match kind & 0x3FFF {
            PICTURE => {
                let width = u64::from(source.u32le(body.start)?);
                let height = u64::from(source.u32le(body.start + 4)?);
                let degrees = source.u32le(body.start + 12)?;
                let sideways = matches!(degrees, 90 | 270);
                super::set_size(info, Some((width, height)), sideways);
            }
            TAKEN => {
                let seconds = i64::from(source.u32le(body.start)?);
                info.taken_ms = dates::unix_ms(seconds * 1000);
            }
            CAMERA => info.has_camera |= !source.text(body, 32)?.is_empty(),
            _ => {}
        }
    }
    Ok(())
}
