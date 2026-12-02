#![allow(dead_code)]

use std::fmt::Write as _;

use satteri_arena::{Document, Mdast, StringRef};
use satteri_ast::mdast::MdastNodeType;
use satteri_ast::walk::{Subscription, walk_mdast};

pub const GFM: u32 = (1 << 1) | (1 << 2) | (1 << 3) | (1 << 4) | (1 << 11);
pub const COMMONMARK: u32 = 0;

pub fn old_parse(src: &str, options: u32) -> Document<'_, Mdast> {
    let opts = satteri_pulldown_cmark::Options::from_bits_truncate(options);
    satteri_pulldown_cmark::document::parse(src, opts, false).0
}

pub fn old_parse_reusing<'a>(
    src: &'a str,
    options: u32,
    storage: Option<Document<'static, Mdast>>,
) -> Document<'a, Mdast> {
    let opts = satteri_pulldown_cmark::Options::from_bits_truncate(options);
    satteri_pulldown_cmark::document::parse_reusing(src, opts, false, storage).0
}

pub fn new_parse(src: &str, options: u32) -> Document<'_, Mdast> {
    satteri_parser::parse(src, options, None)
}

pub fn old_parse_positions(src: &str, options: u32) -> Document<'_, Mdast> {
    let opts = satteri_pulldown_cmark::Options::from_bits_truncate(options);
    satteri_pulldown_cmark::document::parse(src, opts, true).0
}

pub fn new_parse_positions(src: &str, options: u32) -> Document<'_, Mdast> {
    satteri_parser::parse_with_positions(src, options, true, None)
}

pub type Errors = Vec<(usize, String)>;

pub fn old_parse_errors(src: &str, options: u32, positions: bool) -> (Document<'_, Mdast>, Errors) {
    let opts = satteri_pulldown_cmark::Options::from_bits_truncate(options);
    satteri_pulldown_cmark::document::parse(src, opts, positions)
}

pub fn new_parse_errors(src: &str, options: u32, positions: bool) -> (Document<'_, Mdast>, Errors) {
    satteri_parser::parse_with_errors(src, options, positions, None)
}

pub fn html(doc: &Document<'_, Mdast>) -> String {
    satteri_ast::mdast_to_html(doc)
}

const INLINE_PARENTS: [u8; 3] = [1, 2, 23];

fn preorder_types(doc: &Document<'_, Mdast>) -> Vec<(u8, bool)> {
    let mut out = Vec::new();
    let mut stack = vec![(0u32, false)];
    while let Some((id, inline)) = stack.pop() {
        let t = doc.get_node(id).node_type;
        out.push((t, inline));
        let child_inline = inline || INLINE_PARENTS.contains(&t);
        stack.extend(
            doc.get_children(id)
                .iter()
                .rev()
                .map(|&c| (c, child_inline)),
        );
    }
    out
}

pub fn canonical_blocks(doc: Document<'_, Mdast>, keep_positions: bool) -> Vec<Vec<u8>> {
    let types = preorder_types(&doc);
    let blobs = canonical(doc, keep_positions);
    types
        .iter()
        .zip(blobs)
        .filter(|((_, inline), _)| !inline)
        .map(|((t, _), mut blob)| {
            let data_len = u32::from_le_bytes(blob[0..4].try_into().unwrap()) as usize;
            if INLINE_PARENTS.contains(t) {
                blob.truncate(4 + data_len + 24);
            }
            blob
        })
        .collect()
}

pub fn canonical(doc: Document<'_, Mdast>, keep_positions: bool) -> Vec<Vec<u8>> {
    let arena = doc.into_owned();
    let subs: Vec<Subscription> = (0..=255u8)
        .map(|node_type| Subscription {
            node_type,
            tag_filter: Vec::new(),
        })
        .collect();
    let wire = walk_mdast(&arena, &subs);
    let count = u32::from_le_bytes(wire[0..4].try_into().unwrap()) as usize;
    let offset_at = |i: usize| {
        let base = 4 + i * 10 + 6;
        u32::from_le_bytes(wire[base..base + 4].try_into().unwrap()) as usize
    };
    (0..count)
        .map(|i| {
            let start = offset_at(i);
            let end = if i + 1 < count {
                offset_at(i + 1)
            } else {
                wire.len()
            };
            let mut blob = wire[start..end].to_vec();
            let data_len = u32::from_le_bytes(blob[0..4].try_into().unwrap()) as usize;
            let pos = 4 + data_len;
            if !keep_positions {
                blob[pos..pos + 24].fill(0);
            }
            let children =
                u32::from_le_bytes(blob[pos + 24..pos + 28].try_into().unwrap()) as usize;
            blob[pos + 28..pos + 28 + children * 4].fill(0);
            blob
        })
        .collect()
}

fn type_name(t: u8) -> String {
    MdastNodeType::from_u8(t).map_or_else(|| format!("type{t}"), |t| t.name().to_string())
}

fn sref(data: &[u8], at: usize) -> StringRef {
    if data.len() >= at + 8 {
        StringRef::from_bytes(&data[at..at + 8])
    } else {
        StringRef::empty()
    }
}

pub fn readable(doc: &Document<'_, Mdast>) -> String {
    let mut out = String::new();
    if !doc.is_empty() {
        write_node(doc, 0, 0, &mut out);
    }
    out
}

fn write_node(doc: &Document<'_, Mdast>, id: u32, depth: usize, out: &mut String) {
    let node = doc.get_node(id);
    let data = doc.get_type_data(id);
    let s = |at: usize| format!("{:?}", doc.get_str(sref(data, at)));
    let detail = match node.node_type {
        7 | 10 | 13 | 25 | 26 | 28 => s(0),
        2 => format!("depth={}", data.first().copied().unwrap_or(0)),
        8 => format!(
            "lang={} meta={} value={} fence={}",
            s(0),
            s(8),
            s(16),
            data.get(24).copied().unwrap_or(0)
        ),
        15 => format!("url={} title={}", s(0), s(8)),
        16 => format!("url={} alt={} title={}", s(0), s(8), s(16)),
        5 => format!(
            "start={} ordered={} spread={}",
            u32::from_le_bytes(data[0..4].try_into().unwrap()),
            data[4],
            data[5]
        ),
        6 => format!("checked={} spread={}", data[0], data[1]),
        9 => format!("url={} title={} id={} label={}", s(0), s(8), s(16), s(24)),
        17 | 20 => format!(
            "id={} label={} kind={}",
            s(0),
            s(8),
            data.get(16).copied().unwrap_or(0)
        ),
        18 => format!(
            "id={} label={} kind={} alt={}",
            s(0),
            s(8),
            data.get(16).copied().unwrap_or(0),
            s(20)
        ),
        19 => format!("id={} label={}", s(0), s(8)),
        21 => format!("align={:?}", &data[4.min(data.len())..]),
        _ if is_jsx(node.node_type) => jsx_detail(doc, data),
        _ if is_expression(node.node_type) => s(0),
        _ if data.is_empty() => String::new(),
        _ => format!("data={data:?}"),
    };
    let node_data = doc
        .get_node_data(id)
        .map(|d| format!(" {}", String::from_utf8_lossy(d)))
        .unwrap_or_default();
    let _ = writeln!(
        out,
        "{}{} [{}..{}] {}{}",
        "  ".repeat(depth),
        type_name(node.node_type),
        node.start_offset,
        node.end_offset,
        detail,
        node_data
    );
    for &child in doc.get_children(id) {
        write_node(doc, child, depth + 1, out);
    }
}

pub fn is_jsx(t: u8) -> bool {
    matches!(
        MdastNodeType::from_u8(t),
        Some(MdastNodeType::MdxJsxFlowElement | MdastNodeType::MdxJsxTextElement)
    )
}

pub fn is_expression(t: u8) -> bool {
    matches!(
        MdastNodeType::from_u8(t),
        Some(
            MdastNodeType::MdxFlowExpression
                | MdastNodeType::MdxTextExpression
                | MdastNodeType::MdxjsEsm
        )
    )
}

/// Name and `(kind, name, value)` attributes of a JSX element.
pub fn jsx_parts(doc: &Document<'_, Mdast>, data: &[u8]) -> (String, Vec<(u8, String, String)>) {
    let name = doc.get_str(sref(data, 0)).to_string();
    let count = u32::from_le_bytes(data[8..12].try_into().unwrap()) as usize;
    let attrs = (0..count)
        .map(|i| {
            let base = 16 + i * 20;
            (
                data[base],
                doc.get_str(sref(data, base + 4)).to_string(),
                doc.get_str(sref(data, base + 12)).to_string(),
            )
        })
        .collect();
    (name, attrs)
}

fn jsx_detail(doc: &Document<'_, Mdast>, data: &[u8]) -> String {
    let (name, attrs) = jsx_parts(doc, data);
    format!("name={name:?} attrs={attrs:?}")
}
