//! Subscription-based tree walk.
//!
//! Walks the arena depth-first and collects nodes that match a set of
//! subscriptions into a single flat binary buffer. JS reads this with
//! DataView, no per-node object allocation.
//!
//! ## Result buffer format
//!
//! All integers are little-endian.
//!
//! ```text
//! [match_count: u32]
//! [match_index: match_count × 10 bytes]
//!   per entry: [node_id: u32][subscription_index: u8][pad: u8][data_offset: u32]
//! [data section: variable length]
//!   per matched node: inline resolved data (format depends on node type)
//! ```
//!
//! Every matched node's payload shares the same prelude (MDAST and HAST alike):
//! ```text
//! [node_data: u32 len + utf8 JSON bytes]   ; 0-length when the node has no `data`
//! [position: 6×u32 = 24B]                  ; start_offset, end_offset (UTF-16 code units), start_line, start_col, end_line, end_col
//! [child_count: u32][child_ids: child_count × u32][child_types: child_count × u8]
//! [type-specific resolved data]
//! ```
//! Child types ride along with the ids so JS can build typed child stubs
//! without serializing the whole arena. A child type has its high bit
//! (`0x80`) set when it is a `<template>` element with content.
//! Synthesized nodes (no source range) store all-zero position; JS surfaces those as `position: undefined`.
//!
//! HAST type-specific tails (after the shared prelude):
//!
//! ### Element (node_type=1)
//! ```text
//! [tag_name_len: u16][tag_name: utf8...]
//! [prop_count: u16]
//! per prop: [name_len: u16][name: utf8...][value_kind: u8][value_len: u16][value: utf8...]
//! ```
//!
//! ### MDX JSX flow/text element (node_type=10, 11)
//! ```text
//! [name_len: u16][name: utf8...]
//! [attr_count: u16]
//! per attr: [kind: u8][name_len: u16][name: utf8...][value_len: u32][value: utf8...]
//! ```
//!
//! ### Text/comment/raw/MDX expression/MDX ESM (node_type=2, 3, 5, 12, 13, 14)
//! ```text
//! [value_len: u32][value: utf8...]
//! ```
//!
//! These tails — and the MDAST fixed-field and name+count+items ones — are
//! emitted by the generated `write_mdast_type_data_inline` /
//! `write_hast_type_data_inline` (`{mdast,hast}/generated/walk_type_data.rs`),
//! driven by the registry in `satteri-layout-codegen/src/schema.rs`. The
//! fixed-scalar MDAST tails (list, listItem) stay hand-written at their match
//! arms in `serialize_mdast_node_inline`; unmatched HAST tags fall back to a
//! u16-length-prefixed raw `type_data` blob.

use satteri_arena::{Arena, ArenaKind, Hast, LineIndex, Mdast, StringRef};

use crate::hast::generated::walk_type_data::write_hast_type_data_inline;
use crate::mdast::generated::walk_type_data::write_mdast_type_data_inline;

/// A single subscription: match nodes of a given type, optionally filtered
/// by tag name (for HAST element nodes).
#[derive(Debug)]
pub struct Subscription {
    pub node_type: u8,
    pub tag_filter: Vec<String>,
}

use crate::hast::HastNodeType;

const HAST_ELEMENT_TYPE: u8 = HastNodeType::Element as u8;
const HAST_MDX_JSX_FLOW_TYPE: u8 = HastNodeType::MdxJsxElement as u8;
const HAST_MDX_JSX_TEXT_TYPE: u8 = HastNodeType::MdxJsxTextElement as u8;

/// Lets JS give a child stub its `content` without reading the child's own children.
const TEMPLATE_CHILD_FLAG: u8 = 0x80;

/// Node types whose `type_data[0..8]` is a `StringRef` to a name that
/// `tag_filter` should compare against. HAST elements use the HTML tag name;
/// MDX JSX flow/text elements use the component name (`<Box/>` → `"Box"`).
fn hast_node_has_name(node_type: u8) -> bool {
    matches!(
        node_type,
        HAST_ELEMENT_TYPE | HAST_MDX_JSX_FLOW_TYPE | HAST_MDX_JSX_TEXT_TYPE
    )
}

/// Walk an MDAST arena and return matched nodes as a flat binary buffer.
pub fn walk_mdast(arena: &Arena<Mdast>, subscriptions: &[Subscription]) -> Vec<u8> {
    // MDAST has no tag-filtering: any non-empty tag_filter on an MDAST
    // subscription is a no-op (matches nothing in the current API).
    walk_and_collect_inner(
        arena,
        subscriptions,
        serialize_mdast_node_inline,
        |_| false,
        |_, _| false,
    )
}

/// Walk a HAST arena and return matched nodes as a flat binary buffer.
pub fn walk_hast(arena: &Arena<Hast>, subscriptions: &[Subscription]) -> Vec<u8> {
    walk_and_collect_inner(
        arena,
        subscriptions,
        serialize_hast_node_inline,
        hast_node_has_name,
        crate::hast::is_template_content,
    )
}

/// Serializes one matched node's payload (prelude + type-specific tail). The
/// `(u32, u32)` pair is the node's start/end offsets already converted to
/// UTF-16 code units.
type SerializeNodeFn<K> = fn(&Arena<K>, u32, u8, &[u8], (u32, u32), &mut Vec<u8>);

fn walk_and_collect_inner<K: ArenaKind>(
    arena: &Arena<K>,
    subscriptions: &[Subscription],
    serialize: SerializeNodeFn<K>,
    has_name: fn(u8) -> bool,
    is_template_content: fn(&Arena<K>, u32) -> bool,
) -> Vec<u8> {
    if subscriptions.is_empty() {
        return 0u32.to_le_bytes().to_vec();
    }

    // Node offsets are byte offsets, but `position.offset` is a JS string
    // index (UTF-16 code units). Convert at the wire boundary: use the
    // parse-time cache when intact, else a one-shot `LineIndex` (rebuilds
    // and position mutations drop the cache).
    let cached = arena.utf16_offsets.len() == arena.nodes.len();
    // The line check spares skip-positions mode an index nothing below consults.
    let line_index = (!cached
        && !arena.string_pool().is_ascii()
        && arena.nodes.iter().any(|n| n.start_line != 0))
    .then(|| LineIndex::from_source(arena.string_pool()));
    let mut offset_cursor = line_index.as_ref().map(|index| index.cursor());

    // Build fast lookup: node_type → list of (subscription_index, tag_filter)
    let mut type_subs: [Vec<(u8, &[String])>; 256] = std::array::from_fn(|_| Vec::new());
    // Per-node-type flag: at least one subscription has a non-empty tag filter.
    // When false for a named node type, we can skip the StringRef → &str resolve
    // entirely (every subscription matches unconditionally).
    let mut type_needs_name: [bool; 256] = [false; 256];
    for (i, sub) in subscriptions.iter().enumerate() {
        type_subs[sub.node_type as usize].push((i as u8, &sub.tag_filter));
        if !sub.tag_filter.is_empty() {
            type_needs_name[sub.node_type as usize] = true;
        }
    }

    // First pass: collect matches (node_id, sub_index) and serialize data
    let mut matches: Vec<(u32, u8)> = Vec::new();
    let mut data_section: Vec<u8> = Vec::new();
    let mut data_offsets: Vec<u32> = Vec::new(); // data-section offset per match

    let mut stack: Vec<u32> = vec![0];

    while let Some(node_id) = stack.pop() {
        let node = arena.get_node(node_id);
        let node_type = node.node_type;
        // unist visitors do not enter a `<template>`'s content.
        if node_type == K::ROOT_TAG && node_id != 0 && is_template_content(arena, node_id) {
            continue;
        }

        let subs = &type_subs[node_type as usize];
        if !subs.is_empty() {
            let type_data = arena.get_type_data(node_id);

            // For named nodes (HAST elements + MDX JSX flow/text), resolve the
            // name once so tag_filter comparisons can short-circuit. Skip the
            // resolve when no subscription on this node type uses a filter;
            // every comparison would unconditionally match.
            let tag_name = if type_needs_name[node_type as usize]
                && has_name(node_type)
                && type_data.len() >= 8
            {
                let tag_ref = read_string_ref(type_data, 0);
                Some(arena.get_str(tag_ref))
            } else {
                None
            };

            for &(sub_idx, tag_filter) in subs {
                let matched = if tag_filter.is_empty() {
                    true
                } else if let Some(tag) = tag_name {
                    tag_filter.iter().any(|f| f == tag)
                } else {
                    false
                };

                if matched {
                    // A zero start line marks a synthesized node with no
                    // source range, nothing to convert (JS surfaces
                    // `position: undefined`).
                    let utf16_offsets = if node.start_line == 0 {
                        (node.start_offset, node.end_offset)
                    } else if cached {
                        arena.utf16_offsets[node_id as usize]
                    } else if let Some(cursor) = offset_cursor.as_mut() {
                        (
                            cursor.byte_to_utf16_offset(node.start_offset),
                            cursor.byte_to_utf16_offset(node.end_offset),
                        )
                    } else {
                        (node.start_offset, node.end_offset)
                    };
                    let data_start = data_section.len() as u32;
                    serialize(
                        arena,
                        node_id,
                        node_type,
                        type_data,
                        utf16_offsets,
                        &mut data_section,
                    );
                    matches.push((node_id, sub_idx));
                    data_offsets.push(data_start);
                }
            }
        }

        // Push children in reverse for depth-first order
        let children = arena.get_children(node_id);
        for &child_id in children.iter().rev() {
            stack.push(child_id);
        }
    }

    // Build output buffer: [count][index entries][data section]
    let match_count = matches.len() as u32;
    let index_size = match_count as usize * 10;
    let header_size = 4; // match_count
    let total = header_size + index_size + data_section.len();

    let mut out = Vec::with_capacity(total);

    // Header
    out.extend_from_slice(&match_count.to_le_bytes());

    // Index entries, adjust data_offset to account for header + index
    let data_base = (header_size + index_size) as u32;
    for i in 0..matches.len() {
        let (node_id, sub_idx) = matches[i];
        out.extend_from_slice(&node_id.to_le_bytes());
        out.push(sub_idx);
        out.push(0); // pad
        out.extend_from_slice(&(data_base + data_offsets[i]).to_le_bytes());
    }

    // Data section
    out.extend_from_slice(&data_section);

    out
}

/// The shared per-match prelude (see the module header): node-data JSON block,
/// position, then child ids + types.
fn write_walk_prelude<K: ArenaKind>(
    arena: &Arena<K>,
    node_id: u32,
    utf16_offsets: (u32, u32),
    out: &mut Vec<u8>,
) {
    let node = arena.get_node(node_id);

    // Node data (JSON bytes), length-prefixed, always first so JS can read it at a known offset
    if let Some(data) = arena.get_node_data(node_id) {
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(data);
    } else {
        out.extend_from_slice(&0u32.to_le_bytes());
    }

    // Position (always present)
    out.extend_from_slice(&utf16_offsets.0.to_le_bytes());
    out.extend_from_slice(&utf16_offsets.1.to_le_bytes());
    out.extend_from_slice(&node.start_line.to_le_bytes());
    out.extend_from_slice(&node.start_column.to_le_bytes());
    out.extend_from_slice(&node.end_line.to_le_bytes());
    out.extend_from_slice(&node.end_column.to_le_bytes());

    let children = arena.get_children(node_id);
    out.extend_from_slice(&(children.len() as u32).to_le_bytes());
    for &child_id in children {
        out.extend_from_slice(&child_id.to_le_bytes());
    }
    for &child_id in children {
        let flag =
            crate::hast::template_content(arena, child_id).map_or(0, |_| TEMPLATE_CHILD_FLAG);
        out.push(arena.get_node(child_id).node_type | flag);
    }
}

/// MDAST node inline serialization: the shared prelude (see the module header)
/// followed by the type-specific tail.
fn serialize_mdast_node_inline(
    arena: &Arena<Mdast>,
    node_id: u32,
    node_type: u8,
    type_data: &[u8],
    utf16_offsets: (u32, u32),
    out: &mut Vec<u8>,
) {
    write_walk_prelude(arena, node_id, utf16_offsets, out);

    // Fixed-field and name+count+items types are generated from the registry;
    // this returns false for the raw-byte tails handled below.
    if write_mdast_type_data_inline(arena, node_type, type_data, out) {
        return;
    }

    match node_type {
        // List(5): start(0..4), ordered(4), spread(5)
        5 => {
            if type_data.len() >= 6 {
                out.extend_from_slice(&type_data[0..6]);
            } else {
                out.extend_from_slice(&[0u8; 6]);
            }
        }

        // ListItem(6): checked(0), spread(1)
        6 => {
            if type_data.len() >= 2 {
                out.extend_from_slice(&type_data[0..2]);
            } else {
                out.extend_from_slice(&[0u8; 2]);
            }
        }

        // DescriptionDetails(37): spread(0)
        37 => {
            out.push(if type_data.is_empty() {
                0
            } else {
                type_data[0]
            });
        }

        // Containers and no-type-data nodes: nothing after the prelude.
        _ => {}
    }
}

fn read_string_ref(data: &[u8], offset: usize) -> StringRef {
    StringRef::new(
        u32::from_le_bytes(data[offset..offset + 4].try_into().unwrap()),
        u32::from_le_bytes(data[offset + 4..offset + 8].try_into().unwrap()),
    )
}

/// Write a resolved `StringRef` (at `offset` in `data`) as `[len: u16][bytes]`
/// onto the walk wire; an out-of-range offset emits an empty string. Used by
/// the generated `write_{mdast,hast}_type_data_inline` serializers.
pub(crate) fn write_str16<K: ArenaKind>(
    arena: &Arena<K>,
    out: &mut Vec<u8>,
    data: &[u8],
    offset: usize,
) {
    if data.len() >= offset + 8 {
        let s = arena.get_str(read_string_ref(data, offset));
        // Clamp at a char boundary: a >64 KiB field truncates visibly instead
        // of wrapping the prefix and desynchronizing the decoder.
        let mut len = s.len().min(u16::MAX as usize);
        while !s.is_char_boundary(len) {
            len -= 1;
        }
        out.extend_from_slice(&(len as u16).to_le_bytes());
        out.extend_from_slice(&s.as_bytes()[..len]);
    } else {
        out.extend_from_slice(&0u16.to_le_bytes());
    }
}

/// Like [`write_str16`] but with a `u32` length prefix, for large `value` fields.
pub(crate) fn write_str32<K: ArenaKind>(
    arena: &Arena<K>,
    out: &mut Vec<u8>,
    data: &[u8],
    offset: usize,
) {
    if data.len() >= offset + 8 {
        let s = arena.get_str(read_string_ref(data, offset));
        out.extend_from_slice(&(s.len() as u32).to_le_bytes());
        out.extend_from_slice(s.as_bytes());
    } else {
        out.extend_from_slice(&0u32.to_le_bytes());
    }
}

/// HAST inline serialization: the shared prelude followed by the type-specific
/// tail, with all strings resolved (no StringRefs).
fn serialize_hast_node_inline(
    arena: &Arena<Hast>,
    node_id: u32,
    node_type: u8,
    type_data: &[u8],
    utf16_offsets: (u32, u32),
    out: &mut Vec<u8>,
) {
    write_walk_prelude(arena, node_id, utf16_offsets, out);

    // Every typed tail (element, MDX JSX, single-value) is generated from the
    // registry; what's left falls back to a generic length-prefixed blob.
    if write_hast_type_data_inline(arena, node_type, type_data, out) {
        return;
    }

    out.extend_from_slice(&(type_data.len() as u16).to_le_bytes());
    out.extend_from_slice(type_data);
}

#[cfg(test)]
mod tests {
    use satteri_arena::{ArenaBuilder, NodePosition};

    use super::*;

    #[test]
    fn write_str16_clamps_oversized_strings_at_a_char_boundary() {
        let mut b = ArenaBuilder::<Hast>::new(String::new());
        b.open_node(0);
        // 65534 ASCII bytes, then a 2-byte char straddling the u16 limit.
        let big = format!("{}é{}", "a".repeat(65534), "b".repeat(100));
        let sref = b.alloc_string(&big);
        b.close_node();
        let arena = b.finish();

        let mut data = Vec::new();
        data.extend_from_slice(&sref.offset.to_le_bytes());
        data.extend_from_slice(&sref.len.to_le_bytes());
        let mut out = Vec::new();
        write_str16(&arena, &mut out, &data, 0);

        let len = u16::from_le_bytes(out[0..2].try_into().unwrap()) as usize;
        assert_eq!(out.len(), 2 + len);
        // Byte 65535 would split the 'é', so the clamp backs off to 65534.
        assert_eq!(len, 65534);
        assert!(std::str::from_utf8(&out[2..]).is_ok());
    }

    fn read_match_data_offset(buf: &[u8], index: usize) -> usize {
        u32::from_le_bytes(
            buf[4 + index * 10 + 6..4 + index * 10 + 10]
                .try_into()
                .unwrap(),
        ) as usize
    }

    /// Read the position block's `(start_offset, end_offset)` for a match.
    fn read_match_offsets(buf: &[u8], index: usize) -> (u32, u32) {
        let data = read_match_data_offset(buf, index);
        let data_len = u32::from_le_bytes(buf[data..data + 4].try_into().unwrap()) as usize;
        let pos = data + 4 + data_len;
        (
            u32::from_le_bytes(buf[pos..pos + 4].try_into().unwrap()),
            u32::from_le_bytes(buf[pos + 4..pos + 8].try_into().unwrap()),
        )
    }

    /// A HAST arena over "❤️😀 ab" with one text node spanning "ab":
    /// bytes 11..13, UTF-16 units 5..7 (❤️ and 😀 are 2 units each).
    fn build_multibyte_text_arena() -> Arena<Hast> {
        let mut b = ArenaBuilder::<Hast>::new("❤️😀 ab".to_string());
        b.open_node(0);
        b.open_node(2);
        b.set_position_current(NodePosition {
            start_offset: 11,
            end_offset: 13,
            start_line: 1,
            start_column: 6,
            end_line: 1,
            end_column: 8,
        });
        let val_ref = b.alloc_string("ab");
        let mut td = [0u8; 8];
        td[0..4].copy_from_slice(&val_ref.offset.to_le_bytes());
        td[4..8].copy_from_slice(&val_ref.len.to_le_bytes());
        b.set_data_current(&td);
        b.close_node();
        b.close_node();
        b.finish()
    }

    // Regression for issue #172: the walk wire used to leak the arena's raw
    // byte offsets, so plugin `ctx.source.slice(start.offset, end.offset)`
    // drifted right of the node whenever multibyte characters preceded it.
    #[test]
    fn walk_position_offsets_are_utf16_units() {
        let arena = build_multibyte_text_arena();
        let subs = vec![Subscription {
            node_type: 2,
            tag_filter: vec![],
        }];
        let buf = walk_hast(&arena, &subs);
        assert_eq!(read_match_count(&buf), 1);
        assert_eq!(read_match_offsets(&buf, 0), (5, 7));
    }

    #[test]
    fn walk_position_offsets_use_the_precomputed_cache() {
        let mut arena = build_multibyte_text_arena();
        // Parallel to `nodes` (root, text). The values are deliberately not
        // the ones a LineIndex scan would produce (5, 7), so this fails if
        // the walk recomputes instead of reading the cache.
        arena.utf16_offsets = vec![(0, 0), (99, 100)];
        let subs = vec![Subscription {
            node_type: 2,
            tag_filter: vec![],
        }];
        let buf = walk_hast(&arena, &subs);
        assert_eq!(read_match_offsets(&buf, 0), (99, 100));
    }

    fn build_hast_with_elements(tags: &[&str]) -> Arena<Hast> {
        let mut b = ArenaBuilder::<Hast>::new(String::new());
        b.open_node(0); // HAST root
        for tag in tags {
            b.open_node(1); // HAST element
            let tag_ref = b.alloc_string(tag);
            let mut type_data = Vec::with_capacity(16);
            type_data.extend_from_slice(&tag_ref.offset.to_le_bytes());
            type_data.extend_from_slice(&tag_ref.len.to_le_bytes());
            type_data.extend_from_slice(&0u32.to_le_bytes()); // prop_count
            type_data.extend_from_slice(&0u32.to_le_bytes()); // pad
            b.set_data_current(&type_data);
            // text child
            b.open_node(2);
            let val_ref = b.alloc_string("hello");
            let mut td = [0u8; 8];
            td[0..4].copy_from_slice(&val_ref.offset.to_le_bytes());
            td[4..8].copy_from_slice(&val_ref.len.to_le_bytes());
            b.set_data_current(&td);
            b.close_node();
            b.close_node();
        }
        b.close_node();
        b.finish()
    }

    fn read_match_count(buf: &[u8]) -> u32 {
        u32::from_le_bytes(buf[0..4].try_into().unwrap())
    }

    fn read_match_sub_index(buf: &[u8], index: usize) -> u8 {
        buf[4 + index * 10 + 4]
    }

    #[test]
    fn walk_no_subscriptions() {
        let arena = build_hast_with_elements(&["div", "a", "p"]);
        let buf = walk_hast(&arena, &[]);
        assert_eq!(read_match_count(&buf), 0);
    }

    #[test]
    fn walk_match_all_elements() {
        let arena = build_hast_with_elements(&["div", "a", "p"]);
        let subs = vec![Subscription {
            node_type: 1,
            tag_filter: vec![],
        }];
        let buf = walk_hast(&arena, &subs);
        assert_eq!(read_match_count(&buf), 3);
    }

    #[test]
    fn walk_filter_by_tag() {
        let arena = build_hast_with_elements(&["div", "a", "p", "a", "img"]);
        let subs = vec![Subscription {
            node_type: 1,
            tag_filter: vec!["a".into(), "img".into()],
        }];
        let buf = walk_hast(&arena, &subs);
        assert_eq!(read_match_count(&buf), 3); // two <a> + one <img>
    }

    #[test]
    fn walk_multiple_subscriptions() {
        let arena = build_hast_with_elements(&["div", "a", "p"]);
        let subs = vec![
            Subscription {
                node_type: 1,
                tag_filter: vec!["a".into()],
            },
            Subscription {
                node_type: 2, // HAST_TEXT
                tag_filter: vec![],
            },
        ];
        let buf = walk_hast(&arena, &subs);
        // 1 <a> element + 3 text nodes = 4
        assert_eq!(read_match_count(&buf), 4);
        // First match: text inside div (sub_index=1)
        assert_eq!(read_match_sub_index(&buf, 0), 1);
        // Second match: <a> element (sub_index=0)
        assert_eq!(read_match_sub_index(&buf, 1), 0);
    }

    #[test]
    fn element_data_contains_tag_name() {
        let arena = build_hast_with_elements(&["a"]);
        let subs = vec![Subscription {
            node_type: 1,
            tag_filter: vec![],
        }];
        let buf = walk_hast(&arena, &subs);
        assert_eq!(read_match_count(&buf), 1);
        // Read data offset from index
        let data_offset = u32::from_le_bytes(buf[4 + 6..4 + 10].try_into().unwrap()) as usize;
        // Skip prelude:
        // [data_len=0: 4B][position: 24B][child_count=1: 4B][child_id: 4B][child_type: 1B] = 37B
        let tag_off = data_offset + 4 + 24 + 4 + 4 + 1;
        let tag_len = u16::from_le_bytes(buf[tag_off..tag_off + 2].try_into().unwrap()) as usize;
        assert_eq!(tag_len, 1); // "a"
        let tag = std::str::from_utf8(&buf[tag_off + 2..tag_off + 2 + tag_len]).unwrap();
        assert_eq!(tag, "a");
    }
}
