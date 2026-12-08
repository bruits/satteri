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

/// SVG elements whose children are parsed as HTML.
pub(crate) fn is_svg_html_integration_point(tag: &str) -> bool {
    matches!(tag, "foreignObject" | "desc" | "title")
}

/// Whether `node_id` is a `<template>`'s content: a root that is the template element's last child.
#[must_use]
pub fn is_template_content(
    arena: &satteri_arena::Arena<satteri_arena::Hast>,
    node_id: u32,
) -> bool {
    if node_id == 0 || arena.get_node(node_id).node_type != HastNodeType::Root as u8 {
        return false;
    }
    let parent = arena.get_node(node_id).parent;
    let data = arena.get_type_data(parent);
    arena.get_node(parent).node_type == HastNodeType::Element as u8
        && data.len() >= 16
        && arena.get_str(codec::decode_element_tag(data)) == "template"
        && arena.get_children(parent).last() == Some(&node_id)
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
