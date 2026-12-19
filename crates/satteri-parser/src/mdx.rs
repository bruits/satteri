mod js;
mod scan;
mod tag;

use oxc_allocator::Allocator;
use rustc_hash::FxHashMap;
use satteri_arena::{
    Document, DocumentBuilder, LineIndex, Mdast, NodePosition, StringRef, decode_string_ref_data,
};
use satteri_ast::mdast::{
    ExpressionData, MDX_ATTR_BOOLEAN_PROP, MDX_ATTR_EXPRESSION_PROP, MDX_ATTR_LITERAL_PROP,
    MDX_ATTR_SPREAD, MdastNodeType, encode_mdx_jsx_element_data,
};

use crate::Options;
use crate::block::mdx::ESM;
use crate::block::{Block, Blocks};

pub(crate) use js::{Esm, try_parse_esm, try_parse_expression_body, validate_expression_body};
pub(crate) use scan::{
    Columns, ContainerLineCheck, Containers, Scans, column_at, is_jsx_name_start, scan_mdx_esm,
    scan_mdx_expression_block, scan_mdx_expression_end, scan_mdx_inline_expression,
    scan_mdx_inline_expression_in_container, scan_mdx_inline_jsx, scan_mdx_jsx_block,
    scan_mdx_jsx_tag_end, scan_mdx_jsx_tag_end_in,
};
pub(crate) use tag::{
    JsxAttr, JsxTag, dedent_expression_continuation, parse_jsx_tag, validate_jsx_expressions,
};

const EXPLICIT_JSX: &[u8] = b"{\"_mdxExplicitJsx\":true}";

#[derive(Default)]
pub(crate) struct Mdx {
    pub(crate) errors: Vec<(usize, String)>,
    /// Tag pairing errors in document order, innermost first, ahead of parse errors at the same offset.
    pairing: Vec<(usize, String)>,
    /// Where pairing errors name a source position, filled in from one `LineIndex` once the document is done.
    locations: Vec<Location>,
    open: Vec<OpenTag>,
    names: String,
    pub(crate) allocator: Allocator,
    /// Outcomes of the scans over the inline text being parsed.
    pub(crate) scans: Scans,
    /// Inline tags come in source order, so each one's column counts on from the previous one's.
    pub(crate) columns: Columns,
    text: String,
    map: Vec<(u32, u32, u32)>,
}

/// A pairing error names `offset` as `line:col` at byte `at` of its message.
struct Location {
    error: u32,
    at: u32,
    offset: u32,
}

struct OpenTag {
    name: u32,
    offset: u32,
    /// Builder stack depth while the element is the current node.
    depth: u32,
    /// A misplaced closing tag already reported this element.
    reported: bool,
}

impl Mdx {
    #[inline(never)]
    pub(crate) fn reset(&mut self) {
        self.errors.clear();
        self.pairing.clear();
        self.locations.clear();
        self.open.clear();
        self.names.clear();
        self.columns = Columns::default();
    }

    pub(crate) fn has_open(&self) -> bool {
        !self.open.is_empty()
    }

    fn take_errors(&mut self, block_errors: &[(usize, String)]) -> Vec<(usize, String)> {
        if self.pairing.is_empty() && self.errors.is_empty() && block_errors.is_empty() {
            return Vec::new();
        }
        let mut all = std::mem::take(&mut self.pairing);
        if block_errors.is_empty() && self.errors.is_empty() {
            return all;
        }
        all.extend_from_slice(block_errors);
        all.append(&mut self.errors);
        all.sort_by_key(|&(offset, _)| offset);
        all
    }

    #[inline(never)]
    #[expect(clippy::too_many_lines, reason = "one arm per MDX block construct")]
    pub(crate) fn emit_block<'a>(
        &mut self,
        source: &'a str,
        blocks: &Blocks,
        block: &Block,
        b: &mut DocumentBuilder<'a, Mdast>,
    ) {
        let lines = block.lines(blocks);
        let (Some(first), Some(last)) = (lines.first(), lines.last()) else {
            return;
        };
        if block.tag == ESM {
            let mut end = last.end as usize;
            while end > first.start as usize && matches!(source.as_bytes()[end - 1], b'\n' | b'\r')
            {
                end -= 1;
            }
            let value = StringRef::new(first.start, end as u32 - first.start);
            b.add_leaf_with_position(
                MdastNodeType::MdxjsEsm as u8,
                position(first.start, end as u32),
                &ExpressionData { value }.to_bytes(),
            );
            return;
        }
        let mut text = std::mem::take(&mut self.text);
        let mut map = std::mem::take(&mut self.map);
        text.clear();
        map.clear();
        let pads = block.pads(blocks);
        let bytes = source.as_bytes();
        for (i, line) in lines.iter().enumerate() {
            let pad = pads
                .iter()
                .find(|&&(l, _)| l == block.first_line + i as u32)
                .map_or(0, |&(_, n)| n);
            map.push((text.len() as u32, line.start, u32::from(pad)));
            text.extend(std::iter::repeat_n(' ', pad as usize));
            text.push_str(&source[line.start as usize..line.end as usize]);
            if i + 1 < lines.len() {
                let le = line.end as usize;
                let eol = match bytes.get(le) {
                    Some(b'\r') if bytes.get(le + 1) == Some(&b'\n') => 2,
                    Some(b'\n' | b'\r') => 1,
                    _ => 0,
                };
                text.push_str(&source[le..le + eol]);
            }
        }
        let resolve = |s: usize| -> u32 {
            let i = map.partition_point(|m| m.0 as usize <= s).saturating_sub(1);
            let (line_start, src, pad) = map[i];
            let into = s as u32 - line_start;
            if into <= pad { src } else { src + into - pad }
        };
        let raw = text.trim_end();
        let col = block.aux as usize;
        let mut pos = 0;
        while pos < raw.len() {
            pos += raw.as_bytes()[pos..]
                .iter()
                .take_while(|&&c| c == b' ')
                .count();
            if pos >= raw.len() {
                break;
            }
            let rest = &raw.as_bytes()[pos..];
            if rest[0] == b'<' {
                let len = scan_mdx_jsx_tag_end(rest).unwrap_or(raw.len() - pos);
                let tag_raw = &raw[pos..pos + len];
                let tag = parse_jsx_tag(tag_raw, col, 0);
                validate_jsx_expressions(
                    tag_raw,
                    &tag.attrs,
                    |rel| resolve(pos + rel) as usize,
                    &mut self.allocator,
                    &mut self.errors,
                );
                let at = position(resolve(pos), resolve(pos + len));
                self.tag(b, &tag, at, true);
                pos += len;
            } else if rest[0] == b'{' {
                let len = scan_mdx_expression_end(rest, false)
                    .unwrap_or(raw.len() - pos)
                    .max(2);
                let inner = &raw[pos + 1..pos + len - 1];
                if let Some((offset, detail)) = validate_expression_body(inner, &mut self.allocator)
                {
                    self.errors.push((
                        resolve(pos + 1 + offset) as usize,
                        format!("Could not parse expression with oxc: {detail}"),
                    ));
                }
                let value = match dedent_expression_continuation(inner, col) {
                    std::borrow::Cow::Borrowed(v) if v.len() == inner.len() && map.len() == 1 => {
                        StringRef::new(resolve(pos + 1), v.len() as u32)
                    }
                    v => b.alloc_string(&v),
                };
                b.add_leaf_with_position(
                    MdastNodeType::MdxFlowExpression as u8,
                    position(resolve(pos), resolve(pos + len)),
                    &ExpressionData { value }.to_bytes(),
                );
                pos += len;
            } else {
                break;
            }
        }
        self.text = text;
        self.map = map;
    }

    pub(crate) fn tag(
        &mut self,
        b: &mut DocumentBuilder<'_, Mdast>,
        tag: &JsxTag<'_>,
        at: NodePosition,
        flow: bool,
    ) {
        if tag.closing {
            self.close(b, &tag.name, at);
            return;
        }
        let ty = if flow {
            MdastNodeType::MdxJsxFlowElement
        } else {
            MdastNodeType::MdxJsxTextElement
        };
        let data = encode_tag(tag, b);
        let id = if tag.self_closing {
            b.add_leaf_with_position(ty as u8, at, &data)
        } else {
            b.open_node_with_position(ty as u8, at, &data)
        };
        b.arena_mut().set_node_data(id, EXPLICIT_JSX.to_vec());
        if !tag.self_closing {
            self.open.push(OpenTag {
                name: self.names.len() as u32,
                offset: at.start_offset,
                depth: b.stack_depth() as u32,
                reported: false,
            });
            self.names.push_str(&tag.name);
        }
    }

    fn push_located(&mut self, start: usize, mut message: String, offset: u32, after: &str) {
        self.locations.push(Location {
            error: self.pairing.len() as u32,
            at: message.len() as u32,
            offset,
        });
        message.push_str(after);
        self.pairing.push((start, message));
    }

    #[inline(never)]
    fn locate(&mut self, source: &str) {
        let index = LineIndex::from_source(source);
        let mut cursor = index.cursor();
        // The cursor walks forward through the lines, so ascending offsets keep it one pass.
        self.locations.sort_by_key(|location| location.offset);
        for location in self.locations.drain(..) {
            let (line, col) = cursor.offset_to_line_col(location.offset.min(source.len() as u32));
            self.pairing[location.error as usize]
                .1
                .insert_str(location.at as usize, &format!("{line}:{col}"));
        }
    }

    fn close(&mut self, b: &mut DocumentBuilder<'_, Mdast>, name: &str, at: NodePosition) {
        let start = at.start_offset as usize;
        let Some(top) = self.open.last() else {
            self.orphan_close(start, name);
            return;
        };
        let open_name = &self.names[top.name as usize..];
        let current = top.depth as usize == b.stack_depth();
        let offset = top.offset;
        if open_name != name {
            let message = format!(
                "Unexpected closing tag `</{name}>`, expected corresponding closing tag for `<{open_name}>` ("
            );
            self.push_located(start, message, offset, ")");
        } else if !current {
            let kind = construct_name(b, b.stack_depth());
            let message = format!(
                "Expected the closing tag `</{name}>` either after the end of `{kind}` or another opening tag after the start of `{kind}` (`<{open_name}>` opened at "
            );
            self.push_located(start, message, offset, ")");
        }
        if !current && let Some(top) = self.open.last_mut() {
            top.reported = true;
        }
        if current {
            self.pop();
            let id = b.current_node_id();
            let node = *b.arena_ref().get_node(id);
            b.set_position_current(NodePosition {
                end_offset: at.end_offset,
                ..NodePosition::from_node(&node)
            });
            b.close_node();
        }
    }

    pub(crate) fn orphan_close(&mut self, start: usize, name: &str) {
        self.pairing.push((
            start,
            format!("Unexpected closing tag `</{name}>`, expected an open tag first"),
        ));
    }

    fn pop(&mut self) {
        if let Some(top) = self.open.pop() {
            self.names.truncate(top.name as usize);
        }
    }

    #[inline(never)]
    pub(crate) fn drain(&mut self, b: &mut DocumentBuilder<'_, Mdast>) {
        let mut depth = b.stack_depth();
        for open in self.open.iter().rev() {
            if open.depth as usize != depth {
                break;
            }
            depth -= 1;
        }
        let kind = construct_name(b, depth);
        while let Some(top) = self.open.last()
            && top.depth as usize > depth
        {
            if !top.reported {
                let offset = top.offset;
                let name = &self.names[top.name as usize..];
                let message = format!("Expected a closing tag for `<{name}>` (");
                self.push_located(
                    offset as usize,
                    message,
                    offset,
                    &format!(") before the end of `{kind}`"),
                );
            }
            self.pop();
            b.close_node();
        }
    }

    #[inline(never)]
    pub(crate) fn finish(&mut self, source: &str, b: &mut DocumentBuilder<'_, Mdast>) {
        while let Some(top) = self.open.last() {
            let (offset, depth) = (top.offset, top.depth as usize);
            if !top.reported {
                let name = &self.names[top.name as usize..];
                let message = format!("Expected a closing tag for `<{name}>` (");
                self.push_located(offset as usize, message, offset, ")");
            }
            if depth == b.stack_depth() {
                b.close_node();
            }
            self.pop();
        }
        if !self.locations.is_empty() {
            self.locate(source);
        }
    }
}

fn position(start: u32, end: u32) -> NodePosition {
    NodePosition {
        start_offset: start,
        end_offset: end,
        ..NodePosition::default()
    }
}

/// mdx-js names constructs by their micromark token type.
fn construct_name(b: &DocumentBuilder<'_, Mdast>, depth: usize) -> &'static str {
    let Some(id) = depth.checked_sub(1).and_then(|d| b.stack_node_id(d)) else {
        return "document";
    };
    match MdastNodeType::from_u8(b.arena_ref().get_node(id).node_type) {
        Some(MdastNodeType::Blockquote) => "blockQuote",
        Some(MdastNodeType::ListItem) => "listItem",
        Some(MdastNodeType::Paragraph) => "paragraph",
        Some(MdastNodeType::Heading) => "heading",
        Some(MdastNodeType::Emphasis) => "emphasis",
        Some(MdastNodeType::Strong) => "strong",
        Some(MdastNodeType::Delete) => "strikethrough",
        Some(MdastNodeType::Link | MdastNodeType::LinkReference) => "link",
        Some(MdastNodeType::TableCell) => "tableCell",
        Some(MdastNodeType::FootnoteDefinition) => "gfmFootnoteDefinition",
        Some(MdastNodeType::ContainerDirective) => "directiveContainer",
        Some(t) => t.name(),
        None => "node",
    }
}

fn encode_tag(tag: &JsxTag<'_>, b: &mut DocumentBuilder<'_, Mdast>) -> Vec<u8> {
    let name = if tag.name.is_empty() {
        StringRef::empty()
    } else {
        b.alloc_string(&tag.name)
    };
    let attrs: Vec<(u8, StringRef, StringRef)> = tag
        .attrs
        .iter()
        .map(|attr| match attr {
            JsxAttr::Boolean(n) => (MDX_ATTR_BOOLEAN_PROP, b.alloc_string(n), StringRef::empty()),
            JsxAttr::Literal(n, v) => (MDX_ATTR_LITERAL_PROP, b.alloc_string(n), b.alloc_string(v)),
            JsxAttr::Expression(n, v, _, _) => (
                MDX_ATTR_EXPRESSION_PROP,
                b.alloc_string(n),
                b.alloc_string(v),
            ),
            JsxAttr::Spread(v, _, _) => (MDX_ATTR_SPREAD, StringRef::empty(), b.alloc_string(v)),
        })
        .collect();
    encode_mdx_jsx_element_data(name, &attrs, true)
}

/// MDX keeps a heading's trailing `{...}` as an expression when it parses as one.
pub(crate) fn is_expression(body: &str) -> bool {
    try_parse_expression_body(body, &mut Allocator::default()).is_none()
}

#[inline(never)]
pub(crate) fn finish_document(
    document: &mut Document<'_, Mdast>,
    options: Options,
    mdx: &mut Mdx,
    block_errors: &[(usize, String)],
) -> Vec<(usize, String)> {
    document.mdx = true;
    if memchr::memchr2(b'<', b'{', document.source().as_bytes()).is_some() {
        mark_and_unravel(document, options.contains(Options::ENABLE_BREAKS));
    }
    mdx.take_errors(block_errors)
}

/// mdx-js unravels a paragraph that holds only JSX, expressions and whitespace.
pub(crate) fn mark_and_unravel(arena: &mut Document<'_, Mdast>, soft_break_is_hard: bool) {
    let len = arena.len() as u32;
    let has_inline_mdx = (0..len).any(|id| {
        matches!(
            MdastNodeType::from_u8(arena.get_node(id).node_type),
            Some(MdastNodeType::MdxJsxTextElement | MdastNodeType::MdxTextExpression),
        )
    });
    if !has_inline_mdx {
        return;
    }
    let whitespace_text = |arena: &Document<'_, Mdast>, id: u32| {
        let data = arena.get_type_data(id);
        data.is_empty()
            || arena
                .get_str(decode_string_ref_data(data))
                .chars()
                .all(|c| c.is_ascii_whitespace())
    };
    let mut promotions: FxHashMap<u32, Vec<u32>> = FxHashMap::default();
    let mut parents = Vec::new();
    for id in 0..len {
        if arena.get_node(id).node_type != MdastNodeType::Paragraph as u8 {
            continue;
        }
        let children = arena.get_children(id).to_vec();
        if children.is_empty() {
            continue;
        }
        let mut has_mdx = false;
        let all_mdx = children.iter().all(|&child| {
            let node = arena.get_node(child);
            match MdastNodeType::from_u8(node.node_type) {
                Some(MdastNodeType::MdxJsxTextElement | MdastNodeType::MdxTextExpression) => {
                    has_mdx = true;
                    true
                }
                Some(MdastNodeType::Text) => whitespace_text(arena, child),
                // A converted soft break stands in for the `\n` text mdx-js unravels across.
                Some(MdastNodeType::Break) => {
                    soft_break_is_hard
                        && matches!(
                            arena.source().as_bytes().get(node.start_offset as usize),
                            Some(b'\n' | b'\r')
                        )
                }
                _ => false,
            }
        });
        if !all_mdx || !has_mdx {
            continue;
        }
        let mut promoted = Vec::with_capacity(children.len());
        for &child in &children {
            match MdastNodeType::from_u8(arena.get_node(child).node_type) {
                Some(MdastNodeType::MdxJsxTextElement) => {
                    arena.set_node_type(child, MdastNodeType::MdxJsxFlowElement as u8);
                    promoted.push(child);
                }
                Some(MdastNodeType::MdxTextExpression) => {
                    arena.set_node_type(child, MdastNodeType::MdxFlowExpression as u8);
                    promoted.push(child);
                }
                Some(MdastNodeType::Text) if whitespace_text(arena, child) => {}
                Some(MdastNodeType::Break) => {}
                _ => promoted.push(child),
            }
        }
        parents.push(arena.get_node(id).parent);
        promotions.insert(id, promoted);
    }
    parents.sort_unstable();
    parents.dedup();
    let mut unravelled = Vec::new();
    for parent in parents {
        unravelled.clear();
        for &child in arena.get_children(parent) {
            match promotions.get(&child) {
                Some(promoted) => unravelled.extend_from_slice(promoted),
                None => unravelled.push(child),
            }
        }
        arena.set_children(parent, &unravelled);
    }
}
