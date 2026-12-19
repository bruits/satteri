use std::borrow::Cow;

use satteri_arena::{Document, DocumentBuilder, Mdast, NodePosition, StringRef};
use satteri_ast::mdast::{
    CodeData, DescriptionDetailsData, FootnoteDefinitionData, ListData, ListItemData, MathData,
    MdastNodeType,
};

use crate::attributes;
use crate::block::{
    Block, Blocks, FENCED, HAS_ATTRIBUTES, KEEP_FIRST_INDENT, KEEPS_FINAL_EOL, Kind, ORDERED,
    SPREAD,
};
use crate::defs::{Definitions, emit_definition};
use crate::directive;
use crate::inline::Inlines;
use crate::inline::scan::{normalize_identifier, unescape};
use crate::{Options, Span};

fn position(start: u32, end: u32) -> NodePosition {
    NodePosition {
        start_offset: start,
        end_offset: end,
        ..NodePosition::default()
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "one arm per block kind in a hot loop; splitting it moves its locals out of registers"
)]
pub(crate) fn emit<'a>(
    source: &'a str,
    options: Options,
    blocks: &Blocks,
    definitions: &Definitions,
    inlines: &mut Inlines,
    storage: Option<Document<'static, Mdast>>,
) -> Document<'a, Mdast> {
    let document = storage.map_or_else(
        || Document::borrowed(source, blocks.items.len() * 4 + 8),
        |storage| storage.rebind(source),
    );
    let mut b = DocumentBuilder::from_arena(document);
    #[cfg(feature = "mdx")]
    inlines.mdx.reset();
    b.open_node_with_position(
        MdastNodeType::Root as u8,
        position(0, source.len() as u32),
        &[],
    );
    let mut scratch = String::new();
    let mut table_data = Vec::new();
    let mut directive_data = Vec::new();
    let mut placement = attributes::Placement::default();
    inlines.configure(options);
    for block in &blocks.items {
        let pos = position(block.start, block.end);
        if block.flags & HAS_ATTRIBUTES != 0 {
            let node = b.arena_ref().len() as u32;
            attributes::before(
                blocks,
                blocks.record_of(block),
                &mut placement,
                node,
                inlines,
            );
        }
        match block.kind {
            Kind::Paragraph
            | Kind::Heading
            | Kind::TableCell
            | Kind::LeafDirective
            | Kind::DirectiveLabel => {
                let (node_type, data): (u8, &[u8]) = match block.kind {
                    Kind::Paragraph => (MdastNodeType::Paragraph as u8, &[]),
                    Kind::Heading => (
                        MdastNodeType::Heading as u8,
                        std::slice::from_ref(&block.tag),
                    ),
                    Kind::TableCell => (MdastNodeType::TableCell as u8, &[]),
                    _ => directive::block_node(source, blocks, block, &mut b, &mut directive_data),
                };
                let id = b.open_node_with_position(node_type, pos, data);
                if block.kind == Kind::DirectiveLabel {
                    directive::mark_label(&mut b, id);
                }
                inlines.keep_first_indent = block.flags & KEEP_FIRST_INDENT != 0;
                #[cfg(feature = "mdx")]
                inlines.mdx.scans.clear();
                inlines.parse(
                    source,
                    options,
                    definitions,
                    &mut b,
                    block.lines(blocks),
                    (block.first_line, block.pads(blocks)),
                );
                b.close_node();
            }
            Kind::ThematicBreak => {
                b.add_leaf_with_position(MdastNodeType::ThematicBreak as u8, pos, &[]);
            }
            Kind::Blockquote => {
                b.open_node_with_position(MdastNodeType::Blockquote as u8, pos, &[]);
            }
            Kind::List => {
                let data = ListData {
                    start: block.aux,
                    ordered: block.flags & ORDERED != 0,
                    spread: block.flags & SPREAD != 0,
                    _pad: [0; 2],
                };
                b.open_node_with_position(MdastNodeType::List as u8, pos, &data.to_bytes());
            }
            Kind::ListItem => {
                let data = ListItemData {
                    checked: block.tag,
                    spread: block.flags & SPREAD != 0,
                };
                b.open_node_with_position(MdastNodeType::ListItem as u8, pos, &data.to_bytes());
            }
            Kind::Code if block.tag == b'$' => {
                let value = join_lines(source, blocks, block, &mut b, &mut scratch);
                let meta = blocks.infos[block.aux as usize];
                let meta = unescaped(source, meta.start as usize, meta.end as usize, &mut b);
                let data = MathData { meta, value };
                b.add_leaf_with_position(MdastNodeType::Math as u8, pos, &data.to_bytes());
            }
            Kind::Code => {
                let value = join_lines(source, blocks, block, &mut b, &mut scratch);
                let (lang, meta) = if block.flags & FENCED != 0 {
                    info_parts(source, blocks.infos[block.aux as usize], &mut b)
                } else {
                    (StringRef::empty(), StringRef::empty())
                };
                let data = CodeData {
                    lang,
                    meta,
                    value,
                    fence_char: block.tag,
                    _pad: [0; 3],
                };
                b.add_leaf_with_position(MdastNodeType::Code as u8, pos, &data.to_bytes());
            }
            Kind::Html => {
                let value = join_lines(source, blocks, block, &mut b, &mut scratch);
                b.add_leaf_with_position(MdastNodeType::Html as u8, pos, &value.as_bytes());
            }
            Kind::FootnoteDefinition => {
                let label = blocks.infos[block.aux as usize];
                let raw = &source[label.start as usize..label.end as usize];
                let label_ref = unescaped(source, label.start as usize, label.end as usize, &mut b);
                let identifier = match normalize_identifier(raw) {
                    Cow::Borrowed(id) if id.len() == raw.len() => {
                        StringRef::new(label.start, label.end - label.start)
                    }
                    id => b.alloc_string(&id),
                };
                let data = FootnoteDefinitionData {
                    identifier,
                    label: label_ref,
                };
                b.open_node_with_position(
                    MdastNodeType::FootnoteDefinition as u8,
                    pos,
                    &data.to_bytes(),
                );
            }
            Kind::Table => {
                let aligns =
                    &blocks.aligns[block.aux as usize..(block.aux + block.line_count) as usize];
                table_data.clear();
                table_data.extend_from_slice(&(aligns.len() as u32).to_le_bytes());
                table_data.extend_from_slice(aligns);
                b.open_node_with_position(MdastNodeType::Table as u8, pos, &table_data);
            }
            Kind::TableRow => {
                b.open_node_with_position(MdastNodeType::TableRow as u8, pos, &[]);
            }
            Kind::DescriptionList => {
                b.open_node_with_position(MdastNodeType::DescriptionList as u8, pos, &[]);
            }
            Kind::DescriptionDetails => {
                let data = DescriptionDetailsData {
                    spread: block.flags & SPREAD != 0,
                };
                b.open_node_with_position(
                    MdastNodeType::DescriptionDetails as u8,
                    pos,
                    &data.to_bytes(),
                );
            }
            Kind::Close => {
                #[cfg(feature = "mdx")]
                if inlines.mdx.has_open() {
                    inlines.mdx.drain(source, &mut b);
                }
                b.close_node();
            }
            Kind::Mdx => {
                #[cfg(feature = "mdx")]
                inlines.mdx.emit_block(source, blocks, block, &mut b);
            }
            Kind::Frontmatter => {
                let value = blocks.infos[block.aux as usize];
                let node_type = if block.tag == b'-' {
                    MdastNodeType::Yaml
                } else {
                    MdastNodeType::Toml
                };
                let value = StringRef::new(value.start, value.end - value.start);
                b.add_leaf_with_position(node_type as u8, pos, &value.as_bytes());
            }
            Kind::Definition => {
                emit_definition(&mut b, definitions, &blocks.definitions[block.aux as usize]);
            }
            Kind::ContainerDirective => {
                let (node_type, data) =
                    directive::block_node(source, blocks, block, &mut b, &mut directive_data);
                b.open_node_with_position(node_type, pos, data);
            }
        }
    }
    if !placement.is_idle() {
        attributes::finish(source, blocks, &mut placement, inlines, &mut b);
    }
    #[cfg(feature = "mdx")]
    inlines.mdx.finish(source, &mut b);
    b.close_node();
    b.finish()
}

fn eol_len(bytes: &[u8], at: usize) -> usize {
    match bytes.get(at) {
        Some(b'\r') if bytes.get(at + 1) == Some(&b'\n') => 2,
        Some(b'\n' | b'\r') => 1,
        _ => 0,
    }
}

fn pad_for(blocks: &Blocks, line: u32) -> u8 {
    match blocks.pads.binary_search_by_key(&line, |&(l, _)| l) {
        Ok(i) => blocks.pads[i].1,
        Err(_) => 0,
    }
}

fn join_lines<'a>(
    source: &'a str,
    blocks: &Blocks,
    block: &Block,
    b: &mut DocumentBuilder<'a, Mdast>,
    scratch: &mut String,
) -> StringRef {
    let lines = block.lines(blocks);
    let Some(first) = lines.first() else {
        return StringRef::empty();
    };
    let bytes = source.as_bytes();
    let last = lines[lines.len() - 1];
    let has_pads = !blocks.pads.is_empty()
        && (block.first_line..block.first_line + block.line_count).any(|l| pad_for(blocks, l) > 0);
    let contiguous = !has_pads
        && lines
            .windows(2)
            .all(|w| w[1].start as usize == w[0].end as usize + eol_len(bytes, w[0].end as usize));
    let final_eol = if block.flags & KEEPS_FINAL_EOL != 0 {
        eol_len(bytes, last.end as usize)
    } else {
        0
    };
    if contiguous {
        return StringRef::new(first.start, last.end + final_eol as u32 - first.start);
    }
    scratch.clear();
    for (i, line) in lines.iter().enumerate() {
        let pad = pad_for(blocks, block.first_line + i as u32);
        for _ in 0..pad {
            scratch.push(' ');
        }
        scratch.push_str(&source[line.start as usize..line.end as usize]);
        if i + 1 < lines.len() {
            let eol = eol_len(bytes, line.end as usize).max(1);
            match eol_len(bytes, line.end as usize) {
                0 => scratch.push('\n'),
                _ => scratch.push_str(&source[line.end as usize..line.end as usize + eol]),
            }
        }
    }
    scratch.push_str(&source[last.end as usize..last.end as usize + final_eol]);
    b.alloc_string(scratch)
}

fn info_parts<'a>(
    source: &'a str,
    info: Span,
    b: &mut DocumentBuilder<'a, Mdast>,
) -> (StringRef, StringRef) {
    let bytes = source.as_bytes();
    let mut i = info.start as usize;
    let end = info.end as usize;
    while i < end && !matches!(bytes[i], b' ' | b'\t') {
        i += 1;
    }
    let lang = unescaped(source, info.start as usize, i, b);
    while i < end && matches!(bytes[i], b' ' | b'\t') {
        i += 1;
    }
    let meta = unescaped(source, i, end, b);
    (lang, meta)
}

fn unescaped<'a>(
    source: &'a str,
    start: usize,
    end: usize,
    b: &mut DocumentBuilder<'a, Mdast>,
) -> StringRef {
    match unescape(&source[start..end]) {
        Cow::Borrowed(value) if value.len() == end - start => {
            StringRef::new(start as u32, (end - start) as u32)
        }
        value => b.alloc_string(&value),
    }
}
