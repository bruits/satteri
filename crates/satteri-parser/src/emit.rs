use satteri_arena::{Document, DocumentBuilder, Mdast, NodePosition};
use satteri_ast::mdast::MdastNodeType;

use crate::block::{Blocks, Kind};
use crate::defs::{Definitions, emit_definition};
use crate::inline::Inlines;

fn position(start: u32, end: u32) -> NodePosition {
    NodePosition {
        start_offset: start,
        end_offset: end,
        ..NodePosition::default()
    }
}

pub(crate) fn emit<'a>(
    source: &'a str,
    options: u32,
    blocks: &Blocks,
    definitions: &Definitions,
    storage: Option<Document<'static, Mdast>>,
) -> Document<'a, Mdast> {
    let document = storage.map_or_else(
        || Document::borrowed(source, blocks.items.len() * 4 + 8),
        |storage| storage.rebind(source),
    );
    let mut b = DocumentBuilder::from_arena(document);
    b.open_node_with_position(
        MdastNodeType::Root as u8,
        position(0, source.len() as u32),
        &[],
    );
    let mut inlines = Inlines::default();
    for block in &blocks.items {
        let pos = position(block.start, block.end);
        match block.kind {
            Kind::Paragraph => {
                b.open_node_with_position(MdastNodeType::Paragraph as u8, pos, &[]);
                inlines.parse(source, options, definitions, &mut b, block.lines(blocks));
                b.close_node();
            }
            Kind::Heading => {
                b.open_node_with_position(MdastNodeType::Heading as u8, pos, &[block.tag]);
                inlines.parse(source, options, definitions, &mut b, block.lines(blocks));
                b.close_node();
            }
            Kind::Close => {
                b.close_node();
            }
            Kind::Definition => {
                emit_definition(&mut b, definitions, &blocks.definitions[block.aux as usize]);
            }
            _ => {}
        }
    }
    b.close_node();
    b.finish()
}
