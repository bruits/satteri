use satteri_ast::mdast::MdastNodeType;
use satteri_parser::{Options, parse};

fn node_end(source: &str, options: Options, node_type: MdastNodeType) -> (u32, u32, u32) {
    let (arena, _) = parse(source, options);
    let node = arena
        .nodes
        .iter()
        .find(|node| node.node_type == node_type as u8)
        .expect("fixture should produce the requested node type");
    (node.end_offset, node.end_line, node.end_column)
}

#[test]
fn list_position_includes_a_trailing_blank_blockquote_marker() {
    let source = "> See the docs:\n> - https://example.com\n> - https://example.org\n>\n";
    assert_eq!(
        node_end(source, Options::ENABLE_GFM, MdastNodeType::List),
        (65, 4, 2)
    );
}

#[test]
fn math_position_excludes_a_trailing_line_ending() {
    let source = "> $$\n> E = mc^2\n";
    assert_eq!(
        node_end(source, Options::ENABLE_MATH, MdastNodeType::Math),
        (15, 2, 11)
    );
}

#[test]
fn long_non_ascii_lines_with_many_inline_nodes_stay_linear() {
    let source = "*é*é".repeat(30_000);
    let mut columns = vec![0; source.len() + 1];
    let mut units = 0;
    for (offset, c) in source.char_indices() {
        columns[offset] = units + 1;
        units += c.len_utf16() as u32;
    }
    columns[source.len()] = units + 1;
    let (arena, _) = parse(&source, Options::empty());
    let emphasis = arena
        .nodes
        .iter()
        .filter(|node| node.node_type == MdastNodeType::Emphasis as u8)
        .count();
    assert_eq!(emphasis, 30_000);
    for (node, &(utf16_start, utf16_end)) in arena.nodes.iter().zip(&arena.utf16_offsets) {
        let start = columns[node.start_offset as usize];
        let end = columns[node.end_offset as usize];
        assert_eq!(
            (
                node.start_line,
                node.start_column,
                node.end_line,
                node.end_column
            ),
            (1, start, 1, end)
        );
        assert_eq!((utf16_start, utf16_end), (start - 1, end - 1));
    }
    assert_eq!(arena.utf16_offsets.len(), arena.nodes.len());
}
