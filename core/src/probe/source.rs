//! A file read a little at a time, with a limit on how much.

use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom},
};

/// Why a parser stopped before it was done.
#[derive(Debug)]
pub enum Stop {
    /// The system could not read the file.
    Io(io::Error),
    /// The file ends too soon, contradicts itself, or asks for more work than a real one does.
    Damaged,
}

pub type Parsed<T> = Result<T, Stop>;

/// Turns damage into `None`, so that the parts beside the damaged one are still read.
pub fn tolerate<T>(parsed: Parsed<T>) -> Parsed<Option<T>> {
    match parsed {
        Ok(value) => Ok(Some(value)),
        Err(Stop::Damaged) => Ok(None),
        Err(stop) => Err(stop),
    }
}

/// A stretch of the file: a box, a chunk, an embedded picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub start: u64,
    pub end: u64,
}

impl Span {
    pub fn len(self) -> u64 {
        self.end.saturating_sub(self.start)
    }

    /// The part from `offset` on; empty when there is none.
    pub fn skip(self, offset: u64) -> Self {
        Self {
            start: self.start.saturating_add(offset).min(self.end),
            end: self.end,
        }
    }

    /// At most `len` bytes from the start.
    pub fn first(self, len: u64) -> Self {
        Self {
            start: self.start,
            end: self.end.min(self.start.saturating_add(len)),
        }
    }
}

pub trait Input: Read + Seek {}
impl<T: Read + Seek> Input for T {}

const BLOCK: usize = 8 * 1024;
const BLOCKS_KEPT: usize = 8;
/// 8 MB. Real files need a few blocks; only a hostile one, or a video in
/// thousands of fragments, gets anywhere near.
const MAX_BLOCKS: u32 = 1024;
/// Bounds the time spent going round in circles inside blocks already read.
const MAX_READS: u32 = 400_000;

struct Block {
    start: u64,
    data: Vec<u8>,
    used: u32,
}

pub struct Source {
    input: Box<dyn Input>,
    len: u64,
    blocks: Vec<Block>,
    blocks_read: u32,
    reads: u32,
}

impl Source {
    pub fn of_file(file: File) -> io::Result<Self> {
        let len = file.metadata()?.len();
        Ok(Self::new(file, len))
    }

    pub fn new(input: impl Input + 'static, len: u64) -> Self {
        Self {
            input: Box::new(input),
            len,
            blocks: Vec::new(),
            blocks_read: 0,
            reads: 0,
        }
    }

    pub fn whole(&self) -> Span {
        Span {
            start: 0,
            end: self.len,
        }
    }

    /// Fills `out` from `at`; [`Stop::Damaged`] when the file ends before that.
    /// Every loop in a parser reads something, so the limits here end them all.
    pub fn read(&mut self, at: u64, out: &mut [u8]) -> Parsed<()> {
        self.reads += 1;
        if self.reads > MAX_READS {
            return Err(Stop::Damaged);
        }
        let mut done = 0;
        while done < out.len() {
            let position = at.checked_add(done as u64).ok_or(Stop::Damaged)?;
            let block = self.block(position)?;
            let from = (position - block.start) as usize;
            let available = block.data.get(from..).unwrap_or_default();
            if available.is_empty() {
                return Err(Stop::Damaged);
            }
            let count = available.len().min(out.len() - done);
            out[done..done + count].copy_from_slice(&available[..count]);
            done += count;
        }
        Ok(())
    }

    /// Whether a limit was reached: what was read since may be incomplete.
    pub fn is_spent(&self) -> bool {
        self.reads > MAX_READS || self.blocks_read > MAX_BLOCKS
    }

    fn block(&mut self, position: u64) -> Parsed<&Block> {
        if position >= self.len {
            return Err(Stop::Damaged);
        }
        let start = position - position % BLOCK as u64;
        if let Some(index) = self.blocks.iter().position(|b| b.start == start) {
            self.blocks[index].used = self.reads;
            return Ok(&self.blocks[index]);
        }
        self.blocks_read += 1;
        if self.blocks_read > MAX_BLOCKS {
            return Err(Stop::Damaged);
        }
        let index = if self.blocks.len() < BLOCKS_KEPT {
            self.blocks.push(Block {
                start,
                data: vec![0; BLOCK],
                used: 0,
            });
            self.blocks.len() - 1
        } else {
            (0..self.blocks.len())
                .min_by_key(|&i| self.blocks[i].used)
                .unwrap_or(0)
        };
        let block = &mut self.blocks[index];
        // No position matches this while the read below can still fail.
        block.start = u64::MAX;
        block.data.resize(BLOCK, 0);
        self.input.seek(SeekFrom::Start(start)).map_err(Stop::Io)?;
        let mut filled = 0;
        while filled < BLOCK {
            match self.input.read(&mut block.data[filled..]) {
                Ok(0) => break,
                Ok(count) => filled += count,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(Stop::Io(e)),
            }
        }
        block.data.truncate(filled);
        block.start = start;
        block.used = self.reads;
        Ok(block)
    }

    pub fn bytes<const N: usize>(&mut self, at: u64) -> Parsed<[u8; N]> {
        let mut out = [0; N];
        self.read(at, &mut out)?;
        Ok(out)
    }

    /// Up to `max` bytes of `span`, as many as there are.
    pub fn some(&mut self, span: Span, max: usize) -> Parsed<Vec<u8>> {
        let len = span.len().min(self.len.saturating_sub(span.start));
        let mut out = vec![0; len.min(max as u64) as usize];
        self.read(span.start, &mut out)?;
        Ok(out)
    }

    /// The text in `span` (its first `max` bytes), up to the first NUL and trimmed.
    pub fn text(&mut self, span: Span, max: usize) -> Parsed<String> {
        let bytes = self.some(span, max)?;
        let text = bytes.split(|&b| b == 0).next().unwrap_or_default();
        Ok(String::from_utf8_lossy(text).trim().to_owned())
    }

    pub fn u8(&mut self, at: u64) -> Parsed<u8> {
        Ok(self.bytes::<1>(at)?[0])
    }

    pub fn u16be(&mut self, at: u64) -> Parsed<u16> {
        self.bytes(at).map(u16::from_be_bytes)
    }

    pub fn u32be(&mut self, at: u64) -> Parsed<u32> {
        self.bytes(at).map(u32::from_be_bytes)
    }

    pub fn u64be(&mut self, at: u64) -> Parsed<u64> {
        self.bytes(at).map(u64::from_be_bytes)
    }

    pub fn u16le(&mut self, at: u64) -> Parsed<u16> {
        self.bytes(at).map(u16::from_le_bytes)
    }

    pub fn u32le(&mut self, at: u64) -> Parsed<u32> {
        self.bytes(at).map(u32::from_le_bytes)
    }

    pub fn u64le(&mut self, at: u64) -> Parsed<u64> {
        self.bytes(at).map(u64::from_le_bytes)
    }
}
