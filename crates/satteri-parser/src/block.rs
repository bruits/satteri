mod alert;
mod attributes;
mod deflist;
mod directive;
mod math;
#[cfg(feature = "mdx")]
pub(crate) mod mdx;
#[cfg(not(feature = "mdx"))]
pub(crate) mod mdx {
    pub(crate) fn esm_start(_: &[u8]) -> bool {
        false
    }

    impl<const MDX: bool> super::Parser<'_, '_, MDX> {
        pub(super) fn mdx_esm(&mut self, _: &mut usize) -> bool {
            false
        }

        pub(super) fn mdx_flow(&mut self, _: &mut usize, _: u8) -> bool {
            false
        }

        pub(super) fn mdx_continue(&mut self, _: u32) -> bool {
            false
        }

        pub(super) fn mdx_hold_paragraph(&mut self) {}
    }
}

use crate::attributes::DeferredBlock;
use crate::defs::{Definition, Definitions, take_definitions};
use crate::{Options, Span};
use alert::ALERT_BODY;
use directive::BLOCK_DIRECTIVES;

const TAB_STOP: u32 = 4;
const EMPTY_ITEM: u8 = 1;
const MDX_HOLD: u8 = 2;
const CODE_INDENT: u32 = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Paragraph,
    Heading,
    ThematicBreak,
    Blockquote,
    List,
    ListItem,
    DescriptionDetails,
    DescriptionList,
    Html,
    Code,
    Definition,
    Frontmatter,
    FootnoteDefinition,
    Table,
    TableRow,
    TableCell,
    ContainerDirective,
    LeafDirective,
    DirectiveLabel,
    #[cfg_attr(not(feature = "mdx"), allow(dead_code))]
    Mdx,
    Close,
}

pub(crate) const SPREAD: u8 = 1;
pub(crate) const DESCRIPTION_TERM: u8 = 1;
pub(crate) const ORDERED: u8 = 2;
pub(crate) const FENCED: u8 = 1;
pub(crate) const UNCHECKED: u8 = 2;
pub(crate) const KEEPS_FINAL_EOL: u8 = 2;
pub(crate) const DEFERRED_ATTRIBUTES: u8 = 2;
pub(crate) const KEEP_FIRST_INDENT: u8 = 4;
/// The paragraph follows a task marker, so its text cannot start with a definition.
const AFTER_TASK_MARKER: u8 = 8;
pub(crate) const HEADING_TAIL: u8 = 32;
pub(crate) const EMPTY_LAST_LINE: u8 = 64;
pub(crate) const HAS_ATTRIBUTES: u8 = 128;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Block {
    pub kind: Kind,
    /// Heading depth, fence character, list item `checked`, or other per-kind byte.
    pub tag: u8,
    pub flags: u8,
    pub start: u32,
    pub end: u32,
    pub first_line: u32,
    pub line_count: u32,
    /// List start number, or an index into the per-kind side tables.
    pub aux: u32,
}

impl Block {
    pub(crate) fn new(kind: Kind, start: usize) -> Self {
        Self {
            kind,
            tag: 0,
            flags: 0,
            start: start as u32,
            end: start as u32,
            first_line: 0,
            line_count: 0,
            aux: 0,
        }
    }

    pub(crate) fn lines<'b>(&self, blocks: &'b Blocks) -> &'b [Span] {
        &blocks.lines[self.first_line as usize..(self.first_line + self.line_count) as usize]
    }

    pub(crate) fn pads<'b>(&self, blocks: &'b Blocks) -> &'b [(u32, u8)] {
        let from = blocks.pads.partition_point(|&(l, _)| l < self.first_line);
        let to = blocks
            .pads
            .partition_point(|&(l, _)| l < self.first_line + self.line_count);
        &blocks.pads[from..to]
    }
}

#[derive(Default)]
pub(crate) struct Blocks {
    pub items: Vec<Block>,
    pub lines: Vec<Span>,
    pub definitions: Vec<Definition>,
    pub infos: Vec<Span>,
    pub aligns: Vec<u8>,
    /// Virtual spaces from partially consumed tabs, as (line index, count).
    pub pads: Vec<(u32, u8)>,
    /// Attribute block contents by block record, in record order.
    pub attributes: Vec<(u32, Span)>,
    pub deferred: Vec<DeferredBlock>,
    #[cfg(feature = "mdx")]
    pub mdx_errors: Vec<(usize, String)>,
}

/// What opening blocks left for the rest of a line.
#[derive(Clone, Copy)]
struct LineBlocks {
    depth: usize,
    leaf_is_container: bool,
    opened: bool,
}

#[expect(
    clippy::struct_excessive_bools,
    reason = "independent parser state flags, each read on its own"
)]
#[derive(Clone, Copy)]
struct Open {
    kind: Kind,
    record: u32,
    marker: u8,
    content_indent: u32,
    start_line: u32,
    has_child: bool,
    last_line_blank: bool,
    last_child_blank: bool,
    last_child_inner_blank: bool,
    marker_line_end: u32,
    last_child: u32,
}

impl Open {
    fn new(kind: Kind, record: usize, line: u32) -> Self {
        Self {
            kind,
            record: record as u32,
            marker: 0,
            content_indent: 0,
            start_line: line,
            has_child: false,
            last_line_blank: false,
            last_child_blank: false,
            last_child_inner_blank: false,
            marker_line_end: 0,
            last_child: u32::MAX,
        }
    }

    fn ends_with_blank(&self) -> bool {
        self.last_line_blank
            || (matches!(self.kind, Kind::List | Kind::ListItem) && self.last_child_ends_blank())
    }

    fn last_child_ends_blank(&self) -> bool {
        self.last_child_blank || self.last_child_inner_blank
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LeafKind {
    Paragraph,
    Fenced {
        ch: u8,
        len: u32,
        indent: u32,
    },
    Indented,
    Html(u8),
    Table,
    /// MDX ESM or flow JSX and expressions, whose content ends at this offset.
    #[cfg_attr(not(feature = "mdx"), allow(dead_code))]
    Mdx(u32),
}

#[derive(Clone, Copy)]
struct Leaf {
    kind: LeafKind,
    record: u32,
    last_line_blank: bool,
    last_indented_end: u32,
}

#[expect(
    clippy::struct_excessive_bools,
    reason = "independent parser state flags, each read on its own"
)]
struct Parser<'a, 'd, const MDX: bool> {
    text: &'a str,
    src: &'a [u8],
    options: Options,
    defs: &'d mut Definitions,
    out: Blocks,
    line_start: usize,
    line_end: usize,
    offset: usize,
    column: u32,
    partial_tab: bool,
    first_nonspace: usize,
    first_nonspace_column: u32,
    /// Offsets a thematic break can't start at, from the last scan for one that failed.
    no_thematic_break: std::ops::Range<usize>,
    indent: u32,
    blank: bool,
    line_number: u32,
    open: Vec<Open>,
    root: Open,
    leaf: Option<Leaf>,
    table_cells: Vec<Cell>,
    pending_task: Option<(u32, u8, u32)>,
    /// Line-start work for the next line: [`EMPTY_ITEM`] and [`MDX_HOLD`] bits.
    line_pending: u8,
    one_line_code: Option<u32>,
    leaf_settled: bool,
    at_eof: bool,
    after_prefixes: usize,
    /// The last description list closed, as (record, index of its close), which a following term may reopen.
    closed_description_list: Option<(u32, u32)>,
    /// The paragraph continues through the lines that start before this offset, without opening containers.
    #[cfg_attr(not(feature = "mdx"), allow(dead_code))]
    mdx_hold: usize,
    /// Outcomes of the flow scans so far, which all end where the source does.
    #[cfg(feature = "mdx")]
    mdx_scans: crate::mdx::Scans,
    /// One past the index of the last fenced line that only the fence indent emptied.
    indent_only_line: u32,
}

impl Blocks {
    /// `block`'s index in `items`, taken from its address so a loop over `items` carries no counter.
    pub(crate) fn record_of(&self, block: &Block) -> u32 {
        ((std::ptr::from_ref(block).addr() - self.items.as_ptr().addr()) / size_of::<Block>())
            as u32
    }

    pub(crate) fn clear(&mut self) {
        self.items.clear();
        self.lines.clear();
        self.definitions.clear();
        self.infos.clear();
        self.aligns.clear();
        self.pads.clear();
        self.attributes.clear();
        self.deferred.clear();
        #[cfg(feature = "mdx")]
        self.mdx_errors.clear();
    }
}

pub(crate) fn parse_blocks(
    source: &str,
    options: Options,
    definitions: &mut Definitions,
    out: Blocks,
) -> Blocks {
    if options.contains(Options::ENABLE_MDX) {
        parse_blocks_with::<true>(source, options, definitions, out)
    } else {
        parse_blocks_with::<false>(source, options, definitions, out)
    }
}

/// MDX documents get their own instance of the line parser, so plain Markdown pays nothing for its rules.
#[expect(
    clippy::too_many_lines,
    reason = "builds the parser, runs its line loop and closes what the input left open"
)]
fn parse_blocks_with<const MDX: bool>(
    source: &str,
    options: Options,
    definitions: &mut Definitions,
    mut out: Blocks,
) -> Blocks {
    out.clear();
    let mut p = Parser::<MDX> {
        text: source,
        src: source.as_bytes(),
        options,
        defs: definitions,
        out,
        line_start: 0,
        line_end: 0,
        offset: 0,
        column: 0,
        partial_tab: false,
        first_nonspace: 0,
        first_nonspace_column: 0,
        no_thematic_break: 0..0,
        indent: 0,
        blank: false,
        line_number: 0,
        open: Vec::new(),
        root: Open::new(Kind::Close, 0, 0),
        leaf: None,
        table_cells: Vec::new(),
        pending_task: None,
        line_pending: 0,
        one_line_code: None,
        leaf_settled: false,
        at_eof: false,
        after_prefixes: 0,
        closed_description_list: None,
        mdx_hold: 0,
        #[cfg(feature = "mdx")]
        mdx_scans: crate::mdx::Scans::default(),
        indent_only_line: 0,
    };
    p.out.items.reserve(source.len() / 40 + 4);
    p.out.lines.reserve(source.len() / 30 + 4);
    let bytes = source.as_bytes();
    let has_cr = memchr::memchr(b'\r', bytes).is_some();
    let mut newlines = NewlineScanner::new(bytes);
    let mut pos = 0;
    if let Some((block, after)) = frontmatter(bytes, options) {
        p.out
            .infos
            .push(Span::new(block.first_line as usize, block.aux as usize));
        let mut b = block;
        b.aux = p.out.infos.len() as u32 - 1;
        p.out.items.push(b);
        p.root.has_child = true;
        pos = after;
    }
    while pos < bytes.len() {
        let line_end = if has_cr {
            memchr::memchr2(b'\n', b'\r', &bytes[pos..]).map_or(bytes.len(), |i| pos + i)
        } else {
            newlines.next(pos)
        };
        let next = match bytes.get(line_end) {
            Some(b'\r') if bytes.get(line_end + 1) == Some(&b'\n') => line_end + 2,
            Some(_) => line_end + 1,
            None => line_end,
        };
        p.line_number += 1;
        p.process_line(pos, line_end);
        if p.line_pending & EMPTY_ITEM != 0 {
            p.drop_empty_item_after_content(pos, line_end);
        }
        pos = next;
    }
    if let Some(leaf) = p.leaf {
        let unclosed = match leaf.kind {
            LeafKind::Fenced { .. } => true,
            LeafKind::Html(t) => t <= 5,
            _ => false,
        };
        if unclosed && matches!(leaf.kind, LeafKind::Fenced { .. }) {
            p.leaf_settled = true;
            let b = p.out.items[leaf.record as usize];
            let last_line = b.first_line + b.line_count;
            let code = !matches!(leaf.kind, LeafKind::Fenced { ch: b'$', .. });
            let last_empty = b.line_count > 0
                && p.out.lines[last_line as usize - 1].is_empty()
                && p.out.pads.last().is_none_or(|&(l, _)| l != last_line - 1);
            let prefix_only_last_line = code
                && last_empty
                && p.out.lines[last_line as usize - 1].end as usize == bytes.len();
            // Whitespace the fence indent took still belongs to the code, so it ends with the source.
            let indent_only = prefix_only_last_line && p.indent_only_line == last_line;
            let in_quote = p.open.iter().any(|c| c.kind == Kind::Blockquote);
            let b = &mut p.out.items[leaf.record as usize];
            if prefix_only_last_line {
                b.line_count -= 1;
                b.end = if p.open.is_empty() || indent_only {
                    bytes.len() as u32
                } else {
                    p.line_start as u32
                };
                for c in &mut p.open {
                    c.marker_line_end = bytes.len() as u32;
                }
            } else if !in_quote {
                b.end = bytes.len() as u32;
            } else if code && last_empty {
                // The phantom line after the final line ending has no `>`, so the quote exits and trims it.
                b.line_count -= 1;
            }
        }
    }
    p.at_eof = true;
    p.close_leaf();
    while !p.open.is_empty() {
        p.close_container();
    }
    extend_quoted_container_ends(bytes, &mut p.out.items);
    if p.options.contains(Options::ENABLE_ATTRIBUTES) {
        p.place_block_attributes();
    }
    p.out
}

#[derive(Clone, Copy)]
struct QuirkFrame {
    record: usize,
    kind: Kind,
    blockquotes_above: u32,
    list_item_above: bool,
}

/// Remark ends a quoted list, and a last nested blockquote, after trailing marker-only lines its ancestors claim.
fn extend_quoted_container_ends(src: &[u8], items: &mut [Block]) {
    let mut stack: Vec<QuirkFrame> = Vec::new();
    let mut marker_lines = MarkerLineCache::default();
    for idx in 0..items.len() {
        let kind = items[idx].kind;
        if matches!(
            kind,
            Kind::Blockquote
                | Kind::List
                | Kind::ListItem
                | Kind::FootnoteDefinition
                | Kind::Table
                | Kind::TableRow
                | Kind::ContainerDirective
                | Kind::DescriptionList
                | Kind::DescriptionDetails
        ) {
            let (blockquotes_above, list_item_above) = stack.last().map_or((0, false), |f| {
                (
                    f.blockquotes_above + u32::from(f.kind == Kind::Blockquote),
                    f.list_item_above || f.kind == Kind::ListItem,
                )
            });
            stack.push(QuirkFrame {
                record: idx,
                kind,
                blockquotes_above,
                list_item_above,
            });
            continue;
        }
        if kind != Kind::Close {
            continue;
        }
        let Some(frame) = stack.pop() else { continue };
        let next = items
            .get(idx + 1)
            .filter(|b| b.kind != Kind::Close)
            .map(|b| b.start as usize);
        let end = items[frame.record].end as usize;
        let extended = match frame.kind {
            Kind::ListItem
                if end > 0
                    && matches!(src.get(end - 1), Some(b'\n' | b'\r'))
                    && items.get(idx + 1).is_some_and(|b| b.kind == Kind::ListItem)
                    && items.get(idx + 2).is_some_and(|b| b.kind != Kind::Close) =>
            {
                Some(items[idx + 2].start as usize).filter(|&child| child > end)
            }
            Kind::List if frame.blockquotes_above > 0 && !frame.list_item_above => extend_list_end(
                src,
                end,
                next.unwrap_or(src.len()),
                frame.blockquotes_above as usize,
            ),
            Kind::Blockquote if frame.blockquotes_above > 0 && next.is_none() => {
                extend_blockquote_end(
                    src,
                    end,
                    frame.blockquotes_above as usize,
                    &mut marker_lines,
                )
            }
            _ => None,
        };
        if let Some(new_end) = extended {
            items[frame.record].end = new_end as u32;
        }
        if next.is_none()
            && let Some(parent) = stack.last()
        {
            let child_end = items[frame.record].end;
            let parent_end = &mut items[parent.record].end;
            *parent_end = (*parent_end).max(child_end);
        }
    }
}

fn skip_line_ending(src: &[u8], mut pos: usize) -> usize {
    if src.get(pos) == Some(&b'\r') {
        pos += 1;
        if src.get(pos) == Some(&b'\n') {
            pos += 1;
        }
    } else if src.get(pos) == Some(&b'\n') {
        pos += 1;
    }
    pos
}

fn extend_list_end(src: &[u8], end: usize, next_start: usize, markers: usize) -> Option<usize> {
    if next_start <= end {
        return None;
    }
    let mut pos = end;
    let mut new_end = end;
    let mut saw_blank = false;
    while pos < next_start {
        pos = skip_line_ending(src, pos);
        if pos >= next_start {
            break;
        }
        let mut cols = 0;
        let mut ws = pos;
        while ws < src.len() && is_space_or_tab(src[ws]) && cols < 4 {
            cols += if src[ws] == b'\t' { 4 - (cols % 4) } else { 1 };
            ws += 1;
        }
        if cols >= 4 {
            break;
        }
        let mut found = 0;
        let mut scan = pos;
        while found < markers && scan < src.len() {
            while scan < src.len() && is_space_or_tab(src[scan]) {
                scan += 1;
            }
            if src.get(scan) != Some(&b'>') {
                break;
            }
            scan += 1;
            found += 1;
        }
        if found < markers {
            break;
        }
        let mut p = scan;
        while p < src.len() && is_space_or_tab(src[p]) {
            p += 1;
        }
        if src.get(p).is_none_or(|&b| b == b'\n' || b == b'\r') {
            new_end = p;
            saw_blank = true;
            pos = p;
        } else {
            if !saw_blank && src[p] == b'>' {
                new_end = scan;
            }
            break;
        }
    }
    (new_end > end).then_some(new_end)
}

fn extend_blockquote_end(
    src: &[u8],
    end: usize,
    markers: usize,
    cache: &mut MarkerLineCache,
) -> Option<usize> {
    let mut pos = end;
    let mut new_end = None;
    while pos < src.len() {
        pos = skip_line_ending(src, pos);
        if pos >= src.len() {
            break;
        }
        let line = cache.measure(src, pos);
        let blank_after = src.get(line.rest).is_none_or(|&b| b == b'\n' || b == b'\r');
        if line.markers != markers || !blank_after {
            break;
        }
        new_end = Some(line.after_markers);
        pos = line.rest;
    }
    new_end
}

/// Nested blockquotes that end together all test the same next line, so it is measured once.
#[derive(Default)]
struct MarkerLineCache {
    last: Option<(usize, MarkerLine)>,
}

#[derive(Clone, Copy)]
struct MarkerLine {
    markers: usize,
    after_markers: usize,
    rest: usize,
}

impl MarkerLineCache {
    fn measure(&mut self, src: &[u8], start: usize) -> MarkerLine {
        if let Some((cached, line)) = self.last
            && cached == start
        {
            return line;
        }
        let mut line = MarkerLine {
            markers: 0,
            after_markers: start,
            rest: start,
        };
        loop {
            let mut p = line.after_markers;
            while p < src.len() && is_space_or_tab(src[p]) {
                p += 1;
            }
            line.rest = p;
            if src.get(p) != Some(&b'>') {
                break;
            }
            line.markers += 1;
            line.after_markers = p + 1;
        }
        self.last = Some((start, line));
        line
    }
}

/// Finds `\n` through a 64-byte bitmask, so a short line costs a mask lookup rather than a search setup.
struct NewlineScanner<'a> {
    bytes: &'a [u8],
    base: usize,
    mask: u64,
}

impl<'a> NewlineScanner<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self {
            bytes,
            base: 0,
            mask: newline_mask(bytes, 0),
        }
    }

    #[inline]
    fn next(&mut self, from: usize) -> usize {
        if from >= self.base + 64 {
            self.base = from & !63;
            self.mask = newline_mask(self.bytes, self.base);
        }
        let mut m = self.mask & (!0u64 << (from - self.base));
        loop {
            if m != 0 {
                return self.base + m.trailing_zeros() as usize;
            }
            self.base += 64;
            if self.base >= self.bytes.len() {
                return self.bytes.len();
            }
            self.mask = newline_mask(self.bytes, self.base);
            m = self.mask;
        }
    }
}

fn newline_mask(bytes: &[u8], base: usize) -> u64 {
    let block = &bytes[base.min(bytes.len())..(base + 64).min(bytes.len())];
    match block.first_chunk::<64>() {
        Some(words) if crate::simd::enabled() => crate::simd::newlines64(words),
        Some(words) => newline_mask_swar(words),
        None => block
            .iter()
            .enumerate()
            .fold(0, |mask, (i, &b)| mask | (u64::from(b == b'\n') << i)),
    }
}

fn line_bounds(src: &[u8], start: usize) -> (usize, usize) {
    let end = memchr::memchr2(b'\n', b'\r', &src[start..]).map_or(src.len(), |i| start + i);
    let next = match src.get(end) {
        Some(b'\r') if src.get(end + 1) == Some(&b'\n') => end + 2,
        Some(_) => end + 1,
        None => end,
    };
    (end, next)
}

/// Returns the block (value span in `first_line..aux`) and where parsing resumes.
fn frontmatter(src: &[u8], options: Options) -> Option<(Block, usize)> {
    let fence = *src.first()?;
    let enabled = match fence {
        b'-' => options.contains(Options::ENABLE_YAML_STYLE_METADATA_BLOCKS),
        b'+' => options.contains(Options::ENABLE_PLUSES_DELIMITED_METADATA_BLOCKS),
        _ => false,
    };
    if !enabled || src.get(..3)?.iter().any(|&b| b != fence) || src.get(3) == Some(&fence) {
        return None;
    }
    let (open_end, mut line) = line_bounds(src, 0);
    if !src[3..open_end].iter().all(u8::is_ascii_whitespace) {
        return None;
    }
    let content_start = line;
    while line < src.len() {
        let (end, next) = line_bounds(src, line);
        let text = &src[line..end];
        let run = |c: u8| text.iter().take_while(|&&b| b == c).count();
        let closes = (run(fence) == 3 || (fence == b'-' && run(b'.') == 3))
            && text[3..].iter().all(|&b| b == b' ');
        if closes {
            let mut value_end = line;
            if value_end > content_start {
                value_end -= if src[value_end - 1] == b'\n'
                    && src.get(value_end.wrapping_sub(2)) == Some(&b'\r')
                {
                    2
                } else {
                    1
                };
            }
            let mut b = Block::new(Kind::Frontmatter, 0);
            b.tag = fence;
            b.end = end as u32;
            b.first_line = content_start as u32;
            b.aux = value_end.max(content_start) as u32;
            return Some((b, next));
        }
        line = next;
    }
    None
}

fn starts_list_item(rest: &[u8]) -> bool {
    let digits = rest
        .iter()
        .take(9)
        .take_while(|b| b.is_ascii_digit())
        .count();
    let after = match rest.first() {
        Some(b'-' | b'+' | b'*') => 1,
        Some(b'0'..=b'9') if matches!(rest.get(digits), Some(b'.' | b')')) => digits + 1,
        _ => return false,
    };
    rest.get(after).is_none_or(|&b| b == b' ' || b == b'\t')
}

fn skip_spaces(src: &[u8], mut at: u32) -> u32 {
    while src.get(at as usize).is_some_and(|&b| is_space_or_tab(b)) {
        at += 1;
    }
    at
}

fn newline_mask_swar(words: &[u8; 64]) -> u64 {
    let mut mask = 0u64;
    for (k, chunk) in words.chunks_exact(8).enumerate() {
        let x = u64::from_le_bytes(chunk.try_into().unwrap_or([0; 8])) ^ 0x0a0a_0a0a_0a0a_0a0a;
        let zero = !(((x & 0x7f7f_7f7f_7f7f_7f7f).wrapping_add(0x7f7f_7f7f_7f7f_7f7f))
            | x
            | 0x7f7f_7f7f_7f7f_7f7f);
        mask |= ((zero >> 7).wrapping_mul(0x0102_0408_1020_4080) >> 56) << (k * 8);
    }
    mask
}

#[inline]
fn is_space_or_tab(b: u8) -> bool {
    b == b' ' || b == b'\t'
}

const MAY_START: u8 = 1;
const MAY_START_ESM: u8 = 2;

/// Line-start byte classes; the ESM bit lets plain Markdown skip the MDX `import`/`export` test.
static START: [u8; 256] = {
    let mut t = [0; 256];
    let starts = b">#`~<-_*+=0123456789|:[${";
    let mut i = 0;
    while i < starts.len() {
        t[starts[i] as usize] = MAY_START;
        i += 1;
    }
    t[b'i' as usize] = MAY_START_ESM;
    t[b'e' as usize] = MAY_START_ESM;
    t
};

impl<const MDX: bool> Parser<'_, '_, MDX> {
    /// Indent that makes indented code; MDX has none, so any indent may start a block.
    const INDENTED: u32 = if MDX { u32::MAX } else { CODE_INDENT };

    #[inline]
    fn peek(&self, at: usize) -> u8 {
        if at < self.line_end {
            self.src[at]
        } else {
            b'\n'
        }
    }

    fn find_first_nonspace(&mut self) {
        let mut chars_to_tab = TAB_STOP - (self.column % TAB_STOP);
        if self.first_nonspace <= self.offset {
            self.first_nonspace = self.offset;
            self.first_nonspace_column = self.column;
            loop {
                match self.peek(self.first_nonspace) {
                    b' ' => {
                        self.first_nonspace += 1;
                        self.first_nonspace_column += 1;
                        chars_to_tab -= 1;
                        if chars_to_tab == 0 {
                            chars_to_tab = TAB_STOP;
                        }
                    }
                    b'\t' => {
                        self.first_nonspace += 1;
                        self.first_nonspace_column += chars_to_tab;
                        chars_to_tab = TAB_STOP;
                    }
                    _ => break,
                }
            }
        }
        self.indent = self.first_nonspace_column - self.column;
        self.blank = self.first_nonspace >= self.line_end;
    }

    fn advance_offset(&mut self, mut count: u32, columns: bool) {
        while count > 0 && self.offset < self.line_end {
            if self.src[self.offset] == b'\t' {
                let chars_to_tab = TAB_STOP - (self.column % TAB_STOP);
                if columns {
                    self.partial_tab = chars_to_tab > count;
                    let advance = count.min(chars_to_tab);
                    self.column += advance;
                    if !self.partial_tab {
                        self.offset += 1;
                    }
                    count -= advance;
                } else {
                    self.partial_tab = false;
                    self.column += chars_to_tab;
                    self.offset += 1;
                    count -= 1;
                }
            } else {
                self.partial_tab = false;
                self.offset += 1;
                self.column += 1;
                count -= 1;
            }
        }
    }

    fn advance_to(&mut self, target: usize) {
        if target > self.offset {
            self.advance_offset((target - self.offset) as u32, false);
        }
    }

    #[inline]
    fn root_fast_line(&mut self, start: usize, end: usize) -> bool {
        let bytes = self.src;
        let mut i = start;
        while i < end && bytes[i] == b' ' {
            i += 1;
        }
        let leaf = match self.leaf {
            None => None,
            Some(l) if l.kind == LeafKind::Paragraph => Some(l),
            Some(Leaf {
                kind: LeafKind::Fenced { ch, indent, .. },
                record,
                ..
            }) => {
                if (i < end && bytes[i] == b'\t')
                    || (i < end
                        && bytes[i] == ch
                        && (i - start <= 3 || (i - start) < Self::INDENTED as usize))
                {
                    return false;
                }
                let from = start + (i - start).min(indent as usize);
                self.out.lines.push(Span::new(from, end));
                self.root.last_line_blank = false;
                let b = &mut self.out.items[record as usize];
                b.line_count += 1;
                b.end = end as u32;
                return true;
            }
            Some(_) => return false,
        };
        if i - start >= CODE_INDENT as usize || (i < end && bytes[i] == b'\t') {
            return false;
        }
        if i >= end {
            if leaf.is_some() {
                self.close_leaf();
            }
            if self.root.has_child {
                self.root.last_child_blank = true;
            }
            self.root.last_line_blank = true;
            return true;
        }
        let class = START[bytes[i] as usize];
        if class & MAY_START != 0
            || (MDX
                && class & MAY_START_ESM != 0
                && leaf.is_none()
                && i == start
                && mdx::esm_start(&bytes[i..]))
        {
            return false;
        }
        self.root.last_line_blank = false;
        let record = if let Some(mut l) = leaf {
            l.last_line_blank = false;
            self.leaf = Some(l);
            l.record as usize
        } else {
            self.root.has_child = true;
            self.root.last_child_blank = false;
            self.root.last_child_inner_blank = false;
            let mut b = Block::new(Kind::Paragraph, i);
            b.first_line = self.out.lines.len() as u32;
            self.out.items.push(b);
            let record = self.out.items.len() - 1;
            self.leaf = Some(Leaf {
                kind: LeafKind::Paragraph,
                record: record as u32,
                last_line_blank: false,
                last_indented_end: 0,
            });
            record
        };
        let content_start = if leaf.is_some() { start } else { i };
        self.out.lines.push(Span::new(content_start, end));
        let b = &mut self.out.items[record];
        b.line_count += 1;
        b.end = end as u32;
        true
    }

    /// A line that closes an empty item and opens anything but indented code ends its effect on later lines.
    #[cold]
    #[inline(never)]
    fn drop_empty_item_after_content(&mut self, start: usize, end: usize) {
        let blank = self.src[start..end].iter().all(|&b| is_space_or_tab(b));
        let code = matches!(
            self.leaf,
            Some(Leaf {
                kind: LeafKind::Indented,
                ..
            })
        );
        if !blank && !code {
            self.line_pending &= !EMPTY_ITEM;
        }
    }

    fn process_line(&mut self, start: usize, end: usize) {
        let after_empty_item = self.line_pending != 0 && {
            if self.line_pending & MDX_HOLD != 0 {
                self.mdx_hold_paragraph();
            }
            self.line_pending & EMPTY_ITEM != 0
                && !self.src[start..end].iter().all(|&b| is_space_or_tab(b))
        };
        if after_empty_item {
            self.line_pending &= !EMPTY_ITEM;
        }
        if self.open.is_empty() && self.root_fast_line(start, end) {
            return;
        }
        self.start_line(start, end);
        let (matched, all_matched) = self.match_containers();
        let Some(leaf_matched) = self.continue_leaf(matched, all_matched) else {
            return;
        };
        let Some(blocks) =
            self.open_new_blocks(matched, all_matched, leaf_matched, after_empty_item)
        else {
            return;
        };
        self.add_line_text(blocks, matched);
    }

    #[inline(always)]
    fn start_line(&mut self, start: usize, end: usize) {
        self.line_start = start;
        self.line_end = end;
        self.offset = start;
        self.column = 0;
        self.partial_tab = false;
        self.first_nonspace = start;
        self.first_nonspace_column = 0;
        self.blank = false;
    }

    /// How many open containers the line continues, and whether that is all of them.
    #[inline(always)]
    fn match_containers(&mut self) -> (usize, bool) {
        let mut matched = 0;
        let mut all_matched = true;
        while matched < self.open.len() {
            self.find_first_nonspace();
            let c = self.open[matched];
            let ok = match c.kind {
                Kind::Blockquote => {
                    if (self.indent <= 3 || self.indent < Self::INDENTED)
                        && self.peek(self.first_nonspace) == b'>'
                    {
                        self.advance_to(self.first_nonspace + 1);
                        if is_space_or_tab(self.peek(self.offset)) {
                            self.advance_offset(1, true);
                        }
                        self.open[matched].marker_line_end = self.line_end as u32;
                        true
                    } else {
                        false
                    }
                }
                Kind::ListItem | Kind::DescriptionDetails => {
                    if self.blank && !c.has_child {
                        false
                    } else if self.indent >= c.content_indent {
                        self.advance_offset(c.content_indent, true);
                        true
                    } else if self.blank {
                        self.advance_to(self.first_nonspace);
                        true
                    } else {
                        false
                    }
                }
                Kind::FootnoteDefinition => {
                    if self.indent >= CODE_INDENT {
                        self.advance_offset(CODE_INDENT, true);
                        true
                    } else if self.blank {
                        self.advance_to(self.first_nonspace);
                        true
                    } else {
                        false
                    }
                }
                _ => true,
            };
            if !ok {
                all_matched = false;
                break;
            }
            matched += 1;
        }
        (matched, all_matched)
    }

    /// Whether the open leaf continues; `None` when it takes the whole line.
    #[inline(always)]
    fn continue_leaf(&mut self, matched: usize, all_matched: bool) -> Option<bool> {
        self.after_prefixes = self.offset;
        let mut leaf_matched = false;
        if all_matched && let Some(leaf) = self.leaf {
            self.find_first_nonspace();
            match leaf.kind {
                LeafKind::Fenced { ch, len, indent } => {
                    if (self.indent <= 3 || self.indent < Self::INDENTED)
                        && self.peek(self.first_nonspace) == ch
                        && self.closing_fence(ch, len)
                    {
                        self.leaf_end(self.line_end);
                        self.leaf_settled = true;
                        self.close_leaf();
                        return None;
                    }
                    let mut i = indent;
                    while i > 0 && is_space_or_tab(self.peek(self.offset)) {
                        self.advance_offset(1, true);
                        i -= 1;
                    }
                    if i < indent && self.offset >= self.line_end {
                        self.indent_only_line = self.out.lines.len() as u32 + 1;
                    }
                    self.add_leaf_line(self.offset);
                    self.set_blank_flags(self.open.len(), true);
                    return None;
                }
                LeafKind::Indented => {
                    if self.indent >= CODE_INDENT {
                        self.advance_offset(CODE_INDENT, true);
                        leaf_matched = true;
                        if let Some(l) = self.leaf.as_mut() {
                            l.last_indented_end = self.line_end as u32;
                        }
                    } else if self.blank {
                        self.advance_to(self.first_nonspace);
                        leaf_matched = true;
                    }
                }
                LeafKind::Html(t) => {
                    leaf_matched = !(self.blank && (t == 6 || t == 7));
                    if leaf_matched
                        && self.options.contains(Options::ENABLE_CONTAINER_DIRECTIVE)
                        && self.close_directive_fence(matched)
                    {
                        return None;
                    }
                }
                LeafKind::Paragraph | LeafKind::Table => leaf_matched = !self.blank,
                LeafKind::Mdx(end) => {
                    if self.mdx_continue(end) {
                        return None;
                    }
                    leaf_matched = !self.blank;
                }
            }
        }
        Some(leaf_matched)
    }

    /// Opens the blocks the line starts; `None` when one of them takes the whole line.
    #[inline(always)]
    #[expect(
        clippy::too_many_lines,
        reason = "tries each block start in CommonMark's order, which is the logic"
    )]
    fn open_new_blocks(
        &mut self,
        matched: usize,
        all_matched: bool,
        leaf_matched: bool,
        after_empty_item: bool,
    ) -> Option<LineBlocks> {
        let mut depth = matched;
        let mut leaf_is_container = leaf_matched;
        if self.options.intersects(BLOCK_DIRECTIVES)
            && self.directive_ends_leaf(all_matched, leaf_matched)
        {
            self.close_leaf();
            leaf_is_container = false;
        }
        let mut opened = false;
        let mut interrupt = false;
        let maybe_lazy = matches!(
            self.leaf,
            Some(Leaf {
                kind: LeafKind::Paragraph,
                ..
            })
        );

        loop {
            if leaf_is_container
                && let Some(leaf) = self.leaf
                && matches!(
                    leaf.kind,
                    LeafKind::Fenced { .. } | LeafKind::Indented | LeafKind::Html(_)
                )
            {
                break;
            }
            self.find_first_nonspace();
            let indented = self.indent >= CODE_INDENT && self.indent >= Self::INDENTED;
            let c = self.peek(self.first_nonspace);
            let class = START[c as usize];
            if !indented && class & MAY_START == 0 {
                if MDX && class & MAY_START_ESM != 0 && self.mdx_esm(&mut depth) {
                    return None;
                }
                break;
            }
            let in_paragraph = leaf_is_container
                && matches!(
                    self.leaf,
                    Some(Leaf {
                        kind: LeafKind::Paragraph,
                        ..
                    })
                );
            // Blocks opened after a container that interrupted a paragraph still count as interrupting.
            let interrupting = interrupt || in_paragraph;
            if !indented && c == b'>' {
                self.advance_to(self.first_nonspace + 1);
                if is_space_or_tab(self.peek(self.offset)) {
                    self.advance_offset(1, true);
                }
                let start = self.first_nonspace;
                self.add_container(&mut depth, Kind::Blockquote, start);
                self.open[depth - 1].marker_line_end = self.line_end as u32;
                if self.options.contains(Options::ENABLE_GITHUB_ALERTS)
                    && self.open_alert(&mut depth)
                {
                    return None;
                }
                leaf_is_container = false;
                opened = true;
                interrupt = interrupting;
                continue;
            }
            if !indented
                && c == b'#'
                && let Some(level) = self.atx_start()
            {
                let start = self.first_nonspace;
                self.add_heading(&mut depth, level, start);
                self.set_blank_flags(depth, false);
                return None;
            }
            if !indented
                && (c == b'`' || c == b'~')
                && let Some(len) = self.open_fence(c)
            {
                let start = self.first_nonspace;
                let indent = self.indent;
                self.add_fenced_code(&mut depth, c, len, indent, start);
                self.set_blank_flags(depth, false);
                return None;
            }
            if !indented
                && c == b'$'
                && self.options.contains(Options::ENABLE_MATH_MULTI_DOLLAR)
                && self.open_math(&mut depth)
            {
                self.set_blank_flags(depth, false);
                return None;
            }
            if MDX && matches!(c, b'<' | b'{') {
                if self.mdx_flow(&mut depth, c) {
                    return None;
                }
            } else if !indented
                && c == b'<'
                && let Some(kind) = self.html_start(!in_paragraph)
            {
                // Remark keeps the containers of a lazy line open for a type-7 block.
                if kind == 7
                    && maybe_lazy
                    && !all_matched
                    && !opened
                    && self.line_end < self.src.len()
                {
                    depth = self.open.len();
                }
                let start = self.offset + usize::from(self.partial_tab);
                self.add_leaf(&mut depth, LeafKind::Html(kind), Kind::Html, start);
                leaf_is_container = true;
                opened = true;
                break;
            }
            if !indented
                && in_paragraph
                && (c == b'=' || c == b'-')
                && let Some(level) = self.setext_level(c)
            {
                if self.make_setext(level) {
                    self.set_blank_flags(depth, false);
                    return None;
                }
                leaf_is_container = false;
            }
            if !indented && matches!(c, b'*' | b'-' | b'_') && self.thematic_break() {
                let start = self.first_nonspace;
                self.close_unmatched(depth);
                self.close_leaf();
                self.ensure_can_contain(&mut depth, Kind::ThematicBreak);
                let mut b = Block::new(Kind::ThematicBreak, start);
                b.end = self.line_end as u32;
                self.push_child(depth, b);
                self.set_blank_flags(depth, false);
                return None;
            }
            if !indented
                && (c == b':' || c == b'~')
                && self.options.contains(Options::ENABLE_DEFINITION_LIST)
                && self.open_definition(&mut depth, in_paragraph)
            {
                leaf_is_container = false;
                opened = true;
                interrupt = false;
                continue;
            }
            if (self.indent < 4 || self.indent < Self::INDENTED)
                && let Some((width, marker, start_num)) = self.list_marker(interrupting)
            {
                self.open_list_item(&mut depth, width, marker, start_num);
                leaf_is_container = false;
                opened = true;
                interrupt = interrupting;
                continue;
            }
            if (indented || c == b':')
                && self.options.intersects(BLOCK_DIRECTIVES)
                && self.directive_line(&mut depth, indented, leaf_is_container)
            {
                return None;
            }
            if indented && (opened || !maybe_lazy) && !self.blank {
                // Micromark rejects lazy lines for indented code right after a closed quote or item.
                let one_line = after_empty_item
                    || self.open[depth..].iter().any(|c| {
                        matches!(
                            c.kind,
                            Kind::Blockquote | Kind::ListItem | Kind::DescriptionDetails
                        )
                    });
                let start = self.offset + usize::from(self.partial_tab);
                self.advance_offset(CODE_INDENT, true);
                self.add_leaf(&mut depth, LeafKind::Indented, Kind::Code, start);
                if one_line {
                    self.one_line_code = self.leaf.map(|l| l.record);
                }
                let b = self.leaf_block_mut();
                b.tag = b' ';
                leaf_is_container = true;
                opened = true;
                break;
            }
            if !indented
                && in_paragraph
                && self.options.contains(Options::ENABLE_TABLES)
                && matches!(c, b'|' | b'-' | b':')
                && self.try_table()
            {
                self.set_blank_flags(depth, false);
                return None;
            }
            if !indented
                && c == b'['
                && self.options.contains(Options::ENABLE_FOOTNOTES)
                && let Some(after) = self.footnote_definition_start()
            {
                let start = self.first_nonspace;
                let label = Span::new(start + 2, after - 2);
                let spaces = self.src[after..self.line_end]
                    .iter()
                    .take_while(|&&c| is_space_or_tab(c))
                    .count();
                self.advance_to(after + spaces);
                self.add_container(&mut depth, Kind::FootnoteDefinition, start);
                self.open[depth - 1].marker_line_end = self.line_end as u32;
                let record = self.open.last().unwrap().record as usize;
                self.out.items[record].aux = self.out.infos.len() as u32;
                self.out.infos.push(label);
                self.defs.add_footnote(self.text, label);
                leaf_is_container = false;
                opened = true;
                interrupt = interrupting;
                continue;
            }
            break;
        }
        Some(LineBlocks {
            depth,
            leaf_is_container,
            opened,
        })
    }

    #[inline(always)]
    fn add_line_text(&mut self, blocks: LineBlocks, matched: usize) {
        self.find_first_nonspace();
        let blank = self.blank;

        let LineBlocks {
            mut depth,
            leaf_is_container,
            opened,
        } = blocks;
        if !opened
            && !leaf_is_container
            && depth == matched
            && !blank
            && matches!(
                self.leaf,
                Some(Leaf {
                    kind: LeafKind::Paragraph,
                    ..
                })
            )
        {
            self.add_leaf_line(self.offset);
            return;
        }

        if !leaf_is_container {
            self.close_leaf();
        }
        self.close_unmatched(depth);

        if leaf_is_container && let Some(leaf) = self.leaf {
            self.set_blank_flags(depth, blank);
            match leaf.kind {
                LeafKind::Paragraph | LeafKind::Fenced { .. } | LeafKind::Mdx(_) => {
                    self.add_leaf_line(self.offset);
                }
                LeafKind::Indented => {
                    self.add_leaf_line(self.offset);
                    if self.one_line_code == Some(leaf.record) {
                        self.close_leaf();
                    }
                }
                LeafKind::Html(t) => {
                    self.add_leaf_line(self.offset);
                    if self.html_ends(t) {
                        self.leaf_settled = true;
                        self.close_leaf();
                    }
                }
                LeafKind::Table => self.add_table_row(),
            }
            return;
        }
        self.set_blank_flags(depth, blank);
        if blank {
            if self.options.contains(Options::ENABLE_CONTAINER_DIRECTIVE) {
                self.directive_blank_line(depth);
            }
            return;
        }
        let start = self.first_nonspace;
        self.add_leaf(&mut depth, LeafKind::Paragraph, Kind::Paragraph, start);
        if self.options.contains(Options::ENABLE_TASKLISTS) {
            self.task_marker(depth);
        }
        self.add_leaf_line(self.first_nonspace);
    }

    #[inline(always)]
    fn set_blank_flags(&mut self, depth: usize, blank: bool) {
        let line = self.line_number;
        if let Some(leaf) = self.leaf.as_mut()
            && self.open.len() == depth
        {
            leaf.last_line_blank = blank && !matches!(leaf.kind, LeafKind::Fenced { .. });
            for c in &mut self.open {
                c.last_line_blank = false;
            }
            self.root.last_line_blank = false;
            return;
        }
        let container = if depth == 0 {
            &mut self.root
        } else {
            &mut self.open[depth - 1]
        };
        if blank && container.has_child {
            container.last_child_blank = true;
        }
        container.last_line_blank = blank
            && container.kind != Kind::Blockquote
            && !(matches!(container.kind, Kind::ListItem | Kind::DescriptionDetails)
                && !container.has_child
                && container.start_line == line);
        if depth > 0 {
            for c in &mut self.open[..depth - 1] {
                c.last_line_blank = false;
            }
            self.root.last_line_blank = false;
        }
    }

    fn container_mut(&mut self, depth: usize) -> &mut Open {
        if depth == 0 {
            &mut self.root
        } else {
            &mut self.open[depth - 1]
        }
    }

    fn close_unmatched(&mut self, depth: usize) {
        if self.open.len() <= depth {
            return;
        }
        self.close_leaf();
        let flagged = self.line_pending & EMPTY_ITEM != 0;
        let outermost_empty_item = self.open.get(depth).is_some_and(|c| {
            matches!(c.kind, Kind::ListItem | Kind::DescriptionDetails) && !c.has_child
        });
        while self.open.len() > depth {
            self.close_container();
        }
        // An empty item closed along with an enclosing container leaves nothing for the next line to exit.
        if flagged || outermost_empty_item {
            self.line_pending |= EMPTY_ITEM;
        } else {
            self.line_pending &= !EMPTY_ITEM;
        }
    }

    fn ensure_can_contain(&mut self, depth: &mut usize, kind: Kind) {
        loop {
            let parent = if *depth == 0 {
                None
            } else {
                Some(self.open[*depth - 1].kind)
            };
            let ok = match parent {
                Some(Kind::List) => kind == Kind::ListItem,
                Some(Kind::DescriptionList) => kind == Kind::DescriptionDetails,
                _ => kind != Kind::ListItem,
            };
            if ok {
                return;
            }
            self.close_unmatched(*depth - 1);
            *depth -= 1;
        }
    }

    fn note_child(&mut self, depth: usize) {
        let parent = self.container_mut(depth);
        if parent.has_child && parent.last_child_ends_blank() {
            match parent.kind {
                Kind::ListItem | Kind::List => {
                    let record = parent.record as usize;
                    self.out.items[record].flags |= SPREAD;
                }
                Kind::DescriptionDetails if parent.last_child_blank => {
                    let record = parent.record as usize;
                    self.out.items[record].flags |= SPREAD;
                }
                _ => {}
            }
        }
        let parent = self.container_mut(depth);
        parent.has_child = true;
        parent.last_child_blank = false;
        parent.last_child_inner_blank = false;
    }

    fn push_child(&mut self, depth: usize, block: Block) -> usize {
        self.note_child(depth);
        self.out.items.push(block);
        let index = self.out.items.len() - 1;
        self.container_mut(depth).last_child = index as u32;
        index
    }

    fn add_container(&mut self, depth: &mut usize, kind: Kind, start: usize) {
        self.close_unmatched(*depth);
        self.close_leaf();
        self.ensure_can_contain(depth, kind);
        let record = self.push_child(*depth, Block::new(kind, start));
        self.open.push(Open::new(kind, record, self.line_number));
        *depth = self.open.len();
    }

    fn add_leaf(&mut self, depth: &mut usize, kind: LeafKind, block_kind: Kind, start: usize) {
        self.close_unmatched(*depth);
        self.close_leaf();
        self.ensure_can_contain(depth, block_kind);
        let mut b = Block::new(block_kind, start);
        b.first_line = self.out.lines.len() as u32;
        let record = self.push_child(*depth, b);
        self.leaf = Some(Leaf {
            kind,
            record: record as u32,
            last_line_blank: false,
            last_indented_end: 0,
        });
    }

    #[inline(always)]
    fn leaf_block_mut(&mut self) -> &mut Block {
        let record = self.leaf.as_ref().map_or(0, |l| l.record as usize);
        &mut self.out.items[record]
    }

    fn leaf_end(&mut self, end: usize) {
        self.leaf_block_mut().end = end as u32;
    }

    fn add_leaf_line(&mut self, from: usize) {
        if self.partial_tab && from == self.offset {
            let pad = TAB_STOP - (self.column % TAB_STOP);
            self.out.pads.push((self.out.lines.len() as u32, pad as u8));
        }
        let start = if self.partial_tab && from == self.offset {
            from + 1
        } else {
            from
        };
        let start = start.min(self.line_end);
        self.out.lines.push(Span::new(start, self.line_end));
        let end = self.line_end as u32;
        let b = self.leaf_block_mut();
        b.line_count += 1;
        b.end = end;
        if let Some((item, checked, paragraph)) = self.pending_task
            && self.leaf.is_some_and(|l| l.record == paragraph)
            && self.out.items[paragraph as usize].line_count >= 2
        {
            self.pending_task = None;
            let second =
                self.out.lines[(self.out.items[paragraph as usize].first_line + 1) as usize];
            let b = &mut self.out.items[paragraph as usize];
            b.first_line += 1;
            b.line_count -= 1;
            b.start = skip_spaces(self.src, second.start);
            b.flags |= AFTER_TASK_MARKER;
            self.out.items[item as usize].tag = checked;
        }
    }

    fn close_leaf(&mut self) {
        self.pending_task = None;
        self.one_line_code = None;
        let Some(leaf) = self.leaf.take() else { return };
        let depth = self.open.len();
        let record = leaf.record as usize;
        match leaf.kind {
            LeafKind::Paragraph => self.finish_paragraph(record),
            LeafKind::Mdx(_) if self.out.items[record].kind == Kind::Paragraph => {
                self.finish_paragraph(record);
            }
            LeafKind::Fenced { ch: b'$', .. } => return self.close_math(record),
            LeafKind::Indented => {
                let b = &mut self.out.items[record];
                let last_indented = leaf
                    .last_indented_end
                    .max(self.out.lines[b.first_line as usize].end);
                while b.line_count > 1
                    && self.out.lines[(b.first_line + b.line_count - 1) as usize].end
                        > last_indented
                {
                    b.line_count -= 1;
                }
                // Remark drops one trailing line ending, so an empty last line only contributes the break before it.
                let last = self.out.lines[(b.first_line + b.line_count - 1) as usize];
                if b.line_count > 1 && last.start == last.end {
                    b.line_count -= 1;
                }
                b.end = last_indented;
            }
            LeafKind::Fenced { .. } if !std::mem::take(&mut self.leaf_settled) => {
                let after_prefixes = &self.src[self.after_prefixes..self.line_end];
                let indent: usize = after_prefixes
                    .iter()
                    .take_while(|&&c| is_space_or_tab(c))
                    .map(|&c| if c == b'\t' { 4 } else { 1 })
                    .sum();
                let rest = &self.src
                    [skip_spaces(self.src, self.after_prefixes as u32) as usize..self.line_end];
                let b = &mut self.out.items[record];
                if indent < 4 && (rest.first() == Some(&b'>') || starts_list_item(rest)) {
                    b.end = self.line_start as u32;
                } else if b.line_count > 0 {
                    let last = b.first_line + b.line_count - 1;
                    let line = self.out.lines[last as usize];
                    let padded = self
                        .out
                        .pads
                        .binary_search_by_key(&last, |&(l, _)| l)
                        .is_ok();
                    if line.start == line.end && !padded {
                        b.line_count -= 1;
                    }
                }
            }
            LeafKind::Html(t) if t <= 5 && !std::mem::take(&mut self.leaf_settled) => {
                self.finish_unclosed_html(record);
            }
            LeafKind::Table => {
                self.out.items.push(Block::new(Kind::Close, 0));
            }
            _ => {}
        }
        let parent = self.container_mut(depth);
        parent.last_child_blank = leaf.last_line_blank;
        parent.last_child_inner_blank = false;
    }

    fn close_container(&mut self) {
        let Some(c) = self.open.pop() else { return };
        if matches!(c.kind, Kind::ListItem | Kind::DescriptionDetails) && !c.has_child {
            self.line_pending |= EMPTY_ITEM;
        }
        let record = c.record as usize;
        let start = self.out.items[record].start;
        let child_end = match c.last_child {
            u32::MAX => start,
            child => self.out.items[child as usize].end,
        };
        let mut end = child_end.max(start).max(c.marker_line_end);
        if c.kind == Kind::ContainerDirective {
            end = end.max(self.unclosed_directive_end());
        }
        self.out.items[record].end = end;
        self.out.items.push(Block::new(Kind::Close, 0));
        if c.kind == Kind::DescriptionList {
            self.note_closed_description_list(c.record);
        }
        let depth = self.open.len();
        let ends_blank = c.ends_with_blank();
        let inner = c.last_child_ends_blank();
        let parent = self.container_mut(depth);
        parent.last_child_blank = c.last_line_blank;
        parent.last_child_inner_blank = matches!(
            c.kind,
            Kind::List | Kind::ListItem | Kind::DescriptionList | Kind::DescriptionDetails
        ) && inner;
        let _ = ends_blank;
    }

    fn finish_paragraph(&mut self, record: usize) {
        let p = self.out.items[record];
        if p.flags & (AFTER_TASK_MARKER | ALERT_BODY) != 0
            && (p.flags & AFTER_TASK_MARKER != 0 || self.settle_alert_body(record))
        {
            return;
        }
        let lines = &self.out.lines[p.first_line as usize..(p.first_line + p.line_count) as usize];
        let found_from = self.out.definitions.len();
        let consumed = take_definitions(self.text, lines, self.defs, &mut self.out.definitions);
        if consumed == 0 {
            return;
        }
        let depth = self.open.len();
        self.out.items.truncate(record);
        for i in found_from..self.out.definitions.len() {
            let d = &self.out.definitions[i];
            let mut def = Block::new(Kind::Definition, d.start as usize);
            def.end = d.end;
            def.aux = i as u32;
            self.out.items.push(def);
        }
        if consumed < p.line_count as usize {
            let mut rest = p;
            rest.first_line += consumed as u32;
            rest.line_count -= consumed as u32;
            rest.start = skip_spaces(self.src, self.out.lines[rest.first_line as usize].start);
            self.out.items.push(rest);
        }
        let last = self.out.items.len() as u32 - 1;
        self.container_mut(depth).last_child = last;
    }

    /// Remark's value for an HTML block of types 1-5 that its end condition never closed.
    fn finish_unclosed_html(&mut self, record: usize) {
        let in_container = !self.open.is_empty();
        let in_quote = self.open.iter().any(|c| c.kind == Kind::Blockquote);
        let b = self.out.items[record];
        let mut count = b.line_count;
        if in_container {
            while count > 1 {
                let line = self.out.lines[(b.first_line + count - 1) as usize];
                if !self.src[line.start as usize..line.end as usize]
                    .iter()
                    .all(|&c| is_space_or_tab(c))
                {
                    break;
                }
                count -= 1;
            }
        }
        let after_blanks = count < b.line_count;
        let keep_eol = if after_blanks || self.at_eof {
            !in_quote
        } else {
            let rest = &self.src
                [skip_spaces(self.src, self.after_prefixes as u32) as usize..self.line_end];
            rest.first() == Some(&b'>') || starts_list_item(rest)
        };
        let last = self.out.lines[(b.first_line + count - 1) as usize];
        let eol = match self.src.get(last.end as usize) {
            Some(b'\r') if self.src.get(last.end as usize + 1) == Some(&b'\n') => 2,
            Some(b'\n' | b'\r') => 1,
            _ => 0,
        };
        let b = &mut self.out.items[record];
        b.line_count = count;
        b.end = last.end;
        if keep_eol {
            b.end += eol;
            b.flags |= KEEPS_FINAL_EOL;
        }
    }

    fn trimmed_line_end(&self) -> usize {
        let mut end = self.line_end;
        while end > self.first_nonspace && is_space_or_tab(self.src[end - 1]) {
            end -= 1;
        }
        end
    }

    fn atx_start(&self) -> Option<u8> {
        let mut i = self.first_nonspace;
        while i < self.line_end && self.src[i] == b'#' {
            i += 1;
        }
        let level = i - self.first_nonspace;
        if level == 0 || level > 6 || !(i >= self.line_end || is_space_or_tab(self.src[i])) {
            return None;
        }
        Some(level as u8)
    }

    #[inline(never)]
    fn add_heading(&mut self, depth: &mut usize, level: u8, start: usize) {
        let bytes = self.src;
        let mut i = start + level as usize;
        while i < self.line_end && is_space_or_tab(bytes[i]) {
            i += 1;
        }
        let mut end = self.trimmed_line_end().max(i);
        let block = if self
            .options
            .intersects(Options::ENABLE_HEADING_ATTRIBUTES | Options::ENABLE_ATTRIBUTES)
        {
            self.heading_block(i, end)
        } else {
            None
        };
        let tail = block.and_then(|block| block.tail.map(|tail| (tail, end)));
        if let Some(block) = block {
            end = block.open;
            while end > i && is_space_or_tab(bytes[end - 1]) {
                end -= 1;
            }
        }
        let mut closing = end;
        while tail.is_none() && closing > i && bytes[closing - 1] == b'#' {
            closing -= 1;
        }
        if tail.is_none() && (closing == i || is_space_or_tab(bytes[closing - 1])) {
            end = closing;
            while end > i && is_space_or_tab(bytes[end - 1]) {
                end -= 1;
            }
        }
        self.close_unmatched(*depth);
        self.close_leaf();
        self.ensure_can_contain(depth, Kind::Heading);
        let mut b = Block::new(Kind::Heading, start);
        b.tag = level;
        b.end = self.line_end as u32;
        b.first_line = self.out.lines.len() as u32;
        if end > i {
            b.line_count = 1;
            self.out.lines.push(Span::new(i, end));
        }
        if let Some((tail, tail_end)) = tail {
            if b.line_count == 0 {
                b.flags |= KEEP_FIRST_INDENT;
            }
            b.line_count += 1;
            self.out.lines.push(Span::new(tail, tail_end));
        }
        let record = self.push_child(*depth, b);
        if let Some(block) = block {
            self.record_attributes(record, Span::new(block.open + 1, block.close));
        }
    }

    fn open_fence(&self, ch: u8) -> Option<u32> {
        let mut i = self.first_nonspace;
        while i < self.line_end && self.src[i] == ch {
            i += 1;
        }
        let len = i - self.first_nonspace;
        if len < 3 {
            return None;
        }
        if ch == b'`' && memchr::memchr(b'`', &self.src[i..self.line_end]).is_some() {
            return None;
        }
        Some(len as u32)
    }

    fn closing_fence(&self, ch: u8, len: u32) -> bool {
        let mut i = self.first_nonspace;
        while i < self.line_end && self.src[i] == ch {
            i += 1;
        }
        if ((i - self.first_nonspace) as u32) < len {
            return false;
        }
        self.src[i..self.line_end]
            .iter()
            .all(|&c| is_space_or_tab(c))
    }

    #[inline(always)]
    fn add_fenced_code(&mut self, depth: &mut usize, ch: u8, len: u32, indent: u32, start: usize) {
        let info_start = {
            let mut i = start + len as usize;
            while i < self.line_end && is_space_or_tab(self.src[i]) {
                i += 1;
            }
            i
        };
        let mut info_end = self.line_end.max(info_start);
        let attributes = if self.options.contains(Options::ENABLE_ATTRIBUTES) {
            self.fence_attributes(info_start, info_end)
        } else {
            None
        };
        if let Some((before, _)) = attributes {
            info_end = before;
        }
        self.add_leaf(
            depth,
            LeafKind::Fenced { ch, len, indent },
            Kind::Code,
            start,
        );
        let info = self.out.infos.len() as u32;
        self.out.infos.push(Span::new(info_start, info_end));
        let end = self.line_end as u32;
        let b = self.leaf_block_mut();
        b.tag = ch;
        b.flags = FENCED;
        b.aux = info;
        b.end = end;
        if let Some((_, inner)) = attributes {
            let record = self.leaf.map_or(0, |l| l.record as usize);
            self.record_attributes(record, inner);
        }
    }

    fn setext_level(&self, c: u8) -> Option<u8> {
        let mut i = self.first_nonspace;
        while i < self.line_end && self.src[i] == c {
            i += 1;
        }
        if !self.src[i..self.line_end]
            .iter()
            .all(|&b| is_space_or_tab(b))
        {
            return None;
        }
        Some(if c == b'=' { 1 } else { 2 })
    }

    fn make_setext(&mut self, level: u8) -> bool {
        let Some(leaf) = self.leaf else { return false };
        let record = leaf.record as usize;
        if self.out.items[record].line_count == 0 {
            return false;
        }
        let before = self.out.items.len();
        let paragraph_start = self.out.items[record].start;
        let definitions_before = self.out.definitions.len();
        self.finish_paragraph(record);
        let still_paragraph = self
            .out
            .items
            .last()
            .is_some_and(|b| b.kind == Kind::Paragraph)
            && self.out.items.len() >= before.min(record + 1);
        if !still_paragraph
            || self.out.items.len() < before
                && self.out.items.last().map(|b| b.kind) != Some(Kind::Paragraph)
        {
            self.leaf = None;
            return false;
        }
        let last = self.out.items.len() - 1;
        if self
            .options
            .intersects(Options::ENABLE_HEADING_ATTRIBUTES | Options::ENABLE_ATTRIBUTES)
        {
            self.setext_attributes(last);
        }
        let end = self.line_end as u32;
        let took_definitions = self.out.definitions.len() > definitions_before;
        let b = &mut self.out.items[last];
        b.kind = Kind::Heading;
        b.tag = level;
        b.end = end;
        if took_definitions {
            b.start = paragraph_start;
        }
        self.leaf = None;
        let depth = self.open.len();
        let parent = self.container_mut(depth);
        parent.last_child_blank = false;
        parent.last_child_inner_blank = false;
        true
    }

    fn thematic_break(&mut self) -> bool {
        let start = self.first_nonspace;
        let c = self.src[start];
        // Markers nested on one line would each rescan it, and the byte that failed the first scan fails the rest.
        if self.no_thematic_break.contains(&start) {
            return false;
        }
        let mut count = 0;
        for (i, &b) in self.src[start..self.line_end].iter().enumerate() {
            if b == c {
                count += 1;
            } else if !is_space_or_tab(b) {
                self.no_thematic_break = start..start + i;
                return false;
            }
        }
        if count < 3 {
            self.no_thematic_break = start..self.line_end;
        }
        count >= 3
    }

    fn list_marker(&self, interrupts_paragraph: bool) -> Option<(usize, u8, u32)> {
        let start = self.first_nonspace;
        let mut pos = start;
        let c = self.peek(pos);
        let (marker, num) = if matches!(c, b'*' | b'-' | b'+') {
            pos += 1;
            (c, 0)
        } else if c.is_ascii_digit() {
            let mut num: u32 = 0;
            let mut digits = 0;
            while digits < 9 && self.peek(pos).is_ascii_digit() {
                num = num * 10 + u32::from(self.peek(pos) - b'0');
                pos += 1;
                digits += 1;
            }
            if interrupts_paragraph && (num != 1 || digits != 1) {
                return None;
            }
            let d = self.peek(pos);
            if d != b'.' && d != b')' {
                return None;
            }
            pos += 1;
            (d, num)
        } else {
            return None;
        };
        let next = self.peek(pos);
        if !(is_space_or_tab(next) || next == b'\n') {
            return None;
        }
        if interrupts_paragraph {
            let mut i = pos;
            while is_space_or_tab(self.peek(i)) {
                i += 1;
            }
            if i >= self.line_end {
                return None;
            }
        }
        Some((pos - start, marker, num))
    }

    fn open_list_item(&mut self, depth: &mut usize, width: usize, marker: u8, start_num: u32) {
        let marker_offset = self.indent;
        let item_start = self.first_nonspace;
        self.advance_to(self.first_nonspace + width);
        let save_offset = self.offset;
        let save_column = self.column;
        let save_partial = self.partial_tab;
        while self.column - save_column <= 5 && is_space_or_tab(self.peek(self.offset)) {
            self.advance_offset(1, true);
        }
        let mut i = self.column - save_column;
        let wide = MDX && i > 4;
        if wide {
            while is_space_or_tab(self.peek(self.offset)) {
                self.advance_offset(1, true);
            }
            i = self.column - save_column;
        }
        let padding = if (!wide && !(1..5).contains(&i)) || self.offset >= self.line_end {
            self.offset = save_offset;
            self.column = save_column;
            self.partial_tab = save_partial;
            if i > 0 {
                self.advance_offset(1, true);
            }
            width as u32 + 1
        } else {
            width as u32 + i
        };
        let ordered = !matches!(marker, b'*' | b'-' | b'+');
        let continues = *depth > 0 && {
            let c = self.open[*depth - 1];
            c.kind == Kind::List && c.marker == marker
        };
        if !continues {
            self.add_container(depth, Kind::List, item_start);
            let list = self.open.last_mut().unwrap();
            list.marker = marker;
            let record = list.record as usize;
            let b = &mut self.out.items[record];
            b.aux = start_num;
            if ordered {
                b.flags |= ORDERED;
            }
        }
        self.add_container(depth, Kind::ListItem, item_start);
        let line_end = self.line_end as u32;
        let item = self.open.last_mut().unwrap();
        item.content_indent = marker_offset + padding;
        item.marker_line_end = line_end;
        let record = item.record as usize;
        self.out.items[record].tag = UNCHECKED;
    }

    fn task_marker(&mut self, depth: usize) {
        if depth == 0 {
            return;
        }
        let item = self.open[depth - 1];
        if item.kind != Kind::ListItem
            || item.start_line != self.line_number
            || self.out.items.len() != item.record as usize + 2
        {
            return;
        }
        let s = self.first_nonspace;
        if s + 2 >= self.line_end || self.src[s] != b'[' || self.src[s + 2] != b']' {
            return;
        }
        let checked = match self.src[s + 1] {
            b' ' => 0,
            b'x' | b'X' => 1,
            _ => return,
        };
        if s + 3 < self.line_end && !is_space_or_tab(self.src[s + 3]) {
            return;
        }
        let paragraph = self.leaf.map_or(0, |l| l.record);
        if self.src[(s + 3).min(self.line_end)..self.line_end]
            .iter()
            .all(|&b| is_space_or_tab(b))
        {
            self.pending_task = Some((item.record, checked, paragraph));
            return;
        }
        self.out.items[item.record as usize].tag = checked;
        self.first_nonspace = s + 4;
        let start = s as u32 + 4;
        let b = self.leaf_block_mut();
        b.start = start;
        b.flags |= KEEP_FIRST_INDENT | AFTER_TASK_MARKER;
    }

    fn footnote_definition_start(&self) -> Option<usize> {
        let s = self.first_nonspace;
        if self.peek(s + 1) != b'^' {
            return None;
        }
        let mut i = s + 2;
        while i < self.line_end && self.src[i] != b']' {
            if self.src[i] == b'\\' && matches!(self.src.get(i + 1), Some(b'[' | b'\\' | b']')) {
                i += 2;
                continue;
            }
            if self.src[i] == b'[' || self.src[i].is_ascii_whitespace() {
                return None;
            }
            i += 1;
        }
        if i >= self.line_end || i == s + 2 || self.peek(i + 1) != b':' {
            return None;
        }
        if self.src[s + 2..i].iter().all(u8::is_ascii_whitespace) {
            return None;
        }
        let mut after = i + 2;
        while after < self.line_end && is_space_or_tab(self.src[after]) {
            after += 1;
        }
        Some(after.min(i + 2).max(i + 2))
    }

    fn html_start(&self, allow_type7: bool) -> Option<u8> {
        let rest = &self.src[self.first_nonspace..self.line_end];
        html_block_start(rest, allow_type7)
    }

    #[inline(always)]
    fn html_ends(&self, t: u8) -> bool {
        let content = self
            .out
            .lines
            .last()
            .map_or(self.line_start, |l| l.start as usize);
        let line = &self.src[content.min(self.line_end)..self.line_end];
        match t {
            1 => {
                contains_ci(line, b"</script>")
                    || contains_ci(line, b"</pre>")
                    || contains_ci(line, b"</style>")
                    || contains_ci(line, b"</textarea>")
            }
            2 => memchr::memmem::find(line, b"-->").is_some(),
            3 => memchr::memmem::find(line, b"?>").is_some(),
            4 => memchr::memchr(b'>', line).is_some(),
            5 => memchr::memmem::find(line, b"]]>").is_some(),
            _ => false,
        }
    }

    fn try_table(&mut self) -> bool {
        let Some(leaf) = self.leaf else { return false };
        let record = leaf.record as usize;
        let p = self.out.items[record];
        if p.line_count == 0 {
            return false;
        }
        let Some(aligns) = parse_delimiter_row(&self.src[self.first_nonspace..self.line_end])
        else {
            return false;
        };
        let mut header_line = self.out.lines[(p.first_line + p.line_count - 1) as usize];
        let content_start = header_line.start as usize;
        header_line.start = skip_spaces(self.src, header_line.start);
        // Like indented code, a header row four columns in can't start a table.
        if indent_columns(self.src, content_start, header_line.start as usize) >= CODE_INDENT {
            return false;
        }
        // A lone pipe has no cells; only body rows pad it to one empty cell.
        if self.src[header_line.start as usize..header_line.end as usize].trim_ascii_end() == b"|" {
            return false;
        }
        self.table_cells.clear();
        split_row(
            self.src,
            header_line.start as usize,
            header_line.end as usize,
            &mut self.table_cells,
        );
        if self.table_cells.len() != aligns.len() {
            return false;
        }
        let header_cells = std::mem::take(&mut self.table_cells);
        if p.line_count > 1 {
            let b = &mut self.out.items[record];
            b.line_count -= 1;
            b.end = self.out.lines[(b.first_line + b.line_count - 1) as usize].end;
            self.close_leaf();
        } else {
            self.out.items.truncate(record);
            self.out.lines.truncate(p.first_line as usize);
            self.leaf = None;
        }
        let depth = self.open.len();
        let mut table = Block::new(Kind::Table, header_line.start as usize);
        table.aux = self.out.aligns.len() as u32;
        table.line_count = aligns.len() as u32;
        table.end = self.line_end as u32;
        self.out.aligns.extend_from_slice(&aligns);
        let record = self.push_child(depth, table);
        self.leaf = Some(Leaf {
            kind: LeafKind::Table,
            record: record as u32,
            last_line_blank: false,
            last_indented_end: 0,
        });
        self.push_row(
            header_line.start as usize,
            header_line.end as usize,
            &header_cells,
        );
        self.table_cells = header_cells;
        true
    }

    #[inline(always)]
    fn add_table_row(&mut self) {
        let start = self.first_nonspace;
        let end = self.line_end;
        let mut cells = std::mem::take(&mut self.table_cells);
        cells.clear();
        split_row(self.src, start, end, &mut cells);
        self.push_row(start, end, &cells);
        self.table_cells = cells;
        self.leaf_end(end);
    }

    fn push_row(&mut self, start: usize, end: usize, cells: &[Cell]) {
        let mut row = Block::new(Kind::TableRow, start);
        row.end = end as u32;
        self.out.items.push(row);
        for cell in cells {
            let mut b = Block::new(Kind::TableCell, cell.extent.start as usize);
            b.end = cell.extent.end;
            b.first_line = self.out.lines.len() as u32;
            if cell.content.end > cell.content.start {
                b.line_count = 1;
                self.out.lines.push(cell.content);
            }
            self.out.items.push(b);
        }
        self.out.items.push(Block::new(Kind::Close, 0));
    }
}

fn contains_ci(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len())
        .any(|w| w.eq_ignore_ascii_case(needle))
}

#[inline(always)]
fn parse_delimiter_row(row: &[u8]) -> Option<Vec<u8>> {
    let mut aligns = Vec::new();
    let mut i = 0;
    let n = {
        let mut n = row.len();
        while n > 0 && is_space_or_tab(row[n - 1]) {
            n -= 1;
        }
        n
    };
    let row = &row[..n];
    let mut leading_pipe = false;
    if row.first() == Some(&b'|') {
        leading_pipe = true;
        i = 1;
    }
    let mut saw_pipe = leading_pipe;
    loop {
        while i < row.len() && is_space_or_tab(row[i]) {
            i += 1;
        }
        if i >= row.len() {
            break;
        }
        let left = row[i] == b':';
        if left {
            i += 1;
        }
        let dashes = i;
        while i < row.len() && row[i] == b'-' {
            i += 1;
        }
        if i == dashes {
            return None;
        }
        let right = i < row.len() && row[i] == b':';
        if right {
            i += 1;
        }
        while i < row.len() && is_space_or_tab(row[i]) {
            i += 1;
        }
        aligns.push(match (left, right) {
            (true, true) => 3,
            (true, false) => 1,
            (false, true) => 2,
            (false, false) => 0,
        });
        if i >= row.len() {
            break;
        }
        if row[i] != b'|' {
            return None;
        }
        saw_pipe = true;
        i += 1;
    }
    if aligns.is_empty() || (!saw_pipe && aligns == [0]) {
        return None;
    }
    Some(aligns)
}

#[derive(Clone, Copy)]
struct Cell {
    content: Span,
    extent: Span,
}

/// Columns of the whitespace from `from` to `to`, with tab stops counted from the start of the line.
fn indent_columns(src: &[u8], from: usize, to: usize) -> u32 {
    let line_start = memchr::memrchr2(b'\n', b'\r', &src[..from]).map_or(0, |i| i + 1);
    let column = |end: usize| {
        src[line_start..end].iter().fold(0, |col, &b| {
            if b == b'\t' {
                col + 4 - col % 4
            } else {
                col + 1
            }
        })
    };
    column(to) - column(from)
}

fn split_row(src: &[u8], start: usize, row_end: usize, out: &mut Vec<Cell>) {
    let mut end = row_end;
    while end > start && is_space_or_tab(src[end - 1]) {
        end -= 1;
    }
    let mut i = start;
    let mut extent_start = start;
    if i < end && src[i] == b'|' {
        i += 1;
    }
    let mut cell_start = i;
    while i < end {
        match src[i] {
            b'\\' if i + 1 < end => {
                i += 2;
                continue;
            }
            b'|' => {
                let extent_end = if i + 1 == end { row_end } else { i };
                push_cell(src, cell_start, i, extent_start, extent_end, out);
                extent_start = i;
                cell_start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    if cell_start < end || out.is_empty() {
        push_cell(src, cell_start.min(end), end, extent_start, row_end, out);
    }
}

fn push_cell(
    src: &[u8],
    mut start: usize,
    mut end: usize,
    extent_start: usize,
    extent_end: usize,
    out: &mut Vec<Cell>,
) {
    while start < end && is_space_or_tab(src[start]) {
        start += 1;
    }
    while end > start && is_space_or_tab(src[end - 1]) {
        end -= 1;
    }
    out.push(Cell {
        content: Span::new(start, end),
        extent: Span::new(extent_start, extent_end),
    });
}

const BLOCK_TAGS: &[&[u8]] = &[
    b"address",
    b"article",
    b"aside",
    b"base",
    b"basefont",
    b"blockquote",
    b"body",
    b"caption",
    b"center",
    b"col",
    b"colgroup",
    b"dd",
    b"details",
    b"dialog",
    b"dir",
    b"div",
    b"dl",
    b"dt",
    b"fieldset",
    b"figcaption",
    b"figure",
    b"footer",
    b"form",
    b"frame",
    b"frameset",
    b"h1",
    b"h2",
    b"h3",
    b"h4",
    b"h5",
    b"h6",
    b"head",
    b"header",
    b"hr",
    b"html",
    b"iframe",
    b"legend",
    b"li",
    b"link",
    b"main",
    b"menu",
    b"menuitem",
    b"nav",
    b"noframes",
    b"ol",
    b"optgroup",
    b"option",
    b"p",
    b"param",
    b"search",
    b"section",
    b"summary",
    b"table",
    b"tbody",
    b"td",
    b"tfoot",
    b"th",
    b"thead",
    b"title",
    b"tr",
    b"track",
    b"ul",
];

#[inline(always)]
fn html_block_start(s: &[u8], allow_type7: bool) -> Option<u8> {
    if s.len() < 2 || s[0] != b'<' {
        return None;
    }
    let lower_starts =
        |prefix: &[u8]| s.len() >= prefix.len() && s[..prefix.len()].eq_ignore_ascii_case(prefix);
    for tag in [&b"<script"[..], b"<pre", b"<style", b"<textarea"] {
        if lower_starts(tag) {
            let next = s.get(tag.len()).copied();
            if matches!(next, None | Some(b' ' | b'\t' | b'>')) {
                return Some(1);
            }
        }
    }
    if s.starts_with(b"<!--") {
        return Some(2);
    }
    if s.starts_with(b"<?") {
        return Some(3);
    }
    if s.len() >= 3 && s[1] == b'!' && s[2].is_ascii_alphabetic() {
        return Some(4);
    }
    if s.starts_with(b"<![CDATA[") {
        return Some(5);
    }
    let (closing, name_start) = if s[1] == b'/' { (true, 2) } else { (false, 1) };
    let mut i = name_start;
    while i < s.len() && s[i].is_ascii_alphanumeric() {
        i += 1;
    }
    let name = &s[name_start..i];
    if !name.is_empty() && BLOCK_TAGS.iter().any(|t| t.eq_ignore_ascii_case(name)) {
        let next = s.get(i).copied();
        if matches!(next, None | Some(b' ' | b'\t' | b'>'))
            || (next == Some(b'/') && s.get(i + 1) == Some(&b'>'))
        {
            return Some(6);
        }
    }
    let _ = closing;
    if allow_type7 && is_complete_tag_line(s) {
        return Some(7);
    }
    None
}

fn unquoted_value_len(s: &[u8]) -> usize {
    s.iter()
        .take_while(|&&c| {
            !c.is_ascii_whitespace()
                && !matches!(c, b'"' | b'\'' | b'=' | b'<' | b'>' | b'`' | b'/')
        })
        .count()
}

fn is_complete_tag_line(s: &[u8]) -> bool {
    let Some(end) = scan_tag(s) else { return false };
    s[end..].iter().all(|&b| is_space_or_tab(b))
}

fn scan_tag(s: &[u8]) -> Option<usize> {
    if s.first() != Some(&b'<') {
        return None;
    }
    let mut i = 1;
    if s.get(1) == Some(&b'/') {
        i = 2;
        let name_start = i;
        if !s.get(i).is_some_and(u8::is_ascii_alphabetic) {
            return None;
        }
        while i < s.len() && (s[i].is_ascii_alphanumeric() || s[i] == b'-') {
            i += 1;
        }
        if i == name_start {
            return None;
        }
        while i < s.len() && s[i].is_ascii_whitespace() {
            i += 1;
        }
        return (s.get(i) == Some(&b'>')).then_some(i + 1);
    }
    if !s.get(i).is_some_and(u8::is_ascii_alphabetic) {
        return None;
    }
    while i < s.len() && (s[i].is_ascii_alphanumeric() || s[i] == b'-') {
        i += 1;
    }
    loop {
        let ws_start = i;
        while i < s.len() && s[i].is_ascii_whitespace() {
            i += 1;
        }
        match s.get(i) {
            Some(b'>') => return Some(i + 1),
            Some(b'/') => return (s.get(i + 1) == Some(&b'>')).then_some(i + 2),
            Some(c) if (c.is_ascii_alphabetic() || *c == b'_' || *c == b':') && i > ws_start => {
                while i < s.len()
                    && (s[i].is_ascii_alphanumeric() || matches!(s[i], b'_' | b'.' | b':' | b'-'))
                {
                    i += 1;
                }
                let before_eq = i;
                while i < s.len() && s[i].is_ascii_whitespace() {
                    i += 1;
                }
                if s.get(i) == Some(&b'=') {
                    i += 1;
                    while i < s.len() && s[i].is_ascii_whitespace() {
                        i += 1;
                    }
                    match s.get(i) {
                        Some(&q @ (b'"' | b'\'')) => {
                            let close = memchr::memchr(q, &s[i + 1..])?;
                            i += close + 2;
                        }
                        Some(_) => {
                            let st = i;
                            i += unquoted_value_len(&s[i..]);
                            if i == st {
                                return None;
                            }
                            // Micromark reads `k=a=b` and `k=a="b"` as one attribute.
                            while s.get(i) == Some(&b'=') {
                                match s.get(i + 1) {
                                    Some(&q @ (b'"' | b'\'')) => {
                                        let close = memchr::memchr(q, &s[i + 2..])?;
                                        i += close + 3;
                                    }
                                    Some(&c) if !matches!(c, b' ' | b'=' | b'>' | b'<' | b'`') => {
                                        i += 1 + unquoted_value_len(&s[i + 1..]);
                                    }
                                    _ => break,
                                }
                            }
                        }
                        None => return None,
                    }
                } else {
                    i = before_eq;
                }
            }
            _ => return None,
        }
    }
}
