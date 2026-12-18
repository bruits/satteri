//! HAST-specific node types, codecs, and rendering.

pub mod codec;
pub mod escape;
#[cfg(feature = "from-html")]
pub mod from_html;
pub(crate) mod generated;
pub mod node;
pub mod properties;
pub mod render;

pub use crate::convert::{
    Backref, ConvertOptions, mdast_arena_to_hast_arena, mdast_arena_to_hast_arena_into,
    mdast_arena_to_hast_arena_with_options,
};
#[cfg(feature = "from-html")]
pub use from_html::{
    HtmlSpace, html_fragment_to_hast_arena, html_fragment_to_wrap_arena, html_to_hast_arena,
    raw_to_hast_arena,
};
pub use node::HastNodeType;
pub use render::{
    RenderOptions, hast_arena_to_html, is_void_element, join_token_list, render_node,
    render_node_with_options,
};
use satteri_arena::{ArenaKind, Document, Hast};

/// SVG elements whose children are parsed as HTML.
pub(crate) fn is_svg_html_integration_point(tag: &str) -> bool {
    matches!(tag, "foreignObject" | "desc" | "title")
}

#[must_use]
pub fn is_template<K: ArenaKind>(doc: &Document<'_, K>, node_id: u32) -> bool {
    let Some(node) = doc.nodes.get(node_id as usize) else {
        return false;
    };
    if K::KIND_TAG != Hast::KIND_TAG || node.node_type != HastNodeType::Element as u8 {
        return false;
    }
    let data = doc.get_type_data(node_id);
    data.len() >= 16 && doc.get_str(codec::decode_element_tag(data)) == "template"
}

/// The tag name of a HAST element, or `None` when the node is not an element.
#[must_use]
pub fn element_tag_name<'d>(doc: &'d Document<'_, Hast>, node_id: u32) -> Option<&'d str> {
    let node = doc.nodes.get(node_id as usize)?;
    if node.node_type != HastNodeType::Element as u8 {
        return None;
    }
    let data = doc.get_type_data(node_id);
    // An element without the 16-byte header materializes with an empty tag name in JS.
    Some(if data.len() >= 16 {
        doc.get_str(codec::decode_element_tag(data))
    } else {
        ""
    })
}

/// The root holding a `<template>`'s content, stored as the element's last child.
#[must_use]
pub fn template_content<K: ArenaKind>(doc: &Document<'_, K>, element: u32) -> Option<u32> {
    let node = doc.nodes.get(element as usize)?;
    if K::KIND_TAG != Hast::KIND_TAG || node.node_type != HastNodeType::Element as u8 {
        return None;
    }
    let &last = doc.get_children(element).last()?;
    // The cheap last-child check runs first: the walk asks this of every child it sends.
    if doc.get_node(last).node_type != HastNodeType::Root as u8 {
        return None;
    }
    is_template(doc, element).then_some(last)
}

#[must_use]
pub fn is_template_content<K: ArenaKind>(doc: &Document<'_, K>, node_id: u32) -> bool {
    let node = doc.get_node(node_id);
    node.node_type == HastNodeType::Root as u8
        && template_content(doc, node.parent) == Some(node_id)
}

/// Collect concatenated text content from a HAST arena.
///
/// Mirrors `hast-util-to-string`: text nodes contribute their value,
/// other nodes recurse into children, and a `<template>`'s content is left out.
pub fn text_content(arena: &satteri_arena::Arena<satteri_arena::Hast>, node_id: u32) -> String {
    crate::text_content::text_content_skipping(
        arena,
        node_id,
        |nt| match HastNodeType::from_u8(nt) {
            Some(
                HastNodeType::Text
                | HastNodeType::MdxFlowExpression
                | HastNodeType::MdxTextExpression,
            ) => Some(0),
            _ => None,
        },
        is_template_content,
    )
}

#[cfg(test)]
mod tests {
    use satteri_arena::ArenaBuilder;

    use super::*;

    #[test]
    fn element_tag_name_reads_elements_only() {
        let mut b = ArenaBuilder::<Hast>::new(String::new());
        b.open_node(HastNodeType::Root as u8);
        b.open_node(HastNodeType::Element as u8);
        let tag = b.alloc_string("my-élément");
        b.set_data_current(&codec::encode_element_data(tag, &[]));
        b.open_node(HastNodeType::Text as u8);
        let value = b.alloc_string("hello");
        b.set_data_current(&codec::encode_text_data(value));
        b.close_node();
        b.close_node();
        b.close_node();
        let arena = b.finish();

        assert_eq!(element_tag_name(&arena, 1), Some("my-élément"));
        assert_eq!(element_tag_name(&arena, 0), None);
        assert_eq!(element_tag_name(&arena, 2), None);
        // An id past the arena (a stale or foreign id) must not panic across the binding.
        assert_eq!(element_tag_name(&arena, 3), None);
    }
}
