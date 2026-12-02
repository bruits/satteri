use crate::Span;
use crate::defs::{Definition, Definitions, take_definitions};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Paragraph,
    Heading,
    ThematicBreak,
    Blockquote,
    List,
    ListItem,
    Html,
    Code,
    Definition,
    FootnoteDefinition,
    Table,
    TableRow,
    TableCell,
    Close,
}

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
}

#[derive(Default)]
pub(crate) struct Blocks {
    pub items: Vec<Block>,
    pub lines: Vec<Span>,
    pub definitions: Vec<Definition>,
}

pub(crate) fn parse_blocks(source: &str, _options: u32, definitions: &mut Definitions) -> Blocks {
    let bytes = source.as_bytes();
    let mut blocks = Blocks::default();
    let mut paragraph: Option<usize> = None;
    let mut pos = 0;
    while pos < bytes.len() {
        let line_end =
            memchr::memchr2(b'\n', b'\r', &bytes[pos..]).map_or(bytes.len(), |i| pos + i);
        let next = match bytes.get(line_end) {
            Some(b'\r') if bytes.get(line_end + 1) == Some(&b'\n') => line_end + 2,
            Some(_) => line_end + 1,
            None => line_end,
        };
        let mut first = pos;
        while first < line_end && matches!(bytes[first], b' ' | b'\t') {
            first += 1;
        }
        if first == line_end {
            close_paragraph(source, &mut blocks, &mut paragraph, definitions);
        } else if let Some((depth, content)) = atx_heading(bytes, first, line_end) {
            close_paragraph(source, &mut blocks, &mut paragraph, definitions);
            let mut heading = Block::new(Kind::Heading, first);
            heading.end = line_end as u32;
            heading.tag = depth;
            heading.first_line = blocks.lines.len() as u32;
            heading.line_count = 1;
            blocks.lines.push(content);
            blocks.items.push(heading);
        } else {
            let index = *paragraph.get_or_insert_with(|| {
                let mut p = Block::new(Kind::Paragraph, first);
                p.first_line = blocks.lines.len() as u32;
                blocks.items.push(p);
                blocks.items.len() - 1
            });
            let p = &mut blocks.items[index];
            p.line_count += 1;
            p.end = line_end as u32;
            blocks.lines.push(Span::new(first, line_end));
        }
        pos = next;
    }
    close_paragraph(source, &mut blocks, &mut paragraph, definitions);
    blocks
}

fn close_paragraph(
    source: &str,
    blocks: &mut Blocks,
    paragraph: &mut Option<usize>,
    definitions: &mut Definitions,
) {
    let Some(index) = paragraph.take() else {
        return;
    };
    let p = blocks.items[index];
    let found_from = blocks.definitions.len();
    let lines = &blocks.lines[p.first_line as usize..(p.first_line + p.line_count) as usize];
    let consumed = take_definitions(source, lines, definitions, &mut blocks.definitions);
    if consumed == 0 {
        return;
    }
    blocks.items.truncate(index);
    for i in found_from..blocks.definitions.len() {
        let d = &blocks.definitions[i];
        let mut def = Block::new(Kind::Definition, d.start as usize);
        def.end = d.end;
        def.aux = i as u32;
        blocks.items.push(def);
    }
    if consumed < p.line_count as usize {
        let mut rest = p;
        rest.first_line += consumed as u32;
        rest.line_count -= consumed as u32;
        rest.start = blocks.lines[rest.first_line as usize].start;
        blocks.items.push(rest);
    }
}

fn atx_heading(bytes: &[u8], first: usize, line_end: usize) -> Option<(u8, Span)> {
    let mut i = first;
    while i < line_end && bytes[i] == b'#' {
        i += 1;
    }
    let depth = i - first;
    if depth == 0 || depth > 6 || (i < line_end && !matches!(bytes[i], b' ' | b'\t')) {
        return None;
    }
    while i < line_end && matches!(bytes[i], b' ' | b'\t') {
        i += 1;
    }
    let mut end = line_end;
    while end > i && matches!(bytes[end - 1], b' ' | b'\t') {
        end -= 1;
    }
    let mut closing = end;
    while closing > i && bytes[closing - 1] == b'#' {
        closing -= 1;
    }
    if closing == i || matches!(bytes[closing - 1], b' ' | b'\t') {
        end = closing;
        while end > i && matches!(bytes[end - 1], b' ' | b'\t') {
            end -= 1;
        }
    }
    Some((depth as u8, Span::new(i, end)))
}
