//! Single-pass Markdown parser that writes Sätteri's MDAST arena directly.
#![forbid(unsafe_code)]
#![warn(clippy::pedantic)]
#![allow(
    clippy::cast_possible_truncation,
    reason = "offsets are u32 like the arena's, and parse_document rejects sources over 4 GiB"
)]
#![allow(
    clippy::inline_always,
    reason = "each one is measured: LLVM outlines these hot helpers otherwise"
)]

mod attributes;
mod block;
mod defs;
mod directive;
mod emit;
mod inline;
#[cfg(feature = "mdx")]
mod mdx;
mod options;
mod simd;

use std::borrow::Cow;
use std::cell::RefCell;
use std::fmt;

use satteri_arena::{Arena, Document, LineIndex, Mdast};

#[cfg(feature = "mdx")]
pub use options::MDX_OPTIONS;
pub use options::{DEFAULT_OPTIONS, Options};

/// One line of leaf content in the source, without its line ending; the ending, if any, starts at `end`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Span {
    pub start: u32,
    pub end: u32,
}

impl Span {
    pub(crate) fn new(start: usize, end: usize) -> Self {
        Self {
            start: start as u32,
            end: end as u32,
        }
    }

    pub(crate) fn is_empty(self) -> bool {
        self.start == self.end
    }
}

/// An MDX syntax error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MdxError {
    /// Byte offset into [`strip_leading_bom`]`(source)`.
    pub offset: usize,
    pub message: String,
}

impl fmt::Display for MdxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} at byte {}", self.message, self.offset)
    }
}

impl std::error::Error for MdxError {}

/// Whether [`parse_document`] fills in line and column positions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Positions {
    Track,
    /// Leaves them at zero, for output that never reads them.
    Skip,
}

/// Parse `source` into an owned MDAST arena with positions, and its MDX errors sorted by offset.
///
/// Offsets are relative to [`strip_leading_bom`]`(source)`.
///
/// # Panics
///
/// If `source` is longer than 4 GiB, as offsets are stored in 32 bits.
#[must_use]
pub fn parse(source: &str, options: Options) -> (Arena<Mdast>, Vec<MdxError>) {
    let (document, errors) = parse_document(source, options, Positions::Track, None);
    (document.into_owned(), errors)
}

/// Like [`parse`], but text borrows from `source`, line and column are only filled with [`Positions::Track`],
/// and `storage` from [`Document::into_reusable`] lends its allocations.
///
/// U+0000 is read as U+FFFD, as CommonMark requires. A source containing it is copied, so the document owns its
/// text and node byte offsets refer to [`Document::source`]; MDX error offsets still refer to `source`.
///
/// # Panics
///
/// If `source` is longer than 4 GiB, as offsets are stored in 32 bits.
#[must_use]
pub fn parse_document(
    source: &str,
    options: Options,
    positions: Positions,
    storage: Option<Arena<Mdast>>,
) -> (Document<'_, Mdast>, Vec<MdxError>) {
    let source = strip_leading_bom(source);
    assert!(
        u32::try_from(source.len()).is_ok(),
        "sources over 4 GiB are not supported"
    );
    if memchr::memchr(0, source.as_bytes()).is_some() {
        return parse_replacing_nul(source, options, positions, storage);
    }
    parse_stripped(source, options, positions, storage)
}

#[cold]
fn parse_replacing_nul(
    source: &str,
    options: Options,
    positions: Positions,
    storage: Option<Arena<Mdast>>,
) -> (Arena<Mdast>, Vec<MdxError>) {
    let replaced = source.replace('\0', "\u{FFFD}");
    let (document, mut errors) = parse_stripped(&replaced, options, positions, storage);
    for error in &mut errors {
        error.offset = offset_before_replacing_nul(source, error.offset);
    }
    (document.into_owned(), errors)
}

/// Maps a byte offset in `source` with each U+0000 widened to the 3-byte U+FFFD back to `source`.
fn offset_before_replacing_nul(source: &str, offset: usize) -> usize {
    let mut widened = 0;
    for nul in memchr::memchr_iter(0, source.as_bytes()) {
        if offset <= nul + widened {
            break;
        }
        if offset < nul + widened + 3 {
            return nul;
        }
        widened += 2;
    }
    offset - widened
}

fn parse_stripped(
    source: &str,
    options: Options,
    positions: Positions,
    storage: Option<Arena<Mdast>>,
) -> (Document<'_, Mdast>, Vec<MdxError>) {
    let mut options = options;
    #[cfg(not(feature = "mdx"))]
    options.remove(Options::ENABLE_MDX);
    if options.contains(Options::ENABLE_GFM) {
        options |=
            Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    }
    if options.contains(Options::ENABLE_MATH) {
        options |= Options::ENABLE_MATH_SINGLE_DOLLAR | Options::ENABLE_MATH_MULTI_DOLLAR;
    }
    if options.contains(Options::ENABLE_DIRECTIVE) {
        options |= Options::ENABLE_CONTAINER_DIRECTIVE
            | Options::ENABLE_LEAF_DIRECTIVE
            | Options::ENABLE_TEXT_DIRECTIVE;
    }
    let mut scratch = SCRATCH.with(|s| s.borrow_mut().take()).unwrap_or_default();
    scratch.definitions.clear(source.len());
    let blocks = block::parse_blocks(
        source,
        options,
        &mut scratch.definitions,
        std::mem::take(&mut scratch.blocks),
    );
    let mut document = emit::emit(
        source,
        options,
        &blocks,
        &scratch.definitions,
        &mut scratch.inlines,
        storage,
    );
    #[cfg(feature = "mdx")]
    let errors = if options.contains(Options::ENABLE_MDX) {
        mdx::finish_document(
            &mut document,
            options,
            &mut scratch.inlines.mdx,
            &blocks.mdx_errors,
        )
    } else {
        Vec::new()
    };
    #[cfg(not(feature = "mdx"))]
    let errors = Vec::new();
    scratch.blocks = blocks;
    SCRATCH.with(|s| *s.borrow_mut() = Some(scratch));
    document.parse_options = options.bits();
    if positions == Positions::Track {
        fill_line_columns(source, &mut document);
    }
    let errors = errors
        .into_iter()
        .map(|(offset, message)| MdxError { offset, message })
        .collect();
    (document, errors)
}

/// The source positions count from: a leading BOM is dropped before parsing.
#[must_use]
pub fn strip_leading_bom(source: &str) -> &str {
    source.strip_prefix('\u{feff}').unwrap_or(source)
}

/// Decode HTML character references (`&gt;`, `&#x3C;`, …) in `s`, leaving unrecognized `&` runs as they are.
#[must_use]
pub fn decode_html_entities(s: &str) -> Cow<'_, str> {
    inline::scan::decode_entities(s)
}

#[derive(Default)]
struct Scratch {
    blocks: block::Blocks,
    definitions: defs::Definitions,
    inlines: inline::Inlines,
}

thread_local! {
    static SCRATCH: RefCell<Option<Scratch>> = const { RefCell::new(None) };
}

fn fill_line_columns(source: &str, document: &mut Document<'_, Mdast>) {
    let index = LineIndex::from_source(source);
    let mut starts = index.cursor();
    let mut ends = index.cursor();
    // Serializers read UTF-16 offsets from this cache instead of searching per node.
    let cache_utf16 = !(source.is_ascii() && document.string_pool().is_ascii());
    let mut utf16_offsets = std::mem::take(&mut document.utf16_offsets);
    utf16_offsets.clear();
    if cache_utf16 {
        utf16_offsets.reserve(document.nodes.len());
    }
    for node in &mut document.nodes {
        (node.start_line, node.start_column) = starts.offset_to_line_col(node.start_offset);
        (node.end_line, node.end_column) = ends.offset_to_line_col(node.end_offset);
        if cache_utf16 {
            utf16_offsets.push((
                index.utf16_offset_at(node.start_line, node.start_column),
                index.utf16_offset_at(node.end_line, node.end_column),
            ));
        }
    }
    document.utf16_offsets = utf16_offsets;
}
