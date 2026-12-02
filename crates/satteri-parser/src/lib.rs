//! Single-pass Markdown parser that writes Sätteri's MDAST arena directly.
#![forbid(unsafe_code)]

mod attributes;
mod block;
mod defs;
mod directive;
mod emit;
mod inline;
#[cfg(feature = "mdx")]
mod mdx;
mod simd;

use std::cell::RefCell;

use satteri_arena::{Document, LineIndex, Mdast};

pub(crate) const ENABLE_TABLES: u32 = 1 << 1;
pub(crate) const ENABLE_FOOTNOTES: u32 = 1 << 2;
pub(crate) const ENABLE_STRIKETHROUGH: u32 = 1 << 3;
pub(crate) const ENABLE_TASKLISTS: u32 = 1 << 4;
pub(crate) const ENABLE_SMART_PUNCTUATION: u32 = 1 << 5;
pub(crate) const ENABLE_HEADING_ATTRIBUTES: u32 = 1 << 6;
pub(crate) const ENABLE_YAML_FRONTMATTER: u32 = 1 << 7;
pub(crate) const ENABLE_TOML_FRONTMATTER: u32 = 1 << 8;
pub(crate) const ENABLE_MATH: u32 = 1 << 10;
pub(crate) const ENABLE_GFM: u32 = 1 << 11;
pub(crate) const ENABLE_DEFINITION_LIST: u32 = 1 << 12;
pub(crate) const ENABLE_SUPERSCRIPT: u32 = 1 << 13;
pub(crate) const ENABLE_SUBSCRIPT: u32 = 1 << 14;
pub(crate) const ENABLE_WIKILINKS: u32 = 1 << 15;
pub(crate) const ENABLE_DIRECTIVE: u32 = 1 << 16;
pub(crate) const ENABLE_MDX: u32 = 1 << 17;
pub(crate) const ENABLE_SMART_QUOTES: u32 = 1 << 18;
pub(crate) const ENABLE_SMART_DASHES: u32 = 1 << 19;
pub(crate) const ENABLE_SMART_ELLIPSES: u32 = 1 << 20;
pub(crate) const ENABLE_GITHUB_ALERTS: u32 = 1 << 21;
pub(crate) const ENABLE_MATH_SINGLE_DOLLAR: u32 = 1 << 22;
pub(crate) const ENABLE_MATH_MULTI_DOLLAR: u32 = 1 << 23;
pub(crate) const ENABLE_ATTRIBUTES: u32 = 1 << 24;
pub(crate) const ENABLE_BREAKS: u32 = 1 << 25;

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
    parse_with_errors(source, options, track_positions, storage).0
}

/// Like [`parse_with_positions`], also returning MDX errors as (byte offset, message), sorted by offset.
pub fn parse_with_errors<'a>(
    source: &'a str,
    options: u32,
    track_positions: bool,
    storage: Option<Document<'static, Mdast>>,
) -> (Document<'a, Mdast>, Vec<(usize, String)>) {
    let source = source.strip_prefix('\u{feff}').unwrap_or(source);
    #[cfg(not(feature = "mdx"))]
    let options = options & !ENABLE_MDX;
    let options = if options & ENABLE_GFM != 0 {
        options | ENABLE_TABLES | ENABLE_STRIKETHROUGH | ENABLE_TASKLISTS
    } else {
        options
    };
    let options = if options & ENABLE_MATH != 0 {
        options | ENABLE_MATH_SINGLE_DOLLAR | ENABLE_MATH_MULTI_DOLLAR
    } else {
        options
    };
    let mut scratch = SCRATCH.with(|s| s.borrow_mut().take()).unwrap_or_default();
    scratch.definitions.clear();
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
    let errors = if options & ENABLE_MDX != 0 {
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
    document.parse_options = options;
    if track_positions {
        fill_line_columns(source, &mut document);
    }
    (document, errors)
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
