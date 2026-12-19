use std::sync::OnceLock;

use fearless_simd::{Level, Simd, dispatch, mask8x16, prelude::*, u8x16};

/// Per-line UTF-16 offset and ASCII flag, folded into one record so a lookup
/// reads both from a single cache line rather than two parallel arrays.
#[derive(Clone, Copy)]
pub(crate) struct LineMeta {
    /// UTF-16 code-unit offset where the line starts (the UTF-16 analogue of
    /// `line_offsets`). Equal to the byte offset until a multi-byte char
    /// appears earlier in the source.
    utf16_offset: u32,
    /// Whether the line is pure ASCII. Lets a lookup on the line skip the
    /// per-byte continuation scan and use byte arithmetic.
    pub(crate) is_ascii: bool,
}

/// Maps byte offsets to 1-based (line, column) pairs and 0-based UTF-16
/// offsets. Built once; lookups are O(log n). Columns and offsets count UTF-16
/// code units (the unit JS strings index by), so `position` values slice the
/// source string even for astral characters (two units each).
pub struct LineIndex<'a> {
    source: &'a [u8],
    /// `line_offsets[i]` is the byte offset where line `i+1` starts.
    /// `line_offsets[0]` is always 0.
    line_offsets: Vec<u32>,
    /// Per-line UTF-16 offset + ASCII flag, indexed the same as
    /// `line_offsets`. Empty when `all_ascii` is true (the byte offset is the
    /// UTF-16 offset everywhere, so no lookup needs it).
    line_meta: Vec<LineMeta>,
    blocks: OnceLock<Utf16Blocks>,
    /// True when the entire source is ASCII — every lookup short-circuits
    /// without consulting `line_meta`.
    all_ascii: bool,
    /// "Skip positions" mode for HTML/JS output paths that never read them: no
    /// per-line scan, and every lookup returns the all-zero sentinel.
    disabled: bool,
}

impl<'a> LineIndex<'a> {
    /// Construct a no-op index: no line scan, and `cursor()` returns trivial
    /// values. The source slice is still held so debug helpers keep working.
    pub fn disabled_for(source: &'a str) -> Self {
        LineIndex {
            source: source.as_bytes(),
            line_offsets: Vec::new(),
            line_meta: Vec::new(),
            blocks: OnceLock::new(),
            all_ascii: true,
            disabled: true,
        }
    }

    pub fn from_source(source: &'a str) -> Self {
        let bytes = source.as_bytes();
        let (line_offsets, line_meta) = scan_lines(bytes);
        LineIndex {
            source: bytes,
            line_offsets,
            all_ascii: line_meta.is_empty(),
            line_meta,
            blocks: OnceLock::new(),
            disabled: false,
        }
    }

    /// Create a cursor for O(1) amortized lookups when offsets are roughly ascending.
    pub fn cursor(&self) -> LineIndexCursor<'_, 'a> {
        let mut cursor = LineIndexCursor {
            index: self,
            disabled: self.disabled,
            line_idx: 0,
            line_start: 0,
            line_len: u32::MAX,
            line_is_ascii: true,
            col_byte: 0,
            col_units: 0,
        };
        if !self.disabled {
            cursor.set_line(0);
        }
        cursor
    }

    /// UTF-16 offset for a 1-based `(line, col)` pair from this index;
    /// columns already count UTF-16 code units, so no source rescan is needed.
    pub fn utf16_offset_at(&self, line: u32, col: u32) -> u32 {
        if line == 0 {
            return 0;
        }
        let idx = (line - 1) as usize;
        match self.line_meta.get(idx) {
            Some(meta) => meta.utf16_offset + (col - 1),
            // No per-line meta means byte offsets equal UTF-16 offsets.
            None => self.line_offsets.get(idx).copied().unwrap_or(0) + (col - 1),
        }
    }
}

/// A cursor over a `LineIndex` that remembers the line it last resolved, so
/// any lookup landing on the same line costs two compares and a subtract.
///
/// When offsets arrive in roughly ascending order (as they do from a parser),
/// line changes scan forward from the current line instead of binary-searching.
pub struct LineIndexCursor<'idx, 'src> {
    index: &'idx LineIndex<'src>,
    /// Mirrored off the index so the skip-positions early-out is one local load.
    disabled: bool,
    line_idx: usize,
    /// `line_len` saturates on the last line so any tail offset stays in the window.
    line_start: u32,
    line_len: u32,
    line_is_ascii: bool,
    /// Invariant: `col_units` is the UTF-16 length of `line_start..col_byte`.
    col_byte: u32,
    col_units: u32,
}

impl LineIndexCursor<'_, '_> {
    #[inline(always)]
    pub fn offset_to_line_col(&mut self, offset: u32) -> (u32, u32) {
        if self.disabled {
            return (0, 0);
        }
        let mut rel = offset.wrapping_sub(self.line_start);
        if rel >= self.line_len {
            self.move_to(offset);
            rel = offset - self.line_start;
        }
        let col = if self.line_is_ascii {
            rel + 1
        } else {
            self.utf16_col(offset) + 1
        };
        (self.line_idx as u32 + 1, col)
    }

    /// Convert a byte offset into the source to a UTF-16 offset;
    /// `position.start.offset` / `position.end.offset` are JS string
    /// indices, not bytes.
    #[inline]
    pub fn byte_to_utf16_offset(&mut self, byte_offset: u32) -> u32 {
        if self.index.all_ascii || self.disabled {
            return byte_offset;
        }
        if byte_offset.wrapping_sub(self.line_start) >= self.line_len {
            self.move_to(byte_offset);
        }
        let meta = self.index.line_meta[self.line_idx];
        if self.line_is_ascii {
            meta.utf16_offset + (byte_offset - self.line_start)
        } else {
            meta.utf16_offset + self.utf16_col(byte_offset)
        }
    }

    #[inline(never)]
    fn move_to(&mut self, offset: u32) {
        let offsets = &self.index.line_offsets;
        let len = offsets.len();
        let mut idx = self.line_idx;
        // Nearby offsets are the common case; far jumps binary-search instead.
        const LINEAR_STEPS: usize = 4;
        if offset >= offsets[idx] {
            let mut steps = 0;
            while idx + 1 < len && offsets[idx + 1] <= offset {
                idx += 1;
                steps += 1;
                if steps == LINEAR_STEPS {
                    idx += offsets[idx + 1..].partition_point(|&o| o <= offset);
                    break;
                }
            }
        } else {
            let mut steps = 0;
            while idx > 0 && offsets[idx] > offset {
                idx -= 1;
                steps += 1;
                if steps == LINEAR_STEPS {
                    idx = offsets[..idx + 1].partition_point(|&o| o <= offset) - 1;
                    break;
                }
            }
        }
        self.set_line(idx);
    }

    fn set_line(&mut self, idx: usize) {
        self.line_idx = idx;
        self.line_start = self.index.line_offsets[idx];
        self.line_len = match self.index.line_offsets.get(idx + 1) {
            Some(&next) => next - self.line_start,
            None => u32::MAX - self.line_start,
        };
        self.line_is_ascii = match self.index.line_meta.get(idx) {
            Some(meta) => meta.is_ascii,
            None => true,
        };
        self.col_byte = self.line_start;
        self.col_units = 0;
    }

    /// 0-based UTF-16 column of `offset` inside the current (non-ASCII) line.
    fn utf16_col(&mut self, offset: u32) -> u32 {
        // Counting on from the last lookup or the line start would rescan a long line looked up out of order.
        if offset.wrapping_sub(self.col_byte) > FAR {
            if offset < self.col_byte && offset - self.line_start <= FAR {
                self.col_byte = self.line_start;
                self.col_units = 0;
            } else {
                self.col_units = far_utf16_col(self.index, self.line_idx, offset);
                self.col_byte = offset;
            }
        }
        self.col_units +=
            utf16_len_bytes(&self.index.source[self.col_byte as usize..offset as usize]);
        self.col_byte = offset;
        self.col_units
    }
}

/// Bytes a column lookup counts on from the previous one before it starts from the nearest block instead.
const FAR: u32 = 128;

#[cold]
#[inline(never)]
fn far_utf16_col(index: &LineIndex<'_>, line: usize, offset: u32) -> u32 {
    index
        .blocks
        .get_or_init(|| Utf16Blocks::new(index.source))
        .utf16_offset(index.source, offset)
        .wrapping_sub(index.line_meta[line].utf16_offset)
}

/// Start of each 64-byte block holding a continuation or 4-byte lead byte, with [`LineScan::shrink`] after it.
pub(crate) struct Utf16Blocks(Vec<(u32, u32)>);

impl Utf16Blocks {
    pub(crate) fn new(bytes: &[u8]) -> Self {
        let mut blocks = Vec::new();
        let mut shrink = 0u32;
        let mut add = |base: usize, block: &[u8; 64]| {
            if block.is_ascii() {
                return;
            }
            let (continuation, astral_lead) = utf16_masks(block);
            if continuation | astral_lead != 0 {
                shrink = shrink
                    .wrapping_add(continuation.count_ones())
                    .wrapping_sub(astral_lead.count_ones());
                blocks.push((base as u32, shrink));
            }
        };
        let mut chunks = bytes.chunks_exact(64);
        let mut base = 0;
        for block in &mut chunks {
            add(base, block.try_into().unwrap());
            base += 64;
        }
        let rest = chunks.remainder();
        if !rest.is_empty() {
            let mut padded = [0u8; 64];
            padded[..rest.len()].copy_from_slice(rest);
            add(base, &padded);
        }
        Self(blocks)
    }

    /// UTF-16 length of `source[..offset]`, also for an offset inside a character.
    pub(crate) fn utf16_offset(&self, source: &[u8], offset: u32) -> u32 {
        let blocks = &self.0;
        let i = blocks.partition_point(|&(start, _)| start <= offset);
        let Some(&(start, shrink_after)) = i.checked_sub(1).map(|i| &blocks[i]) else {
            return offset;
        };
        if offset - start >= 64 {
            return offset.wrapping_sub(shrink_after);
        }
        let shrink_before = i.checked_sub(2).map_or(0, |i| blocks[i].1);
        start
            .wrapping_sub(shrink_before)
            .wrapping_add(utf16_len_bytes(&source[start as usize..offset as usize]))
    }
}

/// Byte index of the last byte of every line ending in `bytes`. CommonMark
/// counts `\n`, `\r` and `\r\n` alike, so the `\r` of a CRLF is skipped and
/// the pair is reported once, at its `\n`.
pub fn line_ending_iter(bytes: &[u8]) -> impl Iterator<Item = usize> + '_ {
    memchr::memchr2_iter(b'\n', b'\r', bytes)
        .filter(move |&i| bytes[i] == b'\n' || bytes.get(i + 1) != Some(&b'\n'))
}

const SWAR_LO: u64 = 0x0101_0101_0101_0101;
const SWAR_LOW7: u64 = 0x7f7f_7f7f_7f7f_7f7f;
const SWAR_HI: u64 = 0x8080_8080_8080_8080;

/// High bit set on every byte equal to `b`; the carry-free form, so a match never flags the byte above it.
#[inline(always)]
fn eq_mask(w: u64, b: u8) -> u64 {
    let x = w ^ (SWAR_LO * b as u64);
    !(((x & SWAR_LOW7) + SWAR_LOW7) | x) & SWAR_HI
}

/// One bit per byte from the per-byte high bits of `w`.
#[inline(always)]
fn byte_bits(w: u64) -> u64 {
    (w >> 7).wrapping_mul(0x0102_0408_1020_4080) >> 56
}

/// The fallback for targets without a vector unit.
#[inline(always)]
fn swar_masks(block: &[u8; 64], word: impl Fn(u64) -> (u64, u64)) -> (u64, u64) {
    let mut masks = (0, 0);
    for (k, chunk) in block.chunks_exact(8).enumerate() {
        let (a, b) = word(u64::from_le_bytes(chunk.try_into().unwrap()));
        masks.0 |= byte_bits(a) << (k * 8);
        masks.1 |= byte_bits(b) << (k * 8);
    }
    masks
}

#[inline(always)]
fn simd_masks<S: Simd>(
    simd: S,
    block: &[u8; 64],
    vector: impl Fn(u8x16<S>) -> (mask8x16<S>, mask8x16<S>),
) -> (u64, u64) {
    let mut masks = (0, 0);
    for (k, chunk) in block.chunks_exact(16).enumerate() {
        let (a, b) = vector(u8x16::from_slice(simd, chunk));
        masks.0 |= a.to_bitmask() << (k * 16);
        masks.1 |= b.to_bitmask() << (k * 16);
    }
    masks
}

#[inline(always)]
fn swar_line_word<const CR: bool>(w: u64) -> (u64, u64) {
    let nl = eq_mask(w, b'\n');
    let ends = if CR { nl | eq_mask(w, b'\r') } else { nl };
    (ends, w & SWAR_HI)
}

#[inline(always)]
fn swar_utf16_word(w: u64) -> (u64, u64) {
    let continuation = w & !(w << 1) & SWAR_HI;
    let astral_lead = w & (w << 1) & (w << 2) & (w << 3) & SWAR_HI;
    (continuation, astral_lead)
}

/// Line endings and non-ASCII bytes of a block, one bit per byte.
#[inline(always)]
fn line_masks<const CR: bool>(block: &[u8; 64]) -> (u64, u64) {
    if Level::baseline().is_fallback() {
        return swar_masks(block, swar_line_word::<CR>);
    }
    dispatch!(Level::baseline(), simd => simd_masks(simd, block, |v| {
        let nl = v.simd_eq(u8x16::splat(simd, b'\n'));
        let ends = if CR { nl | v.simd_eq(u8x16::splat(simd, b'\r')) } else { nl };
        (ends, v.simd_ge(u8x16::splat(simd, 0x80)))
    }))
}

/// UTF-8 continuation bytes and 4-byte lead bytes (astral chars, two UTF-16 units) of a block.
fn utf16_masks(block: &[u8; 64]) -> (u64, u64) {
    if Level::baseline().is_fallback() {
        return swar_masks(block, swar_utf16_word);
    }
    dispatch!(Level::baseline(), simd => simd_masks(simd, block, |v| {
        let continuation = (v & u8x16::splat(simd, 0xc0)).simd_eq(u8x16::splat(simd, 0x80));
        (continuation, v.simd_ge(u8x16::splat(simd, 0xf0)))
    }))
}

/// Line starts (beginning with 0) and per-line metadata (empty for ASCII); agrees with `line_ending_iter` on line endings.
pub(crate) fn scan_lines(bytes: &[u8]) -> (Vec<u32>, Vec<LineMeta>) {
    // Real markdown averages ~21-27 bytes per line.
    let mut scan = LineScan {
        offsets: Vec::with_capacity(bytes.len() / 24 + 1),
        meta: Vec::new(),
        shrink: 0,
        line_utf16: 0,
        line_ascii: true,
        ascii: true,
    };
    scan.offsets.push(0);
    if memchr::memchr(b'\r', bytes).is_none() {
        scan.run::<false>(bytes);
    } else {
        scan.run::<true>(bytes);
    }
    if !scan.ascii {
        scan.meta.push(LineMeta {
            utf16_offset: scan.line_utf16,
            is_ascii: scan.line_ascii,
        });
    }
    (scan.offsets, scan.meta)
}

struct LineScan {
    offsets: Vec<u32>,
    meta: Vec<LineMeta>,
    /// Continuation bytes minus 4-byte leads so far, wrapping: a char boundary's UTF-16 offset is its byte offset minus this.
    shrink: u32,
    line_utf16: u32,
    line_ascii: bool,
    /// No non-ASCII byte seen yet, so `meta` is still empty.
    ascii: bool,
}

impl LineScan {
    fn run<const CR: bool>(&mut self, bytes: &[u8]) {
        let mut blocks = bytes.chunks_exact(64);
        let mut base = 0usize;
        for block in &mut blocks {
            self.block::<CR>(bytes, base, block.try_into().unwrap());
            base += 64;
        }
        let rest = blocks.remainder();
        if !rest.is_empty() {
            let mut padded = [0u8; 64];
            padded[..rest.len()].copy_from_slice(rest);
            self.block::<CR>(bytes, base, &padded);
        }
    }

    #[inline(always)]
    fn block<const CR: bool>(&mut self, bytes: &[u8], base: usize, block: &[u8; 64]) {
        let (ends, high) = line_masks::<CR>(block);
        if high != 0 {
            self.non_ascii_block::<CR>(bytes, base, block, ends, high);
            return;
        }
        let mut hits = ends;
        while hits != 0 {
            let j = base + hits.trailing_zeros() as usize;
            hits &= hits - 1;
            if !CR || !is_crlf_cr(bytes, j) {
                self.push_line(j as u32 + 1, self.shrink);
            }
        }
    }

    #[inline(never)]
    fn non_ascii_block<const CR: bool>(
        &mut self,
        bytes: &[u8],
        base: usize,
        block: &[u8; 64],
        ends: u64,
        high: u64,
    ) {
        if self.ascii {
            self.start_meta();
        }
        let (continuation, astral_lead) = utf16_masks(block);
        let mut line_high = high;
        let mut hits = ends;
        while hits != 0 {
            let hit = hits & hits.wrapping_neg();
            hits &= hits - 1;
            let j = base + hit.trailing_zeros() as usize;
            if CR && is_crlf_cr(bytes, j) {
                continue;
            }
            let before = hit - 1;
            if line_high & before != 0 {
                self.line_ascii = false;
            }
            line_high &= !before;
            let shrink = self
                .shrink
                .wrapping_add((continuation & before).count_ones())
                .wrapping_sub((astral_lead & before).count_ones());
            self.push_line(j as u32 + 1, shrink);
        }
        if line_high != 0 {
            self.line_ascii = false;
        }
        self.shrink = self
            .shrink
            .wrapping_add(continuation.count_ones())
            .wrapping_sub(astral_lead.count_ones());
    }

    #[inline(always)]
    fn push_line(&mut self, start: u32, shrink: u32) {
        if !self.ascii {
            self.meta.push(LineMeta {
                utf16_offset: self.line_utf16,
                is_ascii: self.line_ascii,
            });
            self.line_utf16 = start.wrapping_sub(shrink);
            self.line_ascii = true;
        }
        self.offsets.push(start);
    }

    /// Every line so far is ASCII, so its UTF-16 offset is its byte offset.
    #[cold]
    fn start_meta(&mut self) {
        self.ascii = false;
        let (&current, finished) = self.offsets.split_last().unwrap();
        self.meta.reserve(self.offsets.capacity());
        self.meta.extend(finished.iter().map(|&start| LineMeta {
            utf16_offset: start,
            is_ascii: true,
        }));
        self.line_utf16 = current;
    }
}

#[inline(always)]
fn is_crlf_cr(bytes: &[u8], j: usize) -> bool {
    bytes[j] == b'\r' && bytes.get(j + 1) == Some(&b'\n')
}

/// UTF-16 length of a UTF-8 byte slice. Continuation bytes (`0b10xxxxxx`)
/// don't count; a 4-byte sequence (lead byte ≥ `0xF0`) is an astral code
/// point (a surrogate pair, two units).
fn utf16_len_bytes(bytes: &[u8]) -> u32 {
    let mut count: u32 = 0;
    for &b in bytes {
        if (b & 0xC0) != 0x80 {
            count += if b >= 0xF0 { 2 } else { 1 };
        }
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_line() {
        let idx = LineIndex::from_source("hello");
        let mut c = idx.cursor();
        assert_eq!(c.offset_to_line_col(0), (1, 1));
        assert_eq!(c.offset_to_line_col(4), (1, 5));
    }

    #[test]
    fn two_lines() {
        let idx = LineIndex::from_source("hi\nbye");
        let mut c = idx.cursor();
        assert_eq!(c.offset_to_line_col(0), (1, 1));
        assert_eq!(c.offset_to_line_col(1), (1, 2));
        assert_eq!(c.offset_to_line_col(3), (2, 1));
        assert_eq!(c.offset_to_line_col(5), (2, 3));
    }

    #[test]
    fn trailing_newline() {
        let idx = LineIndex::from_source("abc\n");
        let mut c = idx.cursor();
        assert_eq!(c.offset_to_line_col(0), (1, 1));
        assert_eq!(c.offset_to_line_col(2), (1, 3));
        assert_eq!(c.offset_to_line_col(4), (2, 1));
    }

    #[test]
    fn multi_line() {
        let idx = LineIndex::from_source("line1\nline2\nline3");
        let mut c = idx.cursor();
        assert_eq!(c.offset_to_line_col(6), (2, 1));
        assert_eq!(c.offset_to_line_col(10), (2, 5));
        assert_eq!(c.offset_to_line_col(12), (3, 1));
        assert_eq!(c.offset_to_line_col(16), (3, 5));
    }

    #[test]
    fn lone_carriage_return_ends_a_line() {
        let idx = LineIndex::from_source("a\rb");
        let mut c = idx.cursor();
        assert_eq!(c.offset_to_line_col(0), (1, 1)); // a
        assert_eq!(c.offset_to_line_col(1), (1, 2)); // \r
        assert_eq!(c.offset_to_line_col(2), (2, 1)); // b
        assert_eq!(c.offset_to_line_col(3), (2, 2)); // end
    }

    #[test]
    fn crlf_is_one_line_ending() {
        let idx = LineIndex::from_source("a\r\nb");
        let mut c = idx.cursor();
        assert_eq!(c.offset_to_line_col(1), (1, 2)); // \r
        assert_eq!(c.offset_to_line_col(2), (1, 3)); // \n
        assert_eq!(c.offset_to_line_col(3), (2, 1)); // b
    }

    #[test]
    fn mixed_line_endings() {
        let idx = LineIndex::from_source("a\r\nb\rc\nd");
        let mut c = idx.cursor();
        assert_eq!(c.offset_to_line_col(0), (1, 1)); // a
        assert_eq!(c.offset_to_line_col(3), (2, 1)); // b
        assert_eq!(c.offset_to_line_col(5), (3, 1)); // c
        assert_eq!(c.offset_to_line_col(7), (4, 1)); // d
    }

    #[test]
    fn line_ending_iter_counts_crlf_once() {
        let collect = |s: &[u8]| line_ending_iter(s).collect::<Vec<_>>();
        assert_eq!(collect(b"a\nb\nc"), [1, 3]);
        assert_eq!(collect(b"a\rb\rc"), [1, 3]);
        assert_eq!(collect(b"a\r\nb\r\nc"), [2, 5]);
        assert_eq!(collect(b"a\r\rb"), [1, 2]);
        assert_eq!(collect(b"a\n\rb"), [1, 2]);
        assert!(collect(b"abc").is_empty());
    }

    #[test]
    fn carriage_return_at_document_edges() {
        let idx = LineIndex::from_source("\ra\r");
        let mut c = idx.cursor();
        assert_eq!(c.offset_to_line_col(0), (1, 1)); // leading \r
        assert_eq!(c.offset_to_line_col(1), (2, 1)); // a
        assert_eq!(c.offset_to_line_col(3), (3, 1)); // past the trailing \r
    }

    #[test]
    fn consecutive_carriage_returns() {
        let idx = LineIndex::from_source("a\r\r\rb");
        let mut c = idx.cursor();
        assert_eq!(c.offset_to_line_col(2), (2, 1));
        assert_eq!(c.offset_to_line_col(3), (3, 1));
        assert_eq!(c.offset_to_line_col(4), (4, 1)); // b
    }

    #[test]
    fn carriage_return_in_non_ascii_source() {
        // "ð" is 2 bytes, 1 unit; the per-line UTF-16 bookkeeping has to split
        // on the lone \r too, not just on \n.
        let idx = LineIndex::from_source("a\rð\rb");
        let mut c = idx.cursor();
        assert_eq!(c.offset_to_line_col(2), (2, 1)); // ð
        assert_eq!(c.offset_to_line_col(5), (3, 1)); // b
        assert_eq!(c.byte_to_utf16_offset(2), 2); // ð
        assert_eq!(c.byte_to_utf16_offset(5), 4); // b
        for byte_offset in [0u32, 1, 2, 4, 5, 6] {
            let (line, col) = c.offset_to_line_col(byte_offset);
            assert_eq!(
                idx.utf16_offset_at(line, col),
                c.byte_to_utf16_offset(byte_offset)
            );
        }
    }

    #[test]
    fn multi_byte_unicode_columns() {
        // ὐ is 3 bytes in UTF-8 but counts as 1 column.
        let idx = LineIndex::from_source("aὐb");
        let mut c = idx.cursor();
        assert_eq!(c.offset_to_line_col(0), (1, 1)); // a
        assert_eq!(c.offset_to_line_col(1), (1, 2)); // ὐ start
        assert_eq!(c.offset_to_line_col(4), (1, 3)); // b (ὐ ate 3 bytes, +1 col)
    }

    #[test]
    fn unicode_after_newline() {
        // Column counts reset at line start.
        let idx = LineIndex::from_source("ab\nὐcd");
        let mut c = idx.cursor();
        assert_eq!(c.offset_to_line_col(3), (2, 1)); // ὐ
        assert_eq!(c.offset_to_line_col(6), (2, 2)); // c (3 bytes after line start = col 2)
        assert_eq!(c.offset_to_line_col(7), (2, 3)); // d
    }

    #[test]
    fn ascii_lines_in_mixed_source() {
        let idx = LineIndex::from_source("abc\nx🪐y\ndef");
        let mut c = idx.cursor();
        assert_eq!(c.offset_to_line_col(0), (1, 1)); // a
        assert_eq!(c.offset_to_line_col(2), (1, 3)); // c
        assert_eq!(c.offset_to_line_col(4), (2, 1)); // x
        assert_eq!(c.offset_to_line_col(9), (2, 4)); // y (🪐 is 4 bytes, 2 UTF-16 units)
        assert_eq!(c.offset_to_line_col(11), (3, 1)); // d
        assert_eq!(c.offset_to_line_col(13), (3, 3)); // f
    }

    #[test]
    fn byte_to_utf16_offset_multibyte() {
        // "❤️" is U+2764 U+FE0F: 6 bytes, 2 units. "😀" is U+1F600: 4 bytes,
        // 2 units (surrogate pair).
        let idx = LineIndex::from_source("❤️a\n😀b");
        let mut c = idx.cursor();
        assert_eq!(c.byte_to_utf16_offset(0), 0); // ❤️
        assert_eq!(c.byte_to_utf16_offset(6), 2); // a
        assert_eq!(c.byte_to_utf16_offset(8), 4); // 😀 (the \n counts too)
        assert_eq!(c.byte_to_utf16_offset(12), 6); // b
    }

    #[test]
    fn utf16_offset_at_agrees_with_line_col() {
        let idx = LineIndex::from_source("❤️a\n😀b");
        let mut c = idx.cursor();
        for byte_offset in [0u32, 6, 8, 12, 13] {
            let (line, col) = c.offset_to_line_col(byte_offset);
            assert_eq!(
                idx.utf16_offset_at(line, col),
                c.byte_to_utf16_offset(byte_offset)
            );
        }
    }

    #[test]
    fn backward_lookups_rescan_correctly() {
        // Descending offsets on a multibyte line force the incremental
        // column progress to reset; both directions must agree.
        let idx = LineIndex::from_source("aあbいc\nxyz");
        let mut c = idx.cursor();
        let forward: Vec<_> = [0u32, 1, 4, 5, 8, 9]
            .iter()
            .map(|&o| c.offset_to_line_col(o))
            .collect();
        let backward: Vec<_> = [9u32, 8, 5, 4, 1, 0]
            .iter()
            .map(|&o| c.offset_to_line_col(o))
            .collect();
        let mut reversed = backward.clone();
        reversed.reverse();
        assert_eq!(forward, reversed);
    }

    #[test]
    fn word_fallback_masks_match_vector_masks() {
        let text = "ascii\n\u{b}x\r\ny\rð😀ὐé\u{7f}\u{80}\u{10ffff}\n tail";
        let mut block = [0u8; 64];
        block[..text.len()].copy_from_slice(text.as_bytes());
        assert_eq!(
            swar_masks(&block, swar_line_word::<false>),
            line_masks::<false>(&block)
        );
        assert_eq!(
            swar_masks(&block, swar_line_word::<true>),
            line_masks::<true>(&block)
        );
        assert_eq!(swar_masks(&block, swar_utf16_word), utf16_masks(&block));
    }

    #[test]
    fn fused_scan_matches_line_ending_iter() {
        let cases = [
            "",
            "a",
            "\n",
            "\r",
            "\r\n",
            "\n\r",
            "aaaaaaa\nbbbbbbbb\r\ncc",
            "ð12345\n1234567ð\nxxxxxxxx\ryyyyyyyy\r\n😀abcdefgh\nz",
            "abcdefg\r\nhijklmn\r\nðpqrst\nuvwxyz",
            "é\né\né\né\né\né\né\né\n",
            "seven77\rñ\r\nlong ascii line that spans several words before its end\nð",
            "ascii tail line with the multibyte character é hiding near the end\n1234567",
            "a long pure ascii line that comfortably crosses one 32-byte block boundary\nsecond line with é multibyte content also crossing a block boundary here\nand a trailing ascii line long enough to cross yet another block boundary\n",
            "0123456789012345678901234567890\n0123456789012345678901234567890\nx😀\n0123456789012345678901234567890\ntail-é",
            "abc\n\u{b}vertical tab right after a newline, inside one block\n\u{b}\u{b}",
            "abcdefg😀\nastral char split across words\n0123456789012345678901234567890😀\nsplit across blocks",
            "0123456789012345678901234567890\r\ncrlf split across blocks\r\n",
            "line one\nline two\nline three is ascii too\nfour é\nfive\n",
        ];
        for src in cases {
            let idx = LineIndex::from_source(src);
            let mut expect = vec![0u32];
            for nl in line_ending_iter(src.as_bytes()) {
                expect.push(nl as u32 + 1);
            }
            assert_eq!(idx.line_offsets, expect, "offsets for {src:?}");
            if idx.all_ascii {
                assert!(idx.line_meta.is_empty());
                continue;
            }
            assert_eq!(idx.line_meta.len(), idx.line_offsets.len());
            let bytes = src.as_bytes();
            let mut utf16_count = 0u32;
            for (i, &start) in idx.line_offsets.iter().enumerate() {
                let end = idx
                    .line_offsets
                    .get(i + 1)
                    .map_or(bytes.len(), |&e| e as usize);
                let line = &bytes[start as usize..end];
                assert_eq!(
                    idx.line_meta[i].is_ascii,
                    line.is_ascii(),
                    "line {i} of {src:?}"
                );
                assert_eq!(
                    idx.line_meta[i].utf16_offset, utf16_count,
                    "line {i} of {src:?}"
                );
                utf16_count += utf16_len_bytes(line);
            }
        }
    }

    #[test]
    fn lookups_in_any_order_count_columns_from_the_line_start() {
        let source = format!(
            "a😀\r\n{}\n{}ð\r{}",
            "é*あ😀x".repeat(200),
            "b".repeat(300),
            "\u{10ffff}ὐ".repeat(90)
        );
        let idx = LineIndex::from_source(&source);
        let mut c = idx.cursor();
        let len = source.len() as u32;
        for offset in (0..=len).map(|i| i * 7919 % (len + 1)) {
            let (line, col) = c.offset_to_line_col(offset);
            let line_start = idx.line_offsets[line as usize - 1] as usize;
            let expected = utf16_len_bytes(&source.as_bytes()[line_start..offset as usize]);
            assert_eq!(col, expected + 1, "offset {offset}");
            assert_eq!(
                c.byte_to_utf16_offset(offset),
                utf16_len_bytes(&source.as_bytes()[..offset as usize]),
                "offset {offset}"
            );
        }
    }

    #[test]
    fn alternating_lookups_on_a_long_line_stay_linear() {
        let n = 40_000;
        let source = "é".repeat(n as usize);
        let idx = LineIndex::from_source(&source);
        let mut c = idx.cursor();
        for i in 0..n {
            assert_eq!(c.offset_to_line_col(2 * i), (1, i + 1));
            assert_eq!(c.offset_to_line_col(2 * (n - i)), (1, n - i + 1));
        }
    }
}
