//! Single-pass Markdown parser that writes Sätteri's MDAST arena directly.

mod block;
mod defs;
mod emit;
mod inline;

use satteri_arena::{Document, LineIndex, Mdast};

pub(crate) const ENABLE_TABLES: u32 = 1 << 1;
pub(crate) const ENABLE_FOOTNOTES: u32 = 1 << 2;
pub(crate) const ENABLE_STRIKETHROUGH: u32 = 1 << 3;
pub(crate) const ENABLE_TASKLISTS: u32 = 1 << 4;
pub(crate) const ENABLE_GFM: u32 = 1 << 11;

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
}

/// Parse `source` with the same option bits as `satteri_pulldown_cmark::Options`.
pub fn parse<'a>(
    source: &'a str,
    options: u32,
    storage: Option<Document<'static, Mdast>>,
) -> Document<'a, Mdast> {
    parse_with_positions(source, options, false, storage)
}

/// Like [`parse`], also filling line and column for every node when `track_positions` is set.
pub fn parse_with_positions<'a>(
    source: &'a str,
    options: u32,
    track_positions: bool,
    storage: Option<Document<'static, Mdast>>,
) -> Document<'a, Mdast> {
    let source = source.strip_prefix('\u{feff}').unwrap_or(source);
    let options = if options & ENABLE_GFM != 0 {
        options | ENABLE_TABLES | ENABLE_STRIKETHROUGH | ENABLE_TASKLISTS
    } else {
        options
    };
    let mut definitions = defs::Definitions::default();
    let blocks = block::parse_blocks(source, options, &mut definitions);
    let mut document = emit::emit(source, options, &blocks, &definitions, storage);
    document.parse_options = options;
    if track_positions {
        fill_line_columns(source, &mut document);
    }
    document
}

fn fill_line_columns(source: &str, document: &mut Document<'_, Mdast>) {
    let index = LineIndex::from_source(source);
    let mut starts = index.cursor();
    let mut ends = index.cursor();
    for node in &mut document.nodes {
        (node.start_line, node.start_column) = starts.offset_to_line_col(node.start_offset);
        (node.end_line, node.end_column) = ends.offset_to_line_col(node.end_offset);
    }
}
