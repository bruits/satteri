//! Parse an HTML string into a HAST arena. Feature-gated behind `from-html`.
//!
//! html5ever's tree builder needs random-access mutation (foster parenting,
//! reparenting, insert-before-sibling), which the append-only `ArenaBuilder`
//! cannot offer, so parsing goes through a flat, index-addressed `Vec<Node>`
//! that is then emitted into the builder in document order.

use std::cell::{Cell, Ref, RefCell};
use std::collections::{HashMap, HashSet};
use std::ops::Range;

use html5ever::buffer_queue::BufferQueue;
use html5ever::interface::{ElementFlags, NodeOrText, QuirksMode, TreeSink};
use html5ever::tendril::{StrTendril, TendrilSink};
use html5ever::tokenizer::{TagKind, Token, TokenSink, TokenSinkResult, Tokenizer};
use html5ever::tree_builder::TreeBuilder;
use html5ever::{
    Attribute, LocalName, Namespace, ParseOpts, QualName, parse_document, parse_fragment,
    tree_builder::TreeBuilderOpts,
};
use satteri_arena::{Arena, ArenaBuilder, Hast, NodePosition, StringRef};
use satteri_property_info::{PropKind, find_property};

use crate::hast::codec::{
    decode_element_prop, decode_element_prop_count, decode_element_tag, decode_text_data,
    encode_element_data,
};
use crate::hast::properties::trim_js_whitespace;
use crate::hast::render::{RenderOptions, is_void_element, render_node_inner};
use crate::hast::{HastNodeType, is_svg_html_integration_point};
#[cfg(feature = "mdx")]
use crate::mdast::codec::{
    decode_mdx_jsx_attr, decode_mdx_jsx_attr_count, decode_mdx_jsx_element_name,
    decode_mdx_jsx_explicit, encode_mdx_jsx_element_data,
};
use crate::shared::{
    PROP_BOOL_TRUE, PROP_COMMA_SEP, PROP_COMMA_SEP_NUM, PROP_INT, PROP_SPACE_SEP, PROP_STRING,
};

const HTML_NAMESPACE: &str = "http://www.w3.org/1999/xhtml";
const SVG_NAMESPACE: &str = "http://www.w3.org/2000/svg";
const MATHML_NAMESPACE: &str = "http://www.w3.org/1998/Math/MathML";

/// The namespace HTML content is parsed in; for a fragment, that of its own
/// top-level content.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum HtmlSpace {
    #[default]
    Html,
    Svg,
    MathMl,
}

impl HtmlSpace {
    fn is_svg(self) -> bool {
        self == HtmlSpace::Svg
    }

    /// The space of an arena element named `tag` whose parent sits in `self`.
    /// The arena records no namespace, so, as in the serializer, the name
    /// `svg` is what opens SVG content.
    fn of_arena_element(self, tag: &str) -> HtmlSpace {
        if self.is_svg() || tag == "svg" {
            HtmlSpace::Svg
        } else if self == HtmlSpace::MathMl || tag == "math" {
            HtmlSpace::MathMl
        } else {
            HtmlSpace::Html
        }
    }

    /// The space for the content of an element named `tag` that itself sits
    /// in `self`: an HTML integration point parses its content as HTML.
    fn inside(self, tag: &str) -> HtmlSpace {
        if self.is_svg() && !is_svg_html_integration_point(tag) {
            HtmlSpace::Svg
        } else if self == HtmlSpace::MathMl && matches!(tag, "mi" | "mo" | "mn" | "ms" | "mtext") {
            HtmlSpace::Html
        } else if self == HtmlSpace::MathMl {
            HtmlSpace::MathMl
        } else {
            HtmlSpace::Html
        }
    }

    /// `<template>` is the most permissive insertion mode, so table parts survive outside a table.
    fn context_element(self) -> QualName {
        match self {
            HtmlSpace::Html => QualName::new(
                None,
                Namespace::from(HTML_NAMESPACE),
                LocalName::from("template"),
            ),
            HtmlSpace::Svg => {
                QualName::new(None, Namespace::from(SVG_NAMESPACE), LocalName::from("svg"))
            }
            HtmlSpace::MathMl => QualName::new(
                None,
                Namespace::from(MATHML_NAMESPACE),
                LocalName::from("math"),
            ),
        }
    }
}

/// Handles are indices into `HtmlSink::nodes`; the document is always index 0.
struct Node {
    parent: Option<usize>,
    children: Vec<usize>,
    data: NodeData,
    /// Original opening token that created this handle, retained through parser moves.
    origin: Option<u32>,
    position_origin: Option<u32>,
    /// Serialized bytes that produced this node, including any coalesced text.
    span: Option<Range<usize>>,
}

enum NodeData {
    Document,
    Doctype,
    Text {
        contents: StrTendril,
    },
    Comment {
        contents: StrTendril,
    },
    ProcessingInstruction,
    /// Placeholder for the preserved MDX node `stitches[index]` during the
    /// raw-HTML reparse.
    Stitch(usize),
    Element {
        name: QualName,
        attrs: Vec<Attribute>,
        template_contents: Option<usize>,
    },
}

/// Interior mutability because every `TreeSink` method takes `&self`.
struct HtmlSink {
    nodes: RefCell<Vec<Node>>,
    quirks_mode: Cell<QuirksMode>,
    stitch: Option<StitchRecognizer>,
    token_span: Cell<Option<(usize, usize)>>,
}

impl HtmlSink {
    fn new(stitch: Option<StitchRecognizer>) -> Self {
        HtmlSink {
            nodes: RefCell::new(vec![Node {
                parent: None,
                children: Vec::new(),
                data: NodeData::Document,
                origin: None,
                position_origin: None,
                span: None,
            }]),
            quirks_mode: Cell::new(QuirksMode::NoQuirks),
            stitch,
            token_span: Cell::new(None),
        }
    }
}

/// Claims the reparse's own MDX placeholder comments as the tree builder
/// creates them. The marker prefix embeds a per-reparse random nonce, so
/// document content cannot forge one. A marker the parser swallowed as text
/// (unclosed raw-text element, split tag, unterminated comment) is never
/// claimed; [`Self::leaked_markers`] reports those for scrubbing.
struct StitchRecognizer {
    prefix: String,
    claimed: RefCell<Vec<bool>>,
}

impl StitchRecognizer {
    fn new(prefix: String, count: usize) -> Self {
        StitchRecognizer {
            prefix,
            claimed: RefCell::new(vec![false; count]),
        }
    }

    fn claim(&self, contents: &str) -> Option<usize> {
        let index: usize = contents.strip_prefix(self.prefix.as_str())?.parse().ok()?;
        let mut claimed = self.claimed.borrow_mut();
        if index < claimed.len() && !claimed[index] {
            claimed[index] = true;
            Some(index)
        } else {
            None
        }
    }

    /// Markers of stitches that were never claimed during the parse.
    fn leaked_markers(self) -> Vec<String> {
        let claimed = self.claimed.into_inner();
        claimed
            .iter()
            .enumerate()
            .filter(|&(_, &was_claimed)| !was_claimed)
            .map(|(index, _)| format!("{}{}", self.prefix, index))
            .collect()
    }
}

/// Marker prefix carrying a 128-bit nonce. `RandomState` supplies OS entropy
/// without a new dependency.
fn stitch_prefix() -> String {
    use std::hash::{BuildHasher, Hasher};
    let entropy = std::collections::hash_map::RandomState::new();
    let mut lo = entropy.build_hasher();
    lo.write_u64(0);
    let mut hi = entropy.build_hasher();
    hi.write_u64(1);
    format!("satteri:stitch:{:016x}{:016x}:", hi.finish(), lo.finish())
}

fn new_node(nodes: &mut Vec<Node>, data: NodeData) -> usize {
    let id = nodes.len();
    nodes.push(Node {
        parent: None,
        children: Vec::new(),
        data,
        origin: None,
        position_origin: None,
        span: None,
    });
    id
}

fn parent_and_index(nodes: &[Node], target: usize) -> Option<(usize, usize)> {
    let parent = nodes[target].parent?;
    let index = nodes[parent]
        .children
        .iter()
        .position(|&child| child == target)
        .expect("node has a parent but is missing from its children");
    Some((parent, index))
}

fn detach(nodes: &mut [Node], target: usize) {
    if let Some((parent, index)) = parent_and_index(nodes, target) {
        nodes[parent].children.remove(index);
        nodes[target].parent = None;
    }
}

fn append_node(nodes: &mut [Node], parent: usize, child: usize) {
    debug_assert!(
        nodes[child].parent.is_none(),
        "append_node on a node with a parent"
    );
    nodes[child].parent = Some(parent);
    nodes[parent].children.push(child);
}

/// The tree builder expects adjacent text to coalesce into a single node.
fn push_text(nodes: &mut [Node], target: usize, text: &str, span: Option<(usize, usize)>) -> bool {
    if let NodeData::Text { contents } = &mut nodes[target].data {
        contents.push_slice(text);
        if let (Some(existing), Some((start, end))) = (&mut nodes[target].span, span) {
            existing.start = existing.start.min(start);
            existing.end = existing.end.max(end);
        }
        true
    } else {
        false
    }
}

impl TreeSink for HtmlSink {
    type Handle = usize;
    type Output = Self;
    type ElemName<'a> = Ref<'a, QualName>;

    fn finish(self) -> Self {
        self
    }

    fn parse_error(&self, _msg: std::borrow::Cow<'static, str>) {}

    fn get_document(&self) -> usize {
        0
    }

    fn elem_name<'a>(&'a self, target: &'a usize) -> Ref<'a, QualName> {
        Ref::map(self.nodes.borrow(), |nodes| match &nodes[*target].data {
            NodeData::Element { name, .. } => name,
            _ => panic!("elem_name called on a non-element node"),
        })
    }

    fn create_element(&self, name: QualName, attrs: Vec<Attribute>, flags: ElementFlags) -> usize {
        let mut nodes = self.nodes.borrow_mut();
        let template_contents = flags
            .template
            .then(|| new_node(&mut nodes, NodeData::Document));
        new_node(
            &mut nodes,
            NodeData::Element {
                name,
                attrs,
                template_contents,
            },
        )
    }

    fn create_comment(&self, text: StrTendril) -> usize {
        if let Some(index) = self.stitch.as_ref().and_then(|s| s.claim(&text)) {
            return new_node(&mut self.nodes.borrow_mut(), NodeData::Stitch(index));
        }
        new_node(
            &mut self.nodes.borrow_mut(),
            NodeData::Comment { contents: text },
        )
    }

    fn create_pi(&self, _target: StrTendril, _data: StrTendril) -> usize {
        new_node(
            &mut self.nodes.borrow_mut(),
            NodeData::ProcessingInstruction,
        )
    }

    fn append(&self, parent: &usize, child: NodeOrText<usize>) {
        let mut nodes = self.nodes.borrow_mut();
        let parent = *parent;
        if let NodeOrText::AppendText(text) = &child
            && let Some(&last) = nodes[parent].children.last()
            && push_text(&mut nodes, last, text, self.token_span.get())
        {
            return;
        }
        let child = match child {
            NodeOrText::AppendText(text) => new_node(&mut nodes, NodeData::Text { contents: text }),
            NodeOrText::AppendNode(node) => node,
        };
        append_node(&mut nodes, parent, child);
    }

    fn append_before_sibling(&self, sibling: &usize, child: NodeOrText<usize>) {
        let mut nodes = self.nodes.borrow_mut();
        let sibling = *sibling;
        let (parent, index) =
            parent_and_index(&nodes, sibling).expect("append_before_sibling on a parentless node");

        let child = match (child, index) {
            (NodeOrText::AppendText(text), 0) => {
                new_node(&mut nodes, NodeData::Text { contents: text })
            }
            (NodeOrText::AppendText(text), index) => {
                let prev = nodes[parent].children[index - 1];
                if push_text(&mut nodes, prev, &text, self.token_span.get()) {
                    return;
                }
                new_node(&mut nodes, NodeData::Text { contents: text })
            }
            (NodeOrText::AppendNode(node), _) => node,
        };

        // The node may still be attached elsewhere (adoption agency), so detach
        // first, then recompute the sibling's index in case removal shifted it.
        detach(&mut nodes, child);
        let (parent, index) =
            parent_and_index(&nodes, sibling).expect("sibling lost its parent during insertion");
        nodes[child].parent = Some(parent);
        nodes[parent].children.insert(index, child);
    }

    fn append_based_on_parent_node(
        &self,
        element: &usize,
        prev_element: &usize,
        child: NodeOrText<usize>,
    ) {
        let has_parent = self.nodes.borrow()[*element].parent.is_some();
        if has_parent {
            self.append_before_sibling(element, child);
        } else {
            self.append(prev_element, child);
        }
    }

    fn append_doctype_to_document(
        &self,
        _name: StrTendril,
        _public_id: StrTendril,
        _system_id: StrTendril,
    ) {
        let mut nodes = self.nodes.borrow_mut();
        let doctype = new_node(&mut nodes, NodeData::Doctype);
        append_node(&mut nodes, 0, doctype);
    }

    fn get_template_contents(&self, target: &usize) -> usize {
        match &self.nodes.borrow()[*target].data {
            NodeData::Element {
                template_contents: Some(contents),
                ..
            } => *contents,
            _ => panic!("get_template_contents called on a non-template element"),
        }
    }

    fn same_node(&self, x: &usize, y: &usize) -> bool {
        x == y
    }

    fn set_quirks_mode(&self, mode: QuirksMode) {
        self.quirks_mode.set(mode);
    }

    fn add_attrs_if_missing(&self, target: &usize, attrs: Vec<Attribute>) {
        let mut nodes = self.nodes.borrow_mut();
        if let NodeData::Element {
            attrs: existing, ..
        } = &mut nodes[*target].data
        {
            for attr in attrs {
                if !existing.iter().any(|present| present.name == attr.name) {
                    existing.push(attr);
                }
            }
        }
    }

    fn remove_from_parent(&self, target: &usize) {
        detach(&mut self.nodes.borrow_mut(), *target);
    }

    fn reparent_children(&self, node: &usize, new_parent: &usize) {
        let mut nodes = self.nodes.borrow_mut();
        let moved = std::mem::take(&mut nodes[*node].children);
        for &child in &moved {
            nodes[child].parent = Some(*new_parent);
        }
        nodes[*new_parent].children.extend(moved);
    }
}

/// A unit of work for the iterative emitter: emit a sink node, copy a
/// preserved node from the source arena, or close the open element.
///
/// The [`HtmlSpace`] is the context the node sits in. A parsed element has a
/// namespace of its own and ignores it; a stitched MDX node has none and
/// inherits it, and a copied arena node uses it for any raw HTML reparsed
/// below.
enum EmitTask {
    Emit(usize, HtmlSpace),
    EmitArena(u32, HtmlSpace),
    OpenRoot,
    Close,
}

/// What a raw-HTML reparse stitches back into the parsed fragment: the arena
/// the preserved MDX subtrees live in, their ids in placeholder order, and the
/// markers that leaked into text instead of becoming stitch nodes.
#[derive(Clone, Copy)]
struct Stitching<'a> {
    src: &'a Arena<Hast>,
    stitches: &'a [u32],
    leaked: &'a [String],
}

/// Emit `roots` into the HAST builder in document order.
///
/// Walks with an explicit stack: HTML nesting is unbounded, so recursion
/// would overflow the native stack on adversarially deep input.
///
/// With `stitching`, a [`NodeData::Stitch`] node is replaced by the preserved
/// subtree `stitches[N]` and leaked markers are scrubbed from emitted text,
/// comments, and attributes; the plain HTML entry points pass `None`. `space`
/// is the namespace context of `roots` themselves.
fn emit(
    nodes: &[Node],
    roots: &[usize],
    builder: &mut ArenaBuilder<Hast>,
    stitching: Option<Stitching<'_>>,
    space: HtmlSpace,
) {
    let leaked = stitching.map_or(&[][..], |s| s.leaked);
    // Seed with the roots reversed, so they pop in document order.
    let mut stack: Vec<EmitTask> = roots
        .iter()
        .rev()
        .map(|&id| EmitTask::Emit(id, space))
        .collect();

    while let Some(task) = stack.pop() {
        let (id, space) = match task {
            EmitTask::Close => {
                builder.close_node();
                continue;
            }
            EmitTask::OpenRoot => {
                builder.open_node(HastNodeType::Root as u8);
                continue;
            }
            EmitTask::EmitArena(aid, space) => {
                let src = stitching.expect("EmitArena without stitching").src;
                emit_arena_node(src, aid, builder, &mut stack, space);
                continue;
            }
            EmitTask::Emit(id, space) => (id, space),
        };

        match &nodes[id].data {
            NodeData::Document => {
                for &child in nodes[id].children.iter().rev() {
                    stack.push(EmitTask::Emit(child, space));
                }
            }
            NodeData::Doctype => {
                let leaf = builder.add_leaf(HastNodeType::Doctype as u8);
                copy_position(
                    builder,
                    leaf,
                    nodes[id].position_origin.zip(stitching.map(|s| s.src)),
                );
            }
            NodeData::Text { contents } => {
                let text = scrub_markers(contents, leaked);
                let text_ref = builder.alloc_string(&text);
                let leaf = builder.add_leaf(HastNodeType::Text as u8);
                builder
                    .arena_mut()
                    .set_type_data(leaf, &text_ref.as_bytes());
                copy_position(
                    builder,
                    leaf,
                    nodes[id].position_origin.zip(stitching.map(|s| s.src)),
                );
            }
            NodeData::Comment { contents } => {
                let text = scrub_markers(contents, leaked);
                let text_ref = builder.alloc_string(&text);
                let leaf = builder.add_leaf(HastNodeType::Comment as u8);
                builder
                    .arena_mut()
                    .set_type_data(leaf, &text_ref.as_bytes());
                copy_position(
                    builder,
                    leaf,
                    nodes[id].position_origin.zip(stitching.map(|s| s.src)),
                );
            }
            NodeData::Stitch(index) => {
                let stitches = stitching.expect("Stitch node without stitching").stitches;
                stack.push(EmitTask::EmitArena(stitches[*index], space));
            }
            // HAST has no processing-instruction node; HTML parsing turns `<?...>`
            // into a comment anyway, so this is effectively unreachable.
            NodeData::ProcessingInstruction => {}
            NodeData::Element {
                name,
                attrs,
                template_contents,
            } => {
                let tag_ref = builder.alloc_string(&scrub_markers(&name.local, leaked));
                // A parsed element has its own namespace, so the inherited
                // context does not apply to it; its children take theirs from it.
                let element_space = match &*name.ns {
                    SVG_NAMESPACE => HtmlSpace::Svg,
                    MATHML_NAMESPACE => HtmlSpace::MathMl,
                    _ => HtmlSpace::Html,
                };
                let child_space = element_space.inside(&name.local);
                let props = parsed_props(builder, attrs, leaked, element_space);
                let element = builder.open_node(HastNodeType::Element as u8);
                let data = encode_element_data(tag_ref, &props);
                builder.arena_mut().set_type_data(element, &data);
                copy_position(
                    builder,
                    element,
                    nodes[id].position_origin.zip(stitching.map(|s| s.src)),
                );
                if &*name.local == "code"
                    && let Some(origin) = nodes[id].origin
                    && let Some(data) = stitching.and_then(|s| s.src.get_node_data(origin))
                {
                    builder.arena_mut().set_node_data(element, data.to_vec());
                }

                stack.push(EmitTask::Close);
                if let Some(contents) = template_contents {
                    stack.push(EmitTask::Close);
                    for &child in nodes[*contents].children.iter().rev() {
                        stack.push(EmitTask::Emit(child, child_space));
                    }
                    stack.push(EmitTask::OpenRoot);
                }
                for &child in nodes[id].children.iter().rev() {
                    stack.push(EmitTask::Emit(child, child_space));
                }
            }
        }
    }
}

/// Source offsets remain relative to the original document, not the serialized HTML.
fn copy_position(
    builder: &mut ArenaBuilder<Hast>,
    node_id: u32,
    origin: Option<(u32, &Arena<Hast>)>,
) {
    let Some((aid, src)) = origin else { return };
    builder
        .arena_mut()
        .set_position(node_id, NodePosition::from_node(src.get_node(aid)));
}

/// Convert a parsed element's attributes into hast props under the schema of
/// `space`: SVG keeps attribute casing (`viewBox`), HTML normalises it. An
/// attribute whose name contains a leaked marker is junk the tokenizer minted
/// from marker text, and is dropped.
fn parsed_props(
    builder: &mut ArenaBuilder<Hast>,
    attrs: &[Attribute],
    leaked: &[String],
    space: HtmlSpace,
) -> Vec<(StringRef, u8, StringRef)> {
    attrs
        .iter()
        .filter(|attr| {
            leaked.is_empty() || !leaked.iter().any(|m| attr.name.local.contains(m.as_str()))
        })
        .map(|attr| {
            let attr_name = qualified_attr_name(&attr.name);
            let (property, prop_kind) = find_property(&attr_name, space.is_svg());
            let name_ref = builder.alloc_string(&property);
            let value = scrub_markers(&attr.value, leaked);
            let (kind, value_ref) = coerce_value(builder, prop_kind, &attr_name, &value);
            (name_ref, kind, value_ref)
        })
        .collect()
}

/// html5ever splits foreign attrs into prefix + local; the tables key `prefix:local`.
fn qualified_attr_name(name: &QualName) -> std::borrow::Cow<'_, str> {
    match &name.prefix {
        Some(prefix) if !prefix.is_empty() => {
            std::borrow::Cow::Owned(format!("{prefix}:{}", name.local))
        }
        _ => std::borrow::Cow::Borrowed(&name.local),
    }
}

/// Remove leaked stitch markers from `text`, longest form first so a marker's
/// `<!--`/`-->` shell goes with it. Borrows unchanged when nothing leaked.
fn scrub_markers<'a>(text: &'a str, leaked: &[String]) -> std::borrow::Cow<'a, str> {
    let mut out = std::borrow::Cow::Borrowed(text);
    for marker in leaked {
        if out.contains(marker.as_str()) {
            let scrubbed = out
                .replace(&format!("<!--{marker}-->"), "")
                .replace(&format!("<!--{marker}"), "")
                .replace(marker.as_str(), "");
            out = std::borrow::Cow::Owned(scrubbed);
        }
    }
    out
}

/// Copy the source-arena subtree rooted at `aid` into `builder`, scheduling
/// its children on `stack`. Strings are re-allocated because `src` and the
/// builder have separate pools. `space` is the namespace context the node was
/// stitched into; it decides the schema for any raw HTML reparsed below.
fn emit_arena_node(
    src: &Arena<Hast>,
    aid: u32,
    builder: &mut ArenaBuilder<Hast>,
    stack: &mut Vec<EmitTask>,
    space: HtmlSpace,
) {
    let node_type = src.get_node(aid).node_type;
    let data = src.get_type_data(aid);

    match HastNodeType::from_u8(node_type) {
        Some(HastNodeType::Root) if super::is_template_content(src, aid) => {
            builder.open_node(node_type);
            stack.push(EmitTask::Close);
            for &child in src.get_children(aid).iter().rev() {
                stack.push(EmitTask::EmitArena(child, space));
            }
        }
        Some(HastNodeType::Root) => {
            for &child in src.get_children(aid).iter().rev() {
                stack.push(EmitTask::EmitArena(child, space));
            }
        }
        Some(HastNodeType::Doctype) => {
            let leaf = builder.add_leaf(HastNodeType::Doctype as u8);
            copy_position(builder, leaf, Some((aid, src)));
        }
        Some(HastNodeType::Text | HastNodeType::Comment | HastNodeType::Raw) if data.len() >= 8 => {
            let value_ref = builder.alloc_string(src.get_str(decode_text_data(data)));
            let leaf = builder.add_leaf(node_type);
            builder
                .arena_mut()
                .set_type_data(leaf, &value_ref.as_bytes());
            copy_position(builder, leaf, Some((aid, src)));
        }
        Some(HastNodeType::Element) if data.len() >= 16 => {
            let tag = src.get_str(decode_element_tag(data));
            let child_space = space.of_arena_element(tag).inside(tag);
            let tag_ref = builder.alloc_string(tag);
            let props: Vec<(StringRef, u8, StringRef)> = (0..decode_element_prop_count(data))
                .map(|i| {
                    let (name, kind, value) = decode_element_prop(data, i);
                    (
                        builder.alloc_string(src.get_str(name)),
                        kind,
                        builder.alloc_string(src.get_str(value)),
                    )
                })
                .collect();
            let element = builder.open_node(HastNodeType::Element as u8);
            let encoded = encode_element_data(tag_ref, &props);
            builder.arena_mut().set_type_data(element, &encoded);
            copy_position(builder, element, Some((aid, src)));
            if let Some(data) = src.get_node_data(aid) {
                builder.arena_mut().set_node_data(element, data.to_vec());
            }
            stack.push(EmitTask::Close);
            for &child in src.get_children(aid).iter().rev() {
                stack.push(EmitTask::EmitArena(child, child_space));
            }
        }
        #[cfg(feature = "mdx")]
        Some(HastNodeType::MdxJsxElement | HastNodeType::MdxJsxTextElement) if data.len() >= 16 => {
            let name = src.get_str(decode_mdx_jsx_element_name(data));
            let child_space = space.of_arena_element(name).inside(name);
            let name_ref = builder.alloc_string(name);
            let explicit = decode_mdx_jsx_explicit(data);
            let attrs: Vec<(u8, StringRef, StringRef)> = (0..decode_mdx_jsx_attr_count(data))
                .map(|i| {
                    let (kind, name, value) = decode_mdx_jsx_attr(data, i);
                    (
                        kind,
                        builder.alloc_string(src.get_str(name)),
                        builder.alloc_string(src.get_str(value)),
                    )
                })
                .collect();
            let element = builder.open_node(node_type);
            let encoded = encode_mdx_jsx_element_data(name_ref, &attrs, explicit);
            builder.arena_mut().set_type_data(element, &encoded);
            copy_position(builder, element, Some((aid, src)));
            // Reparse rather than copy, so raw HTML nested inside the MDX
            // element is resolved too.
            reparse_children_into(src, aid, builder, child_space);
            builder.close_node();
        }
        #[cfg(feature = "mdx")]
        Some(
            HastNodeType::MdxFlowExpression
            | HastNodeType::MdxTextExpression
            | HastNodeType::MdxEsm,
        ) if data.len() >= 8 => {
            let value_ref = builder.alloc_string(src.get_str(decode_text_data(data)));
            let leaf = builder.add_leaf(node_type);
            builder
                .arena_mut()
                .set_type_data(leaf, &value_ref.as_bytes());
            copy_position(builder, leaf, Some((aid, src)));
        }
        // Unknown or malformed node: emit its children so a bad wrapper never
        // silently swallows a whole subtree.
        _ => {
            for &child in src.get_children(aid).iter().rev() {
                stack.push(EmitTask::EmitArena(child, space));
            }
        }
    }
}

/// Serialise `parent`'s children to HTML (MDX nodes become placeholder
/// comments), reparse that as a fragment, and emit the result into the
/// currently open node. Recurses once per nested MDX level via
/// [`emit_arena_node`]. An MDX node whose placeholder the parser swallowed as
/// text (e.g. inside an unclosed raw `<script>`, in HTML content) is dropped
/// and its marker scrubbed from the output.
///
/// Serialising and parsing must share `space`, or an SVG-cased attribute
/// would not survive the round trip.
fn reparse_children_into(
    src: &Arena<Hast>,
    parent: u32,
    builder: &mut ArenaBuilder<Hast>,
    space: HtmlSpace,
) {
    let prefix = stitch_prefix();
    let mut html = String::new();
    let mut stitches: Vec<u32> = Vec::new();
    let mut origins = Vec::new();
    let context = RenderOptions::new(false, space.is_svg());
    {
        let mut on_mdx = |out: &mut String, node_id: u32| {
            out.push_str("<!--");
            out.push_str(&prefix);
            out.push_str(&stitches.len().to_string());
            out.push_str("-->");
            stitches.push(node_id);
        };
        let mut on_node = |id, opening: Range<usize>, whole| {
            if !opening.is_empty() {
                origins.push(SerializedNode {
                    opening,
                    whole,
                    id,
                    node_type: src.get_node(id).node_type,
                });
            }
        };
        for &child in src.get_children(parent) {
            render_node_inner(
                child,
                src,
                &mut html,
                context,
                Some(&mut on_mdx),
                Some(&mut on_node),
                0,
            );
        }
    }
    let recognizer = StitchRecognizer::new(prefix, stitches.len());
    origins.sort_unstable_by_key(|origin| origin.opening.end);
    let (mut nodes, roots, leaked) = parse_fragment_nodes(&html, Some(recognizer), space, &origins);
    retain_positions(&mut nodes, &origins, src);
    let stitching = Stitching {
        src,
        stitches: &stitches,
        leaked: &leaked,
    };
    emit(&nodes, &roots, builder, Some(stitching), space);
}

/// Coerce an attribute string into its typed wire `(kind, value)` pair.
/// `attr_name` is the lowercased attribute name: a boolean attribute is only
/// `true` when its value is empty or repeats the name (`disabled="disabled"`);
/// any other value stays a string (`disabled="false"` is NOT `true`).
fn coerce_value(
    builder: &mut ArenaBuilder<Hast>,
    kind: PropKind,
    attr_name: &str,
    value: &str,
) -> (u8, StringRef) {
    match kind {
        PropKind::Boolean | PropKind::OverloadedBoolean
            if value.is_empty() || value.eq_ignore_ascii_case(attr_name) =>
        {
            (PROP_BOOL_TRUE, StringRef::empty())
        }
        PropKind::Number if is_numeric(value) => (PROP_INT, builder.alloc_string(value)),
        PropKind::SpaceSeparated => {
            let joined = value.split_whitespace().collect::<Vec<_>>().join(" ");
            (PROP_SPACE_SEP, builder.alloc_string(&joined))
        }
        PropKind::CommaSeparated => {
            let joined = join_comma(split_comma(value));
            (PROP_COMMA_SEP, builder.alloc_string(&joined))
        }
        PropKind::NumberCommaSeparated => {
            let joined = join_comma(split_comma(value));
            (PROP_COMMA_SEP_NUM, builder.alloc_string(&joined))
        }
        PropKind::CommaOrSpaceSeparated => {
            let joined = value
                .split(|c: char| c == ',' || c.is_ascii_whitespace())
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" ");
            (PROP_SPACE_SEP, builder.alloc_string(&joined))
        }
        // `String`, plus the non-empty overloaded-boolean/number fallbacks.
        _ => (PROP_STRING, builder.alloc_string(value)),
    }
}

/// Join comma-separated items the way the value serializes: `", "` between
/// items, and a list ending in an empty item gets another so `split_comma`
/// reads back the same list instead of dropping it as the trailing empty.
fn join_comma(items: Vec<&str>) -> String {
    let mut items = items;
    if items.last() == Some(&"") {
        items.push("");
    }
    trim_js_whitespace(&items.join(", ")).to_string()
}

/// Split a comma-separated value: items are trimmed, interior empty items are
/// kept, and only a trailing empty item is dropped (`"a,,b"` → `["a","","b"]`,
/// `"a,"` → `["a"]`).
fn split_comma(value: &str) -> Vec<&str> {
    let mut items: Vec<&str> = value.split(',').map(trim_js_whitespace).collect();
    if items.last() == Some(&"") {
        items.pop();
    }
    items
}

/// Whether `value` coerces to a number under JavaScript `Number()` semantics,
/// which is what consumers use to read the wire value back: decimal (with
/// optional sign/exponent), `0x`/`0o`/`0b` integer literals, and exactly-spelled
/// `Infinity`. Rust-only spellings (`inf`, `nan`, lowercase `infinity`) and
/// `NaN` stay strings.
fn is_numeric(value: &str) -> bool {
    let t = value.trim();
    if t.is_empty() {
        return false;
    }
    for (prefix, radix) in [
        ("0x", 16),
        ("0X", 16),
        ("0o", 8),
        ("0O", 8),
        ("0b", 2),
        ("0B", 2),
    ] {
        if let Some(digits) = t.strip_prefix(prefix) {
            return !digits.is_empty() && digits.chars().all(|c| c.is_digit(radix));
        }
    }
    let unsigned = t.strip_prefix(['+', '-']).unwrap_or(t);
    if unsigned == "Infinity" {
        return true;
    }
    if unsigned.eq_ignore_ascii_case("inf")
        || unsigned.eq_ignore_ascii_case("infinity")
        || unsigned.eq_ignore_ascii_case("nan")
    {
        return false;
    }
    t.parse::<f64>().is_ok()
}

/// Scripting disabled, so `<noscript>` content parses as markup rather than
/// as a single raw-text node.
fn parse_opts() -> ParseOpts {
    ParseOpts {
        tree_builder: TreeBuilderOpts {
            scripting_enabled: false,
            ..TreeBuilderOpts::default()
        },
        ..ParseOpts::default()
    }
}

/// Parse an HTML document string into a HAST arena: a `root` whose children
/// are the doctype (if any) and the implied `<html>` subtree.
pub fn html_to_hast_arena(html: &str) -> Arena<Hast> {
    let sink = parse_document(HtmlSink::new(None), parse_opts()).one(html);
    let nodes = sink.nodes.into_inner();

    let mut builder = ArenaBuilder::<Hast>::new(String::new());
    builder.open_node(HastNodeType::Root as u8);
    emit(
        &nodes,
        &nodes[0].children,
        &mut builder,
        None,
        HtmlSpace::Html,
    );
    builder.close_node();
    builder.finish()
}

/// Parse an HTML fragment into a HAST arena: a `root` whose children are the
/// fragment's own top-level nodes, with no synthesised `<html>`/`<head>`/
/// `<body>` wrapper. `space` picks the namespace that content parses in.
pub fn html_fragment_to_hast_arena(html: &str, space: HtmlSpace) -> Arena<Hast> {
    let (nodes, roots, _) = parse_fragment_nodes(html, None, space, &[]);

    let mut builder = ArenaBuilder::<Hast>::new(String::new());
    builder.open_node(HastNodeType::Root as u8);
    emit(&nodes, &roots, &mut builder, None, space);
    builder.close_node();
    builder.finish()
}

/// Parse an HTML fragment into a wrap-payload arena: the single element
/// becomes node 0, the shape `Patch::Wrap` takes as the wrapper. Whitespace
/// around it is ignored; anything else (no element, extra top-level nodes, a
/// void element) errors with the reason.
pub fn html_fragment_to_wrap_arena(html: &str) -> Result<Arena<Hast>, String> {
    let (nodes, roots, _) = parse_fragment_nodes(html, None, HtmlSpace::Html, &[]);
    let mut wrapper: Option<usize> = None;
    for &r in &roots {
        match &nodes[r].data {
            NodeData::Text { contents } if contents.trim().is_empty() => {}
            NodeData::Element { name, .. } if wrapper.is_none() => {
                if is_void_element(&name.local) {
                    return Err(format!(
                        "is a void element (<{}>), which cannot hold the wrapped node",
                        name.local
                    ));
                }
                wrapper = Some(r);
            }
            _ => return Err("must parse to exactly one element".to_string()),
        }
    }
    let Some(wrapper) = wrapper else {
        return Err("must parse to exactly one element".to_string());
    };
    let mut builder = ArenaBuilder::<Hast>::new(String::new());
    emit(&nodes, &[wrapper], &mut builder, None, HtmlSpace::Html);
    Ok(builder.finish())
}

/// Reparse the raw HTML embedded in a HAST arena into real HAST nodes.
///
/// The whole tree is rendered back to HTML (raw nodes verbatim) and reparsed
/// as one fragment, so a tag opened in one raw node and closed in a later one
/// resolves against the surrounding markup. The result is a fresh `root` with
/// no synthesised `<html>`/`<head>`/`<body>` wrapper.
///
/// MDX nodes have no HTML form; they are carried through as placeholder
/// comments and spliced back afterwards. Original code elements retain their
/// node data when their opening tags survive tokenization. Unambiguously
/// associated nodes retain their positions; arena ids are rebuilt.
pub fn raw_to_hast_arena(arena: &Arena<Hast>) -> Arena<Hast> {
    let mut builder = ArenaBuilder::<Hast>::new(arena.source().to_string());
    let root = builder.open_node(HastNodeType::Root as u8);
    copy_position(&mut builder, root, Some((0, arena)));
    reparse_children_into(arena, 0, &mut builder, HtmlSpace::Html);
    builder.close_node();
    builder.finish()
}

struct SerializedNode {
    opening: Range<usize>,
    whole: Range<usize>,
    id: u32,
    node_type: u8,
}

/// Keep a position only when all products of a serialized node remained in its
/// parsed subtree and nothing from outside joined it. This rejects split nodes,
/// swallowed tags, and formatting clones without confusing relocated elements.
fn retain_positions(nodes: &mut [Node], origins: &[SerializedNode], src: &Arena<Hast>) {
    #[derive(Clone, Copy)]
    struct Products {
        start: usize,
        end: usize,
        count: usize,
    }
    let mut products: Vec<Products> = nodes
        .iter()
        .map(|node| match &node.span {
            Some(span) => Products {
                start: span.start,
                end: span.end,
                count: 1,
            },
            None => Products {
                start: usize::MAX,
                end: 0,
                count: 0,
            },
        })
        .collect();
    let mut order = Vec::with_capacity(nodes.len());
    let mut stack = vec![0];
    while let Some(id) = stack.pop() {
        order.push(id);
        stack.extend_from_slice(&nodes[id].children);
        if let NodeData::Element {
            template_contents: Some(contents),
            ..
        } = nodes[id].data
        {
            stack.push(contents);
        }
    }
    for &id in order.iter().rev() {
        let template = match nodes[id].data {
            NodeData::Element {
                template_contents, ..
            } => template_contents,
            _ => None,
        };
        for child in nodes[id].children.iter().copied().chain(template) {
            products[id].start = products[id].start.min(products[child].start);
            products[id].end = products[id].end.max(products[child].end);
            products[id].count += products[child].count;
        }
    }
    let mut starts: Vec<usize> = nodes
        .iter()
        .filter_map(|node| node.span.as_ref().map(|span| span.start))
        .collect();
    starts.sort_unstable();
    let by_id: HashMap<u32, &SerializedNode> =
        origins.iter().map(|origin| (origin.id, origin)).collect();
    let mut leaves: Vec<&SerializedNode> = origins
        .iter()
        .filter(|origin| origin.node_type != HastNodeType::Element as u8)
        .collect();
    leaves.sort_unstable_by_key(|origin| origin.whole.start);
    for &id in &order {
        let node = &nodes[id];
        let origin = node
            .origin
            .and_then(|aid| by_id.get(&aid).copied())
            .or_else(|| {
                let span = node.span.as_ref()?;
                let index = leaves
                    .partition_point(|origin| origin.whole.start <= span.start)
                    .checked_sub(1)?;
                let origin = leaves[index];
                if origin.node_type == HastNodeType::Raw as u8 {
                    let NodeData::Element { name, .. } = &node.data else {
                        return None;
                    };
                    let raw = src.get_type_data(origin.id);
                    (raw.len() >= 8
                        && span.start == origin.whole.start
                        && (!is_void_element(&name.local) || span.end == origin.whole.end)
                        && is_lone_element_source(src.get_str(decode_text_data(raw)), &name.local))
                    .then_some(origin)
                } else {
                    let node_type = match node.data {
                        NodeData::Text { .. } => HastNodeType::Text,
                        NodeData::Comment { .. } => HastNodeType::Comment,
                        NodeData::Doctype => HastNodeType::Doctype,
                        _ => return None,
                    };
                    (origin.node_type == node_type as u8 && *span == origin.whole).then_some(origin)
                }
            });
        let Some(origin) = origin else { continue };
        let all_products = starts.partition_point(|&start| start < origin.whole.end)
            - starts.partition_point(|&start| start < origin.whole.start);
        let product = products[id];
        if product.start >= origin.whole.start
            && product.end <= origin.whole.end
            && product.count == all_products
        {
            nodes[id].position_origin = Some(origin.id);
        }
    }
    // Swallowed or ignored markup creates no products. This can come from raw
    // nodes or from text in a raw-text context; subtree counts alone cannot
    // prove that an original wrapper survived it. Decline ancestor positions
    // unless every serialized leaf inside it has a reliable source association.
    let positioned: HashSet<u32> = nodes
        .iter()
        .filter_map(|node| node.position_origin)
        .collect();
    let mut uncertain_leaves: Vec<usize> = origins
        .iter()
        .filter(|origin| {
            origin.node_type != HastNodeType::Element as u8 && !positioned.contains(&origin.id)
        })
        .map(|origin| origin.whole.start)
        .collect();
    uncertain_leaves.sort_unstable();
    for node in nodes {
        let Some(origin) = node.position_origin.and_then(|id| by_id.get(&id)) else {
            continue;
        };
        if origin.node_type == HastNodeType::Element as u8
            && uncertain_leaves.partition_point(|&start| start < origin.whole.end)
                > uncertain_leaves.partition_point(|&start| start < origin.whole.start)
        {
            node.position_origin = None;
        }
    }
}

/// Raw-block spans describe a whole element only in unambiguous, self-contained
/// cases. Literal lookalikes in comments or attributes can only force a decline.
fn is_lone_element_source(html: &str, tag: &str) -> bool {
    let body = html.trim();
    if body
        .strip_prefix('<')
        .and_then(|rest| rest.strip_prefix(tag))
        .is_none_or(|rest| rest.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '-'))
    {
        return false;
    }
    let count = |closing| {
        let needle = format!("<{}{tag}", if closing { "/" } else { "" });
        html.match_indices(&needle)
            .filter(|(at, _)| {
                !html[at + needle.len()..]
                    .starts_with(|c: char| c.is_ascii_alphanumeric() || c == '-')
            })
            .count()
    };
    if is_void_element(tag) {
        count(false) == 1 && count(true) == 0 && body.ends_with('>')
    } else {
        count(false) == 1 && count(true) == 1 && body.ends_with(&format!("</{tag}>"))
    }
}

/// Associate serialized opening tokens with the handles they actually create,
/// never with output order, content, or attributes. Parser-created clones have
/// no origin, whereas foster parenting preserves the original handle.
struct OriginTokenSink<'a> {
    tree: TreeBuilder<usize, HtmlSink>,
    input: &'a BufferQueue,
    input_len: usize,
    origins: &'a [SerializedNode],
    previous_end: Cell<usize>,
}

impl TokenSink for OriginTokenSink<'_> {
    type Handle = usize;

    fn process_token(&self, token: Token, line: u64) -> TokenSinkResult<usize> {
        // Parse errors do not delimit source tokens. Counting one as a boundary
        // could claim a tag that began in malformed user-supplied raw HTML.
        if matches!(token, Token::ParseError(_)) {
            return self.tree.process_token(token, line);
        }
        let remaining = self.input.clone();
        let mut remaining_len = 0;
        while let Some(buffer) = remaining.pop_front() {
            remaining_len += buffer.len();
        }
        let end = self.input_len - remaining_len;
        // Both boundaries must match: a tag partly consumed into user-supplied
        // raw HTML is not the original opening token.
        let start = self.previous_end.replace(end);
        let tag_name = match &token {
            Token::TagToken(tag) if tag.kind == TagKind::StartTag => Some(tag.name.clone()),
            _ => None,
        };
        let origin = tag_name.as_ref().and_then(|_| {
            self.origins
                .binary_search_by_key(&end, |origin| origin.opening.end)
                .ok()
                .map(|index| &self.origins[index])
                .filter(|origin| {
                    origin.opening.start == start && origin.node_type == HastNodeType::Element as u8
                })
        });
        let first_new = self.tree.sink.nodes.borrow().len();
        self.tree.sink.token_span.set(Some((start, end)));
        let result = self.tree.process_token(token, line);
        let mut nodes = self.tree.sink.nodes.borrow_mut();
        for node in &mut nodes[first_new..] {
            if !matches!(node.data, NodeData::Document) {
                node.span = Some(start..end);
            }
        }
        if let (Some(origin), Some(tag)) = (origin, tag_name)
            && let Some(node) = nodes[first_new..].iter_mut().rev().find(
                |node| matches!(&node.data, NodeData::Element { name, .. } if name.local.eq_ignore_ascii_case(&tag)),
            )
        {
            node.origin = Some(origin.id);
        }
        result
    }

    fn end(&self) {
        self.tree.end();
    }

    fn adjusted_current_node_present_but_not_in_html_namespace(&self) -> bool {
        self.tree
            .adjusted_current_node_present_but_not_in_html_namespace()
    }
}

fn parse_with_origins(
    tree: TreeBuilder<usize, HtmlSink>,
    html: &str,
    origins: &[SerializedNode],
) -> HtmlSink {
    let opts = html5ever::tokenizer::TokenizerOpts {
        initial_state: Some(tree.tokenizer_state_for_context_elem(false)),
        ..parse_opts().tokenizer
    };
    let input = BufferQueue::default();
    input.push_back(StrTendril::from(html));
    let tokenizer = Tokenizer::new(
        OriginTokenSink {
            tree,
            input: &input,
            input_len: html.len(),
            origins,
            previous_end: Cell::new(0),
        },
        opts,
    );
    while !matches!(tokenizer.feed(&input), html5ever::TokenizerResult::Done) {}
    tokenizer.end();
    tokenizer.sink.tree.sink.finish()
}

/// Parse an HTML fragment in `space`'s context element, the insertion mode the
/// fragment's top-level content is read in. Returns the node list, the
/// top-level node indices, and the markers of any swallowed stitches. The
/// fragment algorithm wraps content in a synthesised `<html>` root; the
/// returned roots are that wrapper's children.
fn parse_fragment_nodes(
    html: &str,
    stitch: Option<StitchRecognizer>,
    space: HtmlSpace,
    origins: &[SerializedNode],
) -> (Vec<Node>, Vec<usize>, Vec<String>) {
    let parser = parse_fragment(
        HtmlSink::new(stitch),
        parse_opts(),
        space.context_element(),
        Vec::new(),
        false,
    );
    let sink = if origins.is_empty() {
        parser.one(html)
    } else {
        parse_with_origins(parser.tokenizer.sink, html, origins)
    };
    let leaked = sink
        .stitch
        .map(StitchRecognizer::leaked_markers)
        .unwrap_or_default();
    let nodes = sink.nodes.into_inner();
    let roots = match nodes[0].children.first() {
        Some(&html_root) => nodes[html_root].children.clone(),
        None => Vec::new(),
    };
    (nodes, roots, leaked)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hast::codec::decode_element_tag;
    use crate::hast::hast_arena_to_html;

    fn render(html: &str) -> String {
        hast_arena_to_html(&html_to_hast_arena(html))
            .trim_end()
            .to_string()
    }

    /// Collect element tag names in document order.
    fn tags(arena: &Arena<Hast>) -> Vec<String> {
        fn walk(arena: &Arena<Hast>, id: u32, out: &mut Vec<String>) {
            let node = arena.get_node(id);
            if node.node_type == HastNodeType::Element as u8 {
                let tag = arena.get_str(decode_element_tag(arena.get_type_data(id)));
                out.push(tag.to_string());
            }
            for &child in arena.get_children(id) {
                walk(arena, child, out);
            }
        }
        let mut out = Vec::new();
        walk(arena, 0, &mut out);
        out
    }

    #[test]
    fn wraps_document_in_root_html_head_body() {
        let arena = html_to_hast_arena("<p>hi</p>");
        assert_eq!(arena.get_node(0).node_type, HastNodeType::Root as u8);
        assert_eq!(tags(&arena), ["html", "head", "body", "p"]);
    }

    #[test]
    fn fragment_keeps_top_level_nodes_under_root() {
        let arena = html_fragment_to_hast_arena("<p>hi</p>", HtmlSpace::Html);
        assert_eq!(arena.get_node(0).node_type, HastNodeType::Root as u8);
        assert_eq!(tags(&arena), ["p"]);
    }

    #[test]
    fn svg_serialization_preserves_script_and_style_text() {
        for tag in ["script", "style"] {
            let html = format!("<svg><{tag}>a&lt;b &amp; &amp;copy;</{tag}></svg>");
            let arena = html_fragment_to_hast_arena(&html, HtmlSpace::Html);
            assert_eq!(hast_arena_to_html(&arena), format!("{html}\n"));
            let reparsed = raw_to_hast_arena(&arena);
            assert_eq!(tags(&reparsed), ["svg", tag]);
            assert_eq!(crate::hast::text_content(&reparsed, 0), "a<b & &copy;");
        }
    }

    #[test]
    fn mathml_default_namespace_round_trips() {
        let html = r#"<math xmlns="http://www.w3.org/1998/Math/MathML"><mi>x</mi></math>"#;
        assert_eq!(
            hast_arena_to_html(&html_fragment_to_hast_arena(html, HtmlSpace::Html)),
            format!("{html}\n")
        );
    }

    #[test]
    fn svg_serialization_preserves_void_named_elements_children_and_siblings() {
        let html = "<svg><input><path></path></input><path></path></svg>";
        let arena = html_fragment_to_hast_arena(html, HtmlSpace::Html);
        assert_eq!(hast_arena_to_html(&arena), format!("{html}\n"));
        let reparsed = raw_to_hast_arena(&arena);
        let svg = reparsed.get_children(0)[0];
        let children = reparsed.get_children(svg);
        assert_eq!(children.len(), 2);
        assert_eq!(reparsed.get_children(children[0]).len(), 1);
        assert!(reparsed.get_children(children[1]).is_empty());
        assert_eq!(tags(&reparsed), ["svg", "input", "path", "path"]);
    }

    #[test]
    fn svg_serialization_uses_html_rules_inside_integration_points() {
        for tag in ["foreignObject", "desc", "title"] {
            let html = format!(
                "<svg><{tag}><input><script>a<b & &copy;</script>\
                 <svg><input></input><style>a&lt;b &amp; &amp;copy;</style></svg>\
                 </{tag}></svg>"
            );
            let arena = html_fragment_to_hast_arena(&html, HtmlSpace::Html);
            assert_eq!(hast_arena_to_html(&arena), format!("{html}\n"));
            assert_eq!(
                hast_arena_to_html(&raw_to_hast_arena(&arena)),
                format!("{html}\n")
            );
        }
    }

    #[test]
    fn fragment_keeps_every_sibling() {
        assert_eq!(
            tags(&html_fragment_to_hast_arena(
                "<p>a</p><p>b</p>",
                HtmlSpace::Html
            )),
            ["p", "p"]
        );
    }

    #[test]
    fn fragment_keeps_table_parts_outside_a_table() {
        assert_eq!(
            tags(&html_fragment_to_hast_arena(
                "<tr><td>a</td></tr>",
                HtmlSpace::Html
            )),
            ["tr", "td"]
        );
    }

    #[test]
    fn fragment_round_trips_without_document_wrapper() {
        assert_eq!(
            hast_arena_to_html(&html_fragment_to_hast_arena("<p>hi</p>", HtmlSpace::Html))
                .trim_end(),
            "<p>hi</p>"
        );
    }

    #[test]
    fn svg_space_self_closes_and_keeps_camel_cased_tags() {
        assert_eq!(
            hast_arena_to_html(&html_fragment_to_hast_arena(
                r#"<circle cx="1" /><clipPath id="c"></clipPath>"#,
                HtmlSpace::Svg
            ))
            .trim_end(),
            r#"<circle cx="1"></circle><clipPath id="c"></clipPath>"#
        );
    }

    #[test]
    fn html_space_does_not_self_close_svg_children() {
        assert_eq!(
            tags(&html_fragment_to_hast_arena(
                r#"<circle cx="1" /><clipPath id="c"></clipPath>"#,
                HtmlSpace::Html
            )),
            ["circle", "clippath"]
        );
    }

    #[test]
    fn structured_element_and_text_round_trip() {
        assert_eq!(
            render("<p>hi</p>"),
            "<html><head></head><body><p>hi</p></body></html>"
        );
    }

    #[test]
    fn preserves_attributes_in_order() {
        assert_eq!(
            render(r#"<a href="/x" class="y">z</a>"#),
            r#"<html><head></head><body><a href="/x" class="y">z</a></body></html>"#
        );
    }

    #[test]
    fn decodes_and_re_escapes_entities() {
        assert_eq!(
            render("<p>a &amp; b &lt; c</p>"),
            "<html><head></head><body><p>a &amp; b &lt; c</p></body></html>"
        );
    }

    #[test]
    fn keeps_comments() {
        assert_eq!(
            render("<div><!--note--></div>"),
            "<html><head></head><body><div><!--note--></div></body></html>"
        );
    }

    #[test]
    fn void_elements_have_no_closing_tag() {
        assert_eq!(
            render(r#"<img src="a.png">"#),
            r#"<html><head></head><body><img src="a.png"></body></html>"#
        );
    }

    #[test]
    fn preserves_doctype() {
        let arena = html_to_hast_arena("<!doctype html><title>t</title>");
        assert_eq!(
            arena.get_node(arena.get_children(0)[0]).node_type,
            HastNodeType::Doctype as u8
        );
        assert_eq!(
            hast_arena_to_html(&arena).trim_end(),
            "<!doctype html><html><head><title>t</title></head><body></body></html>"
        );
    }

    #[test]
    fn implies_tbody_and_foster_parents_stray_content() {
        // Exercises append_before_sibling.
        let out = render("<table><b>x</b><tr><td>y</td></tr></table>");
        assert!(out.contains("<b>x</b><table>"), "foster parenting: {out}");
        assert!(
            out.contains("<tbody><tr><td>y</td></tr></tbody>"),
            "implied tbody: {out}"
        );
    }

    #[test]
    fn handles_misnested_tags_via_adoption_agency() {
        // Exercises reparent_children.
        let out = render("<b>1<p>2</b>3</p>");
        assert!(
            out.contains("<b>1</b><p><b>2</b>3</p>"),
            "adoption agency: {out}"
        );
    }

    #[test]
    fn keeps_raw_text_element_content_unescaped() {
        let out = render("<script>a < b && c</script>");
        assert!(
            out.contains("<script>a < b && c</script>"),
            "raw text: {out}"
        );
    }

    #[test]
    fn parses_nested_elements() {
        assert_eq!(
            render("<ul><li>one</li><li>two</li></ul>"),
            "<html><head></head><body><ul><li>one</li><li>two</li></ul></body></html>"
        );
    }

    #[test]
    fn preserves_template_content() {
        assert_eq!(
            render("<template><p>hi</p></template>"),
            "<html><head><template><p>hi</p></template></head><body></body></html>"
        );
        assert_eq!(
            render("<template>foo</template>"),
            "<html><head><template>foo</template></head><body></body></html>"
        );
    }

    #[test]
    fn template_content_is_a_root_child() {
        let arena = html_fragment_to_hast_arena(
            "<template><p>hi</p><template>b</template></template>",
            HtmlSpace::Html,
        );
        let template = arena.get_children(0)[0];
        let [content] = arena.get_children(template) else {
            panic!("template children: {:?}", arena.get_children(template));
        };
        assert_eq!(arena.get_node(*content).node_type, HastNodeType::Root as u8);
        let [p, nested] = arena.get_children(*content) else {
            panic!("content children: {:?}", arena.get_children(*content));
        };
        assert_eq!(arena.get_node(*p).node_type, HastNodeType::Element as u8);
        let [nested_content] = arena.get_children(*nested) else {
            panic!(
                "nested template children: {:?}",
                arena.get_children(*nested)
            );
        };
        assert_eq!(
            arena.get_node(*nested_content).node_type,
            HastNodeType::Root as u8
        );
    }

    #[test]
    fn svg_template_keeps_its_children() {
        let arena = html_fragment_to_hast_arena("<template><g>x</g></template>", HtmlSpace::Svg);
        let template = arena.get_children(0)[0];
        let [g] = arena.get_children(template) else {
            panic!("template children: {:?}", arena.get_children(template));
        };
        assert_eq!(arena.get_node(*g).node_type, HastNodeType::Element as u8);
    }

    #[test]
    fn parses_noscript_content_as_markup_with_scripting_disabled() {
        let out = render("<head><noscript><link><!--c--></noscript>");
        assert!(
            out.contains("<noscript><link><!--c--></noscript>"),
            "noscript parsed as markup: {out}"
        );
    }

    #[test]
    fn deeply_nested_input_does_not_overflow_the_stack() {
        // Count by scanning the flat arena: a recursive walk would itself
        // overflow and defeat the test. `<span>` avoids html5ever's per-token
        // scope re-scans, keeping the parse linear at this depth.
        let depth = 50_000;
        let arena = html_to_hast_arena(&"<span>".repeat(depth));

        let mut spans = 0usize;
        for id in 0..arena.len() as u32 {
            if arena.get_node(id).node_type == HastNodeType::Element as u8 {
                let tag = arena.get_str(decode_element_tag(arena.get_type_data(id)));
                if tag == "span" {
                    spans += 1;
                }
            }
        }
        assert_eq!(spans, depth, "every nested <span> should survive the walk");
    }

    use crate::hast::codec::{decode_element_prop, decode_element_prop_count};

    /// Decode an element's properties as `(name, kind, value)` triples.
    fn props_of(arena: &Arena<Hast>, tag: &str) -> Vec<(String, u8, String)> {
        for id in 0..arena.len() as u32 {
            if arena.get_node(id).node_type == HastNodeType::Element as u8 {
                let data = arena.get_type_data(id);
                if arena.get_str(decode_element_tag(data)) != tag {
                    continue;
                }
                return (0..decode_element_prop_count(data))
                    .map(|i| {
                        let (name, kind, value) = decode_element_prop(data, i);
                        (
                            arena.get_str(name).to_string(),
                            kind,
                            arena.get_str(value).to_string(),
                        )
                    })
                    .collect();
            }
        }
        panic!("no <{tag}> element found");
    }

    #[test]
    fn normalizes_attributes_like_property_information() {
        let arena = html_to_hast_arena(
            r#"<a class="x  y" href="/h" download tabindex="3" data-foo-bar="1" aria-label="l">z</a>"#,
        );
        assert_eq!(
            props_of(&arena, "a"),
            vec![
                ("className".into(), PROP_SPACE_SEP, "x y".into()),
                ("href".into(), PROP_STRING, "/h".into()),
                ("download".into(), PROP_BOOL_TRUE, String::new()),
                ("tabIndex".into(), PROP_INT, "3".into()),
                ("dataFooBar".into(), PROP_STRING, "1".into()),
                ("ariaLabel".into(), PROP_STRING, "l".into()),
            ]
        );
    }

    #[test]
    fn overloaded_boolean_and_numeric_fallbacks() {
        let arena = html_to_hast_arena(r#"<a download="f.txt">x</a><img width="auto">"#);
        assert_eq!(
            props_of(&arena, "a"),
            [("download".into(), PROP_STRING, "f.txt".into())]
        );
        assert_eq!(
            props_of(&arena, "img"),
            [("width".into(), PROP_STRING, "auto".into())]
        );
    }

    /// A boolean attribute is `true` only when its value is empty or repeats
    /// the attribute name (case-insensitively); anything else stays a string.
    #[test]
    fn boolean_true_only_for_empty_or_name_matching_values() {
        let arena = html_to_hast_arena(
            r#"<input disabled><input disabled="" data-i="2"><input disabled="disabled" data-i="3"><input disabled="DISABLED" data-i="4"><input disabled="false" data-i="5"><input checked="0" data-i="6"><a download="download">x</a><div hidden="hidden">y</div>"#,
        );
        let all: Vec<Vec<(String, u8, String)>> = (0..arena.len() as u32)
            .filter(|&id| arena.get_node(id).node_type == HastNodeType::Element as u8)
            .filter(|&id| {
                let tag = decode_element_tag(arena.get_type_data(id));
                arena.get_str(tag) == "input"
            })
            .map(|id| {
                let data = arena.get_type_data(id);
                (0..decode_element_prop_count(data))
                    .map(|i| {
                        let (name, kind, value) = decode_element_prop(data, i);
                        (
                            arena.get_str(name).to_string(),
                            kind,
                            arena.get_str(value).to_string(),
                        )
                    })
                    .filter(|(name, ..)| !name.starts_with("dataI"))
                    .collect()
            })
            .collect();
        assert_eq!(
            all,
            [
                vec![("disabled".to_string(), PROP_BOOL_TRUE, String::new())],
                vec![("disabled".to_string(), PROP_BOOL_TRUE, String::new())],
                vec![("disabled".to_string(), PROP_BOOL_TRUE, String::new())],
                vec![("disabled".to_string(), PROP_BOOL_TRUE, String::new())],
                vec![("disabled".to_string(), PROP_STRING, "false".to_string())],
                vec![("checked".to_string(), PROP_STRING, "0".to_string())],
            ]
        );
        assert_eq!(
            props_of(&arena, "a"),
            [("download".into(), PROP_BOOL_TRUE, String::new())]
        );
        assert_eq!(
            props_of(&arena, "div"),
            [("hidden".into(), PROP_BOOL_TRUE, String::new())]
        );
    }

    /// A `<div>` split across two raw nodes with a real element between them.
    fn arena_with_split_raw() -> Arena<Hast> {
        let mut b = ArenaBuilder::<Hast>::new(String::new());
        b.open_node(HastNodeType::Root as u8);

        add_raw_node(&mut b, r#"<div class="n">"#);
        open_element(&mut b, "p", &[]);
        let t = b.alloc_string("hi");
        let text = b.add_leaf(HastNodeType::Text as u8);
        b.arena_mut().set_type_data(text, &t.as_bytes());
        b.close_node();
        add_raw_node(&mut b, "</div>");

        b.close_node();
        b.finish()
    }

    #[test]
    fn raw_reparse_resolves_tags_split_across_raw_nodes() {
        let reparsed = raw_to_hast_arena(&arena_with_split_raw());
        assert_eq!(
            hast_arena_to_html(&reparsed).trim_end(),
            r#"<div class="n"><p>hi</p></div>"#
        );
        assert_eq!(
            props_of(&reparsed, "div"),
            [("className".into(), PROP_SPACE_SEP, "n".into())]
        );
    }

    /// Raw tags opening before and closing after an MDX node must resolve
    /// around it, with the MDX node preserved in place.
    #[cfg(feature = "mdx")]
    #[test]
    fn raw_reparse_preserves_mdx_nodes_and_wraps_them_in_surrounding_raw() {
        use crate::shared::MDX_ATTR_EXPRESSION_PROP;

        let mut b = ArenaBuilder::<Hast>::new(String::new());
        b.open_node(HastNodeType::Root as u8);

        // raw "<section>" + <Foo bar={1}>hi</Foo> + raw "</section>"
        let open = b.alloc_string("<section>");
        let leaf = b.add_leaf(HastNodeType::Raw as u8);
        b.arena_mut().set_type_data(leaf, &open.as_bytes());

        let name = b.alloc_string("Foo");
        let attr_name = b.alloc_string("bar");
        let attr_value = b.alloc_string("1");
        let mdx = b.open_node(HastNodeType::MdxJsxElement as u8);
        let data = encode_mdx_jsx_element_data(
            name,
            &[(MDX_ATTR_EXPRESSION_PROP, attr_name, attr_value)],
            true,
        );
        b.arena_mut().set_type_data(mdx, &data);
        let hi = b.alloc_string("hi");
        let text = b.add_leaf(HastNodeType::Text as u8);
        b.arena_mut().set_type_data(text, &hi.as_bytes());
        b.close_node(); // </Foo>

        let close = b.alloc_string("</section>");
        let leaf = b.add_leaf(HastNodeType::Raw as u8);
        b.arena_mut().set_type_data(leaf, &close.as_bytes());

        b.close_node(); // </root>
        let arena = b.finish();

        let reparsed = raw_to_hast_arena(&arena);

        // root > section(element) > Foo(mdx) > "hi"(text)
        let root_children = reparsed.get_children(0);
        assert_eq!(root_children.len(), 1, "single <section> at the root");
        let section = root_children[0];
        assert_eq!(
            reparsed.get_node(section).node_type,
            HastNodeType::Element as u8
        );
        assert_eq!(
            reparsed.get_str(decode_element_tag(reparsed.get_type_data(section))),
            "section"
        );

        let section_children = reparsed.get_children(section);
        assert_eq!(section_children.len(), 1, "<section> wraps the MDX node");
        let foo = section_children[0];
        assert_eq!(
            reparsed.get_node(foo).node_type,
            HastNodeType::MdxJsxElement as u8,
            "the MDX node survived the reparse"
        );

        let foo_data = reparsed.get_type_data(foo);
        assert_eq!(
            reparsed.get_str(decode_mdx_jsx_element_name(foo_data)),
            "Foo"
        );
        assert!(decode_mdx_jsx_explicit(foo_data));
        assert_eq!(decode_mdx_jsx_attr_count(foo_data), 1);
        let (kind, an, av) = decode_mdx_jsx_attr(foo_data, 0);
        assert_eq!(kind, MDX_ATTR_EXPRESSION_PROP);
        assert_eq!(reparsed.get_str(an), "bar");
        assert_eq!(reparsed.get_str(av), "1");

        let foo_children = reparsed.get_children(foo);
        assert_eq!(foo_children.len(), 1);
        let text = foo_children[0];
        assert_eq!(reparsed.get_node(text).node_type, HastNodeType::Text as u8);
        assert_eq!(
            reparsed.get_str(decode_text_data(reparsed.get_type_data(text))),
            "hi"
        );
    }

    /// A raw node nested inside a preserved MDX element is itself reparsed,
    /// not copied through verbatim.
    #[cfg(feature = "mdx")]
    #[test]
    fn raw_reparse_recurses_into_mdx_element_children() {
        let mut b = ArenaBuilder::<Hast>::new(String::new());
        b.open_node(HastNodeType::Root as u8);

        open_mdx_element(&mut b, "Note");
        add_raw_node(&mut b, "<em>hi</em>");
        b.close_node(); // </Note>
        b.close_node(); // </root>
        let arena = b.finish();

        let reparsed = raw_to_hast_arena(&arena);

        // root > Note(mdx) > em(element) > "hi"(text): the nested raw became <em>.
        let note = reparsed.get_children(0)[0];
        assert_eq!(
            reparsed.get_node(note).node_type,
            HastNodeType::MdxJsxElement as u8,
            "the MDX element is preserved"
        );
        let note_children = reparsed.get_children(note);
        assert_eq!(note_children.len(), 1, "nested raw reparsed to one element");
        let em = note_children[0];
        assert_eq!(
            reparsed.get_node(em).node_type,
            HastNodeType::Element as u8,
            "the nested raw node was reparsed, not copied verbatim"
        );
        assert_eq!(
            reparsed.get_str(decode_element_tag(reparsed.get_type_data(em))),
            "em"
        );
        let text = reparsed.get_children(em)[0];
        assert_eq!(
            reparsed.get_str(decode_text_data(reparsed.get_type_data(text))),
            "hi"
        );
    }

    fn add_raw_node(b: &mut ArenaBuilder<Hast>, html: &str) {
        let r = b.alloc_string(html);
        let leaf = b.add_leaf(HastNodeType::Raw as u8);
        b.arena_mut().set_type_data(leaf, &r.as_bytes());
    }

    /// Open a hast element with `(name, kind, value)` props; the caller closes it.
    fn open_element(b: &mut ArenaBuilder<Hast>, tag: &str, props: &[(&str, u8, &str)]) -> u32 {
        let tag = b.alloc_string(tag);
        let props: Vec<(StringRef, u8, StringRef)> = props
            .iter()
            .map(|&(name, kind, value)| (b.alloc_string(name), kind, b.alloc_string(value)))
            .collect();
        let el = b.open_node(HastNodeType::Element as u8);
        let data = encode_element_data(tag, &props);
        b.arena_mut().set_type_data(el, &data);
        el
    }

    fn add_code_with_data(b: &mut ArenaBuilder<Hast>, meta: &str) {
        let code = open_element(b, "code", &[("className", PROP_SPACE_SEP, "language-js")]);
        let data = format!(r#"{{"lang":"js","meta":"{meta}"}}"#);
        b.arena_mut().set_node_data(code, data.into_bytes());
        let value = b.alloc_string("x\n");
        let text = b.add_leaf(HastNodeType::Text as u8);
        b.arena_mut().set_type_data(text, &value.as_bytes());
        b.close_node();
    }

    fn add_fence(b: &mut ArenaBuilder<Hast>, meta: &str) {
        open_element(b, "pre", &[]);
        add_code_with_data(b, meta);
        b.close_node();
    }

    fn code_metadata(arena: &Arena<Hast>) -> Vec<Option<serde_json::Value>> {
        (0..arena.len() as u32)
            .filter(|&id| {
                arena.get_node(id).node_type == HastNodeType::Element as u8
                    && arena.get_str(decode_element_tag(arena.get_type_data(id))) == "code"
            })
            .map(|id| {
                arena
                    .get_node_data(id)
                    .map(|data| serde_json::from_slice(data).unwrap())
            })
            .collect()
    }

    fn fence_data(meta: &str) -> Option<serde_json::Value> {
        Some(serde_json::json!({ "lang": "js", "meta": meta }))
    }

    #[test]
    fn raw_reparse_keeps_metadata_on_relocated_and_repeated_fences_only() {
        let mut b = ArenaBuilder::<Hast>::new("x".repeat(200));
        b.open_node(HastNodeType::Root as u8);
        add_raw_node(&mut b, "<table>");
        add_fence(&mut b, "first");
        add_raw_node(&mut b, "<tr><td>");
        add_fence(&mut b, "second");
        add_raw_node(
            &mut b,
            "</td></tr></table><pre><code class=language-js>x\n</code></pre>",
        );
        add_fence(&mut b, "third");
        b.close_node();
        let mut source = b.finish();
        let source_codes: Vec<u32> = (0..source.len() as u32)
            .filter(|&id| source.get_node_data(id).is_some())
            .collect();
        for (index, &id) in source_codes.iter().enumerate() {
            source.set_position(
                id,
                NodePosition {
                    start_offset: index as u32 * 10,
                    end_offset: index as u32 * 10 + 5,
                    start_line: 1,
                    start_column: index as u32 * 10 + 1,
                    end_line: 1,
                    end_column: index as u32 * 10 + 6,
                },
            );
        }
        let reparsed = raw_to_hast_arena(&source);
        assert_eq!(reparsed.source(), source.source());
        let reparsed_codes: Vec<u32> = (0..reparsed.len() as u32)
            .filter(|&id| reparsed.get_node_data(id).is_some())
            .collect();
        assert_ne!(
            source_codes[0], reparsed_codes[0],
            "reparsing rebuilds arena ids"
        );
        for (&original, &parsed) in source_codes.iter().zip(&reparsed_codes) {
            assert_eq!(
                NodePosition::from_node(source.get_node(original)),
                NodePosition::from_node(reparsed.get_node(parsed))
            );
        }
        assert_eq!(
            code_metadata(&reparsed),
            [
                fence_data("first"),
                fence_data("second"),
                None,
                fence_data("third")
            ]
        );
        assert!(
            hast_arena_to_html(&reparsed)
                .starts_with("<pre><code class=\"language-js\">x\n</code></pre><table>")
        );
        assert_eq!(
            code_metadata(&source),
            [
                fence_data("first"),
                fence_data("second"),
                fence_data("third")
            ]
        );
    }

    #[test]
    fn raw_reparse_declines_positions_for_ambiguous_raw_children() {
        for raw in ["</span>", "<!--", "<script>", "<em>x</em>"] {
            let mut b = ArenaBuilder::<Hast>::new("source".to_string());
            b.open_node(HastNodeType::Root as u8);
            let span = open_element(&mut b, "span", &[]);
            let position = NodePosition {
                start_offset: 0,
                end_offset: 6,
                start_line: 1,
                start_column: 1,
                end_line: 1,
                end_column: 7,
            };
            b.arena_mut().set_position(span, position);
            add_raw_node(&mut b, raw);
            b.close_node();
            b.close_node();
            let reparsed = raw_to_hast_arena(&b.finish());
            let span = reparsed.get_children(0)[0];
            assert_eq!(
                NodePosition::from_node(reparsed.get_node(span)),
                if raw == "<em>x</em>" {
                    position
                } else {
                    NodePosition::default()
                },
                "{raw}"
            );
        }
    }

    #[test]
    fn raw_reparse_declines_raw_text_positions_when_text_becomes_markup() {
        for text in ["</script>", "a<b"] {
            let mut b = ArenaBuilder::<Hast>::new(text.to_string());
            b.open_node(HastNodeType::Root as u8);
            let script = open_element(&mut b, "script", &[]);
            let position = NodePosition {
                start_offset: 0,
                end_offset: text.len() as u32,
                start_line: 1,
                start_column: 1,
                end_line: 1,
                end_column: text.len() as u32 + 1,
            };
            b.arena_mut().set_position(script, position);
            let value = b.alloc_string(text);
            b.add_leaf_with_position(HastNodeType::Text as u8, position, &value.as_bytes());
            b.close_node();
            b.close_node();
            let reparsed = raw_to_hast_arena(&b.finish());
            let script = reparsed.get_children(0)[0];
            assert_eq!(
                NodePosition::from_node(reparsed.get_node(script)),
                if text == "a<b" {
                    position
                } else {
                    NodePosition::default()
                },
                "{text}"
            );
        }
    }

    #[test]
    fn raw_reparse_does_not_overstate_raw_void_element_positions() {
        for raw in ["<input checked>", "<input checked></div>"] {
            let mut b = ArenaBuilder::<Hast>::new(raw.to_string());
            b.open_node(HastNodeType::Root as u8);
            let value = b.alloc_string(raw);
            let position = NodePosition {
                start_offset: 0,
                end_offset: raw.len() as u32,
                start_line: 1,
                start_column: 1,
                end_line: 1,
                end_column: raw.len() as u32 + 1,
            };
            b.add_leaf_with_position(HastNodeType::Raw as u8, position, &value.as_bytes());
            b.close_node();
            let reparsed = raw_to_hast_arena(&b.finish());
            let input = reparsed.get_children(0)[0];
            assert_eq!(
                NodePosition::from_node(reparsed.get_node(input)),
                if raw == "<input checked>" {
                    position
                } else {
                    NodePosition::default()
                },
                "{raw}"
            );
        }
    }

    #[test]
    fn raw_reparse_does_not_give_coalesced_text_a_partial_position() {
        let mut b = ArenaBuilder::<Hast>::new("before".to_string());
        b.open_node(HastNodeType::Root as u8);
        let value = b.alloc_string("before");
        let text = b.add_leaf_with_position(
            HastNodeType::Text as u8,
            NodePosition {
                start_offset: 0,
                end_offset: 6,
                start_line: 1,
                start_column: 1,
                end_line: 1,
                end_column: 7,
            },
            &value.as_bytes(),
        );
        add_raw_node(&mut b, "after");
        b.close_node();
        let source = b.finish();
        let reparsed = raw_to_hast_arena(&source);
        let merged = reparsed.get_children(0)[0];
        assert_eq!(crate::hast::text_content(&reparsed, merged), "beforeafter");
        assert_eq!(
            NodePosition::from_node(reparsed.get_node(merged)),
            NodePosition::default()
        );
        assert_ne!(
            NodePosition::from_node(source.get_node(text)),
            NodePosition::default()
        );
    }

    #[test]
    fn raw_reparse_does_not_reassign_metadata_from_swallowed_fences() {
        for (open, close) in [
            ("<script>", "</script>"),
            ("<!--", "-->"),
            ("<textarea>", "</textarea>"),
        ] {
            let mut b = ArenaBuilder::<Hast>::new(String::new());
            b.open_node(HastNodeType::Root as u8);
            add_raw_node(&mut b, open);
            add_fence(&mut b, "swallowed");
            add_raw_node(&mut b, close);
            add_raw_node(&mut b, "<pre><code class=language-js>x\n</code></pre>");
            add_fence(&mut b, "survivor");
            b.close_node();
            let reparsed = raw_to_hast_arena(&b.finish());
            assert_eq!(
                code_metadata(&reparsed),
                [None, fence_data("survivor")],
                "{open}"
            );
        }
    }

    #[test]
    fn raw_reparse_does_not_claim_tags_begun_in_raw_html() {
        for prefix in [
            "<code ",
            "<code class=language-js ",
            "<code title=\"",
            "<code title=",
            "<code /",
            "<!--",
            "<script>",
        ] {
            let mut b = ArenaBuilder::<Hast>::new(String::new());
            b.open_node(HastNodeType::Root as u8);
            add_raw_node(&mut b, prefix);
            add_code_with_data(&mut b, "not-an-original-token");
            b.close_node();
            let reparsed = raw_to_hast_arena(&b.finish());
            assert!(
                code_metadata(&reparsed).iter().all(Option::is_none),
                "{prefix}"
            );
        }
    }

    #[test]
    fn raw_reparse_does_not_give_metadata_to_formatting_clones() {
        let mut b = ArenaBuilder::<Hast>::new(String::new());
        b.open_node(HastNodeType::Root as u8);
        open_element(&mut b, "pre", &[]);
        let code = open_element(&mut b, "code", &[]);
        b.arena_mut()
            .set_node_data(code, br#"{"lang":"js","meta":"original"}"#.to_vec());
        b.arena_mut().set_position(
            code,
            NodePosition {
                start_offset: 10,
                end_offset: 20,
                start_line: 1,
                start_column: 11,
                end_line: 1,
                end_column: 21,
            },
        );
        add_raw_node(&mut b, "a<p>b");
        b.close_node();
        b.close_node();
        add_raw_node(&mut b, "</p><code><p>raw");
        add_fence(&mut b, "next");
        b.close_node();
        let reparsed = raw_to_hast_arena(&b.finish());
        let metadata = code_metadata(&reparsed);
        assert!(metadata.len() > 3, "formatting reconstruction must occur");
        assert_eq!(metadata[0], fence_data("original"));
        assert_eq!(metadata.last(), Some(&fence_data("next")));
        assert!(metadata[1..metadata.len() - 1].iter().all(Option::is_none));
        for id in 0..reparsed.len() as u32 {
            if reparsed.get_node(id).node_type == HastNodeType::Element as u8
                && reparsed.get_str(decode_element_tag(reparsed.get_type_data(id))) == "code"
            {
                assert_eq!(
                    NodePosition::from_node(reparsed.get_node(id)),
                    NodePosition::default(),
                    "split originals and parser clones have no reliable full-source span"
                );
            }
        }
    }

    #[cfg(feature = "mdx")]
    #[test]
    fn raw_reparse_keeps_fence_data_inside_nested_mdx_elements() {
        let mut b = ArenaBuilder::<Hast>::new(String::new());
        b.open_node(HastNodeType::Root as u8);
        open_mdx_element(&mut b, "Outer");
        open_mdx_element(&mut b, "Inner");
        add_fence(&mut b, "nested");
        b.close_node();
        b.close_node();
        b.close_node();
        let reparsed = raw_to_hast_arena(&b.finish());
        assert_eq!(code_metadata(&reparsed), [fence_data("nested")]);
    }

    #[cfg(feature = "mdx")]
    fn add_mdx_foo(b: &mut ArenaBuilder<Hast>) {
        open_mdx_element(b, "Foo");
        b.close_node();
    }

    /// Open an attribute-less MDX JSX element; the caller closes it.
    #[cfg(feature = "mdx")]
    fn open_mdx_element(b: &mut ArenaBuilder<Hast>, name: &str) {
        let name = b.alloc_string(name);
        let mdx = b.open_node(HastNodeType::MdxJsxElement as u8);
        let data = encode_mdx_jsx_element_data(name, &[], true);
        b.arena_mut().set_type_data(mdx, &data);
    }

    /// Raw MathML inside an MDX `<math>` element keeps self-closing elements
    /// closed and preserves following siblings.
    #[cfg(feature = "mdx")]
    #[test]
    fn raw_reparse_keeps_mathml_self_closing_elements_inside_mdx_math() {
        let mut b = ArenaBuilder::<Hast>::new(String::new());
        b.open_node(HastNodeType::Root as u8);
        open_mdx_element(&mut b, "math");
        add_raw_node(&mut b, r#"<mspace width="1em"/><mi>x</mi>"#);
        b.close_node(); // </math>
        b.close_node(); // </root>

        let reparsed = raw_to_hast_arena(&b.finish());
        let math = reparsed.get_children(0)[0];
        let children = reparsed.get_children(math);
        assert_eq!(
            children
                .iter()
                .map(|&id| reparsed.get_str(decode_element_tag(reparsed.get_type_data(id))))
                .collect::<Vec<_>>(),
            ["mspace", "mi"]
        );
        assert!(reparsed.get_children(children[0]).is_empty());
    }

    /// Raw HTML inside an MDX `<svg>` element reparses with the SVG schema,
    /// like raw HTML inside a real `<svg>` (#249).
    #[cfg(feature = "mdx")]
    #[test]
    fn raw_reparse_keeps_svg_schema_inside_mdx_svg_element() {
        let mut b = ArenaBuilder::<Hast>::new(String::new());
        b.open_node(HastNodeType::Root as u8);
        open_mdx_element(&mut b, "svg");
        add_raw_node(&mut b, r#"<path fill-rule="evenodd" stroke-width="2"/>"#);
        b.close_node(); // </svg>
        b.close_node(); // </root>

        let reparsed = raw_to_hast_arena(&b.finish());
        assert_eq!(
            props_of(&reparsed, "path"),
            [
                ("fillRule".into(), PROP_STRING, "evenodd".into()),
                ("strokeWidth".into(), PROP_STRING, "2".into()),
            ]
        );
    }

    /// Raw HTML inside an MDX element that is not `<svg>` keeps the HTML
    /// schema: an SVG-only attribute passes through unknown rather than being
    /// camel-cased.
    #[cfg(feature = "mdx")]
    #[test]
    fn raw_reparse_keeps_html_schema_inside_non_svg_mdx_element() {
        let mut b = ArenaBuilder::<Hast>::new(String::new());
        b.open_node(HastNodeType::Root as u8);
        open_mdx_element(&mut b, "Foo");
        add_raw_node(&mut b, r#"<path fill-rule="evenodd"/>"#);
        b.close_node(); // </Foo>
        b.close_node(); // </root>

        let reparsed = raw_to_hast_arena(&b.finish());
        assert_eq!(
            props_of(&reparsed, "path"),
            [("fill-rule".into(), PROP_STRING, "evenodd".into())]
        );
    }

    /// Ordinary HTML inside an MDX `<svg>` element still parses as HTML: the
    /// element breaks out of the foreign content and keeps the HTML schema.
    #[cfg(feature = "mdx")]
    #[test]
    fn raw_reparse_keeps_html_elements_inside_mdx_svg_element() {
        let mut b = ArenaBuilder::<Hast>::new(String::new());
        b.open_node(HastNodeType::Root as u8);
        open_mdx_element(&mut b, "svg");
        add_raw_node(&mut b, r#"<p class="a">x</p>"#);
        b.close_node(); // </svg>
        b.close_node(); // </root>

        let reparsed = raw_to_hast_arena(&b.finish());
        assert_eq!(tags(&reparsed), ["p"]);
        assert_eq!(
            props_of(&reparsed, "p"),
            [("className".into(), PROP_SPACE_SEP, "a".into())]
        );
    }

    /// A hast element's SVG-cased property inside an MDX `<svg>` element is
    /// serialized with the SVG schema, so the reparse reads it back intact.
    #[cfg(feature = "mdx")]
    #[test]
    fn raw_reparse_serializes_svg_properties_inside_mdx_svg_element() {
        let mut b = ArenaBuilder::<Hast>::new(String::new());
        b.open_node(HastNodeType::Root as u8);
        open_mdx_element(&mut b, "svg");
        open_element(&mut b, "path", &[("fillRule", PROP_STRING, "evenodd")]);
        b.close_node(); // </path>
        b.close_node(); // </svg>
        b.close_node(); // </root>

        let reparsed = raw_to_hast_arena(&b.finish());
        assert_eq!(
            props_of(&reparsed, "path"),
            [("fillRule".into(), PROP_STRING, "evenodd".into())]
        );
    }

    /// The SVG context is sticky through an MDX element nested inside an MDX
    /// `<svg>` element, as it is for descendants of a real `<svg>`.
    #[cfg(feature = "mdx")]
    #[test]
    fn raw_reparse_keeps_svg_schema_across_nested_mdx_elements() {
        let mut b = ArenaBuilder::<Hast>::new(String::new());
        b.open_node(HastNodeType::Root as u8);
        open_mdx_element(&mut b, "svg");
        open_mdx_element(&mut b, "Foo");
        add_raw_node(&mut b, r#"<path fill-rule="evenodd"/>"#);
        b.close_node(); // </Foo>
        b.close_node(); // </svg>
        b.close_node(); // </root>

        let reparsed = raw_to_hast_arena(&b.finish());
        assert_eq!(
            props_of(&reparsed, "path"),
            [("fillRule".into(), PROP_STRING, "evenodd".into())]
        );
    }

    /// An MDX element stitched back under a raw `<svg>` inherits that
    /// element's namespace for its own raw children.
    #[cfg(feature = "mdx")]
    #[test]
    fn raw_reparse_keeps_svg_schema_for_mdx_element_inside_raw_svg() {
        let mut b = ArenaBuilder::<Hast>::new(String::new());
        b.open_node(HastNodeType::Root as u8);
        add_raw_node(&mut b, "<svg>");
        open_mdx_element(&mut b, "Foo");
        add_raw_node(&mut b, r#"<path fill-rule="evenodd"/>"#);
        b.close_node(); // </Foo>
        add_raw_node(&mut b, "</svg>");
        b.close_node(); // </root>

        let reparsed = raw_to_hast_arena(&b.finish());
        assert_eq!(tags(&reparsed), ["svg", "path"]);
        assert_eq!(
            props_of(&reparsed, "path"),
            [("fillRule".into(), PROP_STRING, "evenodd".into())]
        );
    }

    /// A raw `<foreignObject>` is an HTML integration point: an MDX element
    /// stitched back under it parses its own raw children as HTML, just as
    /// the parser treats the element's direct children.
    #[cfg(feature = "mdx")]
    #[test]
    fn raw_reparse_exits_svg_schema_for_mdx_element_inside_raw_foreign_object() {
        let mut b = ArenaBuilder::<Hast>::new(String::new());
        b.open_node(HastNodeType::Root as u8);
        add_raw_node(&mut b, "<svg><foreignObject>");
        open_mdx_element(&mut b, "Foo");
        add_raw_node(&mut b, r#"<path fill-rule="evenodd"/>"#);
        b.close_node(); // </Foo>
        add_raw_node(&mut b, "</foreignObject></svg>");
        b.close_node(); // </root>

        let reparsed = raw_to_hast_arena(&b.finish());
        assert_eq!(tags(&reparsed), ["svg", "foreignObject", "path"]);
        assert_eq!(
            props_of(&reparsed, "path"),
            [("fill-rule".into(), PROP_STRING, "evenodd".into())]
        );
    }

    /// An MDX `<foreignObject>` inside an MDX `<svg>` likewise switches its
    /// raw children back to the HTML schema.
    #[cfg(feature = "mdx")]
    #[test]
    fn raw_reparse_exits_svg_schema_inside_mdx_foreign_object() {
        let mut b = ArenaBuilder::<Hast>::new(String::new());
        b.open_node(HastNodeType::Root as u8);
        open_mdx_element(&mut b, "svg");
        open_mdx_element(&mut b, "foreignObject");
        add_raw_node(&mut b, r#"<path fill-rule="evenodd"/>"#);
        b.close_node(); // </foreignObject>
        b.close_node(); // </svg>
        b.close_node(); // </root>

        let reparsed = raw_to_hast_arena(&b.finish());
        assert_eq!(
            props_of(&reparsed, "path"),
            [("fill-rule".into(), PROP_STRING, "evenodd".into())]
        );
    }

    /// A stitch-like comment authored in raw HTML must survive as an ordinary
    /// comment, not be swapped for (and duplicate) the preserved MDX node.
    #[cfg(feature = "mdx")]
    #[test]
    fn raw_reparse_ignores_forged_stitch_markers() {
        let mut b = ArenaBuilder::<Hast>::new(String::new());
        b.open_node(HastNodeType::Root as u8);
        add_raw_node(&mut b, "<!--satteri:stitch:0-->");
        add_mdx_foo(&mut b);
        b.close_node();
        let reparsed = raw_to_hast_arena(&b.finish());

        let children = reparsed.get_children(0);
        assert_eq!(children.len(), 2, "comment + MDX node, nothing duplicated");
        assert_eq!(
            reparsed.get_node(children[0]).node_type,
            HastNodeType::Comment as u8
        );
        assert_eq!(
            reparsed.get_str(decode_text_data(reparsed.get_type_data(children[0]))),
            "satteri:stitch:0",
            "the forged comment survives verbatim"
        );
        assert_eq!(
            reparsed.get_node(children[1]).node_type,
            HastNodeType::MdxJsxElement as u8
        );
    }

    /// An MDX node between an unclosed raw `<script>` and its close tag cannot
    /// be preserved (its placeholder is swallowed as script text), but the
    /// marker must not leak into the output.
    #[cfg(feature = "mdx")]
    #[test]
    fn raw_reparse_scrubs_markers_swallowed_by_raw_text_elements() {
        let mut b = ArenaBuilder::<Hast>::new(String::new());
        b.open_node(HastNodeType::Root as u8);
        add_raw_node(&mut b, "<script>alert(1)");
        add_mdx_foo(&mut b);
        add_raw_node(&mut b, "</script>");
        b.close_node();
        let reparsed = raw_to_hast_arena(&b.finish());

        let out = hast_arena_to_html(&reparsed);
        assert!(
            !out.contains("satteri:stitch"),
            "marker text must not leak: {out}"
        );
        assert!(
            out.contains("<script>alert(1)</script>"),
            "script content is restored exactly: {out}"
        );
    }

    /// An MDX node between a raw chunk ending mid-tag and the chunk closing
    /// the tag: the marker becomes attribute junk, which must be dropped.
    #[cfg(feature = "mdx")]
    #[test]
    fn raw_reparse_scrubs_markers_swallowed_into_tags() {
        let mut b = ArenaBuilder::<Hast>::new(String::new());
        b.open_node(HastNodeType::Root as u8);
        add_raw_node(&mut b, "<div ");
        add_mdx_foo(&mut b);
        add_raw_node(&mut b, "class=\"x\">hi</div>");
        b.close_node();
        let reparsed = raw_to_hast_arena(&b.finish());

        let out = hast_arena_to_html(&reparsed);
        assert!(
            !out.contains("satteri:stitch"),
            "marker text must not leak: {out}"
        );
        assert!(
            props_of(&reparsed, "div").is_empty(),
            "the marker-junk attribute is dropped"
        );
    }

    /// An MDX node after an unterminated raw comment: the marker merges into
    /// that comment's contents and must be scrubbed back out.
    #[cfg(feature = "mdx")]
    #[test]
    fn raw_reparse_scrubs_markers_merged_into_unterminated_comments() {
        let mut b = ArenaBuilder::<Hast>::new(String::new());
        b.open_node(HastNodeType::Root as u8);
        add_raw_node(&mut b, "<!--oops ");
        add_mdx_foo(&mut b);
        b.close_node();
        let reparsed = raw_to_hast_arena(&b.finish());

        let out = hast_arena_to_html(&reparsed);
        assert!(
            !out.contains("satteri:stitch"),
            "marker text must not leak: {out}"
        );
        let comment = reparsed.get_children(0)[0];
        assert_eq!(
            reparsed.get_node(comment).node_type,
            HastNodeType::Comment as u8
        );
        assert_eq!(
            reparsed.get_str(decode_text_data(reparsed.get_type_data(comment))),
            "oops "
        );
    }

    #[test]
    fn wrap_arena_single_element() {
        let arena = html_fragment_to_wrap_arena("  <div class=\"x\"><a href=\"#\">#</a></div>\n")
            .expect("single element must parse");
        assert_eq!(arena.get_node(0).node_type, HastNodeType::Element as u8);
        assert_eq!(
            arena.get_str(decode_element_tag(arena.get_type_data(0))),
            "div"
        );
        let children = arena.get_children(0);
        assert_eq!(children.len(), 1);
        assert_eq!(
            arena.get_str(decode_element_tag(arena.get_type_data(children[0]))),
            "a"
        );
    }

    /// Template-context parsing keeps table parts; document parsing would
    /// foster-parent them away.
    #[test]
    fn wrap_arena_accepts_table_parts() {
        let arena = html_fragment_to_wrap_arena("<tr></tr>").expect("tr must parse");
        assert_eq!(
            arena.get_str(decode_element_tag(arena.get_type_data(0))),
            "tr"
        );
    }

    #[test]
    fn wrap_arena_rejects_non_single_element() {
        for html in ["hello", "<i></i><b></b>", "<!--x--><div></div>", "", "   "] {
            let err = html_fragment_to_wrap_arena(html).expect_err(html);
            assert!(err.contains("exactly one element"), "{html}: {err}");
        }
    }

    #[test]
    fn wrap_arena_rejects_void_elements() {
        let err = html_fragment_to_wrap_arena("<img src=\"x.png\">").expect_err("void");
        assert!(err.contains("void element"), "{err}");
    }
}
