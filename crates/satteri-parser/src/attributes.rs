use std::collections::hash_map;

use rustc_hash::FxHashMap;
use satteri_arena::{DocumentBuilder, Mdast, NodePosition, StringRef};
use satteri_ast::mdast::MdastNodeType;

use crate::Span;
use crate::block::{
    Block, Blocks, DEFERRED_ATTRIBUTES, DESCRIPTION_TERM, EMPTY_LAST_LINE, HEADING_TAIL, Kind,
    UNCHECKED,
};
use crate::inline::Inlines;
use crate::inline::scan::{scan_entity, unescape};

/// Entries keep source order: a key keeps its first place, a later `id` or key replaces the value, later classes join the first.
#[derive(Default)]
pub(crate) struct Attributes<'a> {
    entries: Vec<Entry<'a>>,
    /// Where each key's entry sits, once there are too many entries to search one by one.
    index: Option<Box<FxHashMap<Key<'a>, usize>>>,
}

const SEARCHED_ENTRIES: usize = 8;

enum Entry<'a> {
    Id(&'a str),
    Classes(Vec<&'a str>),
    Other(&'a str, Option<&'a str>),
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Key<'a> {
    Id,
    Classes,
    Other(&'a str),
}

impl<'a> Entry<'a> {
    fn key(&self) -> Key<'a> {
        match *self {
            Entry::Id(_) => Key::Id,
            Entry::Classes(_) => Key::Classes,
            Entry::Other(key, _) => Key::Other(key),
        }
    }
}

impl<'a> Attributes<'a> {
    /// `None` unless every token is an attribute, so other `{...}` text is left alone.
    pub(crate) fn parse(inside: &'a str) -> Option<Self> {
        let mut attributes = Self::default();
        let bytes = inside.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i].is_ascii_whitespace() {
                i += 1;
                continue;
            }
            let start = i;
            let mut quote = None;
            while i < bytes.len() {
                let b = bytes[i];
                if let Some(q) = quote {
                    if b == q {
                        quote = None;
                    }
                } else if (b == b'"' || b == b'\'') && i > start && bytes[i - 1] == b'=' {
                    quote = Some(b);
                } else if b.is_ascii_whitespace() {
                    break;
                }
                i += 1;
            }
            let token = &inside[start..i];
            if token.len() <= 1 {
                continue;
            }
            match token.as_bytes()[0] {
                b'#' => attributes.set_id(&token[1..]),
                b'.' => attributes.add_class(&token[1..]),
                _ => match token.split_once('=') {
                    Some((key, value)) if is_attribute_name(key) => {
                        let value = unquote(value);
                        match key {
                            "id" => attributes.set_id(value),
                            "class" => attributes.add_class(value),
                            _ => attributes.set_other(key, Some(value)),
                        }
                    }
                    None if is_attribute_name(token) => attributes.set_other(token, None),
                    _ => return None,
                },
            }
        }
        (!attributes.entries.is_empty()).then_some(attributes)
    }

    fn set_id(&mut self, value: &'a str) {
        if self.entries.len() >= SEARCHED_ENTRIES {
            return self.set_indexed(Entry::Id(value));
        }
        for entry in &mut self.entries {
            if let Entry::Id(id) = entry {
                *id = value;
                return;
            }
        }
        self.entries.push(Entry::Id(value));
    }

    fn add_class(&mut self, value: &'a str) {
        if self.entries.len() >= SEARCHED_ENTRIES {
            return self.set_indexed(Entry::Classes(vec![value]));
        }
        for entry in &mut self.entries {
            if let Entry::Classes(classes) = entry {
                classes.push(value);
                return;
            }
        }
        self.entries.push(Entry::Classes(vec![value]));
    }

    fn set_other(&mut self, key: &'a str, value: Option<&'a str>) {
        if self.entries.len() >= SEARCHED_ENTRIES {
            return self.set_indexed(Entry::Other(key, value));
        }
        for entry in &mut self.entries {
            if let Entry::Other(existing, existing_value) = entry
                && *existing == key
            {
                *existing_value = value;
                return;
            }
        }
        self.entries.push(Entry::Other(key, value));
    }

    #[cold]
    #[inline(never)]
    fn set_indexed(&mut self, entry: Entry<'a>) {
        let entries = &self.entries;
        let index = self.index.get_or_insert_with(|| {
            Box::new(
                entries
                    .iter()
                    .enumerate()
                    .map(|(i, e)| (e.key(), i))
                    .collect(),
            )
        });
        match index.entry(entry.key()) {
            hash_map::Entry::Occupied(at) => match (&mut self.entries[*at.get()], entry) {
                (Entry::Classes(classes), Entry::Classes(later)) => classes.extend(later),
                (earlier, entry) => *earlier = entry,
            },
            hash_map::Entry::Vacant(at) => {
                at.insert(self.entries.len());
                self.entries.push(entry);
            }
        }
    }

    pub(crate) fn merge(&mut self, later: Self) {
        for entry in later.entries {
            match entry {
                Entry::Id(id) => self.set_id(id),
                Entry::Classes(classes) => {
                    for class in classes {
                        self.add_class(class);
                    }
                }
                Entry::Other(key, value) => self.set_other(key, value),
            }
        }
    }

    pub(crate) fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(64);
        out.extend_from_slice(b"{\"hProperties\":{");
        for (i, entry) in self.entries.iter().enumerate() {
            if i > 0 {
                out.push(b',');
            }
            match entry {
                Entry::Id(id) => {
                    out.extend_from_slice(b"\"id\":");
                    json_string(id, &mut out);
                }
                Entry::Classes(classes) => {
                    out.extend_from_slice(b"\"className\":[");
                    for (j, class) in classes.iter().enumerate() {
                        if j > 0 {
                            out.push(b',');
                        }
                        json_string(class, &mut out);
                    }
                    out.push(b']');
                }
                Entry::Other(key, value) => {
                    json_string(key, &mut out);
                    out.push(b':');
                    // A JSON `true` would render as `key="true"`, so a valueless key gets an empty string.
                    json_string(value.unwrap_or(""), &mut out);
                }
            }
        }
        out.extend_from_slice(b"}}");
        out
    }
}

fn json_string(s: &str, out: &mut Vec<u8>) {
    out.push(b'"');
    for &c in s.as_bytes() {
        match c {
            b'"' => out.extend_from_slice(b"\\\""),
            b'\\' => out.extend_from_slice(b"\\\\"),
            b'\n' => out.extend_from_slice(b"\\n"),
            b'\r' => out.extend_from_slice(b"\\r"),
            b'\t' => out.extend_from_slice(b"\\t"),
            c if c < 0x20 => {
                out.extend_from_slice(b"\\u00");
                out.push(b"0123456789abcdef"[(c >> 4) as usize]);
                out.push(b"0123456789abcdef"[(c & 0xf) as usize]);
            }
            c => out.push(c),
        }
    }
    out.push(b'"');
}

fn is_attribute_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_alphabetic() || matches!(c, '_' | ':' | '@'))
        && chars.all(|c| c.is_alphanumeric() || matches!(c, '_' | ':' | '.' | '@' | '-'))
}

/// An unbalanced quote stays, so malformed input round-trips literally.
fn unquote(value: &str) -> &str {
    let bytes = value.as_bytes();
    if bytes.len() >= 2 && matches!(bytes[0], b'"' | b'\'') && bytes[bytes.len() - 1] == bytes[0] {
        &value[1..value.len() - 1]
    } else {
        value
    }
}

pub(crate) fn trailing_block(text: &[u8]) -> Option<(usize, usize)> {
    let mut end = text.len();
    while end > 0 && matches!(text[end - 1], b' ' | b'\t' | b'\n' | b'\r') {
        end -= 1;
    }
    if end == 0 || text[end - 1] != b'}' {
        return None;
    }
    let close = end - 1;
    let open = text[..close]
        .iter()
        .rposition(|&b| matches!(b, b'{' | b'}' | b'<' | b'>' | b'\\' | b'\n' | b'\r'))?;
    (text[open] == b'{').then_some((open, close))
}

/// A block ends at the first `}` outside a quoted value, with no line ending or `{` before it.
pub(crate) fn block_len(bytes: &[u8]) -> Option<usize> {
    if bytes.first() != Some(&b'{') {
        return None;
    }
    let mut quote = None;
    for (i, &b) in bytes.iter().enumerate().skip(1) {
        match quote {
            _ if b == b'\n' || b == b'\r' => return None,
            Some(q) if b == q => quote = None,
            Some(_) => {}
            None => match b {
                b'}' => return Some(i + 1),
                b'{' => return None,
                b'"' | b'\'' if bytes[i - 1] == b'=' => quote = Some(b),
                _ => {}
            },
        }
    }
    None
}

/// The first `{` from `from` whose block ends exactly at `end`.
pub(crate) fn block_open(src: &[u8], from: usize, end: usize) -> Option<usize> {
    memchr::memchr_iter(b'{', &src[from..end])
        .map(|i| from + i)
        .find(|&open| block_len(&src[open..]) == Some(end - open))
}

/// Of blocks written back to back (`{.a}{.b}`), an element before the first reads them all.
pub(crate) fn chain_start(text: &str, open: usize) -> usize {
    let src = text.as_bytes();
    if open == 0 || src[open - 1] != b'}' {
        return open;
    }
    let line_start = memchr::memrchr2(b'\n', b'\r', &src[..open]).map_or(0, |i| i + 1);
    // What `block_open` from the line start gives for each end, found in one pass rather than one per block.
    let mut first_open: FxHashMap<usize, usize> = FxHashMap::default();
    for i in memchr::memchr_iter(b'{', &src[line_start..open]) {
        let at = line_start + i;
        if let Some(len) = block_len(&src[at..]) {
            first_open.entry(at + len).or_insert(at);
        }
    }
    let mut start = open;
    while start > 0
        && src[start - 1] == b'}'
        && let Some(&earlier) = first_open.get(&start)
        && Attributes::parse(&text[earlier + 1..start - 1]).is_some()
    {
        start = earlier;
    }
    start
}

/// A block is read only from text no inline construct but a directive forms in: no escape, entity, code span, HTML or math.
pub(crate) fn plain(bytes: &[u8], math: bool) -> bool {
    let backticks = memchr::memchr_iter(b'`', bytes).count();
    bytes.iter().enumerate().all(|(i, &c)| match c {
        b'\\' => !bytes.get(i + 1).is_some_and(u8::is_ascii_punctuation),
        b'`' => backticks < 2,
        b'<' => !bytes
            .get(i + 1)
            .is_some_and(|&n| n.is_ascii_alphabetic() || matches!(n, b'/' | b'!' | b'?')),
        b'&' => scan_entity(&bytes[i..]).is_none(),
        b'$' => !math,
        _ => true,
    })
}

/// An inline element ending right before `at` reads a block there before its paragraph can.
pub(crate) fn may_end_inline_element(src: &[u8], at: usize) -> bool {
    at > 0 && matches!(src[at - 1], b'*' | b'_' | b'~' | b'`' | b')' | b']' | b'>')
}

/// A block read off the end of a paragraph, heading, cell or term after the inline element that may take it first.
#[derive(Clone, Copy)]
pub(crate) struct DeferredBlock {
    pub owner: u32,
    pub item: u32,
    pub open: u32,
    pub inner: Span,
}

/// Blocks with attribute work, by node, settled once the tree is built and every node exists.
#[derive(Default)]
pub(crate) struct Placement {
    nodes: Vec<(u32, u32)>,
}

impl Placement {
    pub(crate) fn is_idle(&self) -> bool {
        self.nodes.is_empty()
    }
}

#[cold]
#[inline(never)]
pub(crate) fn before(
    blocks: &Blocks,
    record: u32,
    placement: &mut Placement,
    node: u32,
    inlines: &mut Inlines,
) {
    let block = &blocks.items[record as usize];
    placement.nodes.push((node, record));
    if !matches!(
        block.kind,
        Kind::Paragraph | Kind::Heading | Kind::TableCell
    ) {
        return;
    }
    // An attribute line after a hard break keeps the break, though it now ends the paragraph.
    inlines.keep_final_break = block.kind == Kind::Paragraph && block.flags & EMPTY_LAST_LINE != 0;
    if block.flags & DEFERRED_ATTRIBUTES != 0
        && let Some(d) = deferred_of(blocks, record)
    {
        inlines.deferred = Some(d.open);
    }
}

fn deferred_of(blocks: &Blocks, record: u32) -> Option<&DeferredBlock> {
    let i = blocks.deferred.partition_point(|d| d.owner < record);
    blocks.deferred.get(i).filter(|d| d.owner == record)
}

/// `hProperties` replaces the class GFM gives a task item or its list, so that class joins any attribute classes.
fn task_class(blocks: &Blocks, record: u32) -> Option<&'static str> {
    let b = &blocks.items[record as usize];
    match b.kind {
        Kind::ListItem => (b.tag != UNCHECKED).then_some("task-list-item"),
        Kind::List => {
            let mut depth = 0;
            for item in &blocks.items[record as usize + 1..] {
                match item.kind {
                    Kind::Close if depth == 0 => break,
                    Kind::Close => depth -= 1,
                    Kind::ListItem if depth == 0 => {
                        if item.tag != UNCHECKED {
                            return Some("contains-task-list");
                        }
                        depth += 1;
                    }
                    k if is_container(k) => depth += 1,
                    _ => {}
                }
            }
            None
        }
        _ => None,
    }
}

/// A code block's language class comes first, ahead of the attribute classes, as the language is written first.
fn code_attributes(
    source: &str,
    blocks: &Blocks,
    record: u32,
    node: u32,
    b: &mut DocumentBuilder<'_, Mdast>,
) {
    let entries = &blocks.attributes;
    let from = entries.partition_point(|&(r, _)| r < record);
    let decoded: Vec<_> = entries[from..]
        .iter()
        .take_while(|&&(r, _)| r == record)
        .map(|&(_, span)| unescape(&source[span.start as usize..span.end as usize]))
        .collect();
    let mut merged: Option<Attributes<'_>> = None;
    for inside in &decoded {
        if let Some(attributes) = Attributes::parse(inside) {
            match &mut merged {
                Some(m) => m.merge(attributes),
                None => merged = Some(attributes),
            }
        }
    }
    let Some(attributes) = merged else {
        return;
    };
    let lang = b
        .arena_ref()
        .get_str(StringRef::from_bytes(
            &b.arena_ref().get_type_data(node)[..8],
        ))
        .to_string();
    let Some(language) = lang
        .split(char::is_whitespace)
        .next()
        .filter(|w| !w.is_empty())
    else {
        b.arena_mut().set_node_data(node, attributes.encode());
        return;
    };
    let class = format!("language-{language}");
    let mut classes = Vec::new();
    let mut entries = Vec::with_capacity(attributes.entries.len() + 1);
    for entry in attributes.entries {
        match entry {
            Entry::Classes(c) => classes = c,
            other => entries.push(other),
        }
    }
    classes.push(&class);
    entries.insert(0, Entry::Classes(classes));
    b.arena_mut().set_node_data(
        node,
        Attributes {
            entries,
            index: None,
        }
        .encode(),
    );
}

#[cold]
#[inline(never)]
pub(crate) fn finish(
    source: &str,
    blocks: &Blocks,
    placement: &mut Placement,
    inlines: &mut Inlines,
    b: &mut DocumentBuilder<'_, Mdast>,
) {
    let mut targets: Vec<Target<'_>> = Vec::new();
    let nodes = std::mem::take(&mut placement.nodes);
    let (mut entry, mut deferred) = (0, 0);
    for &(node, record) in &nodes {
        let block = &blocks.items[record as usize];
        while blocks
            .attributes
            .get(entry)
            .is_some_and(|&(r, _)| r < record)
        {
            entry += 1;
        }
        while blocks
            .deferred
            .get(deferred)
            .is_some_and(|d| d.owner < record)
        {
            deferred += 1;
        }
        if block.kind == Kind::Code {
            code_attributes(source, blocks, record, node, b);
            continue;
        }
        let own = blocks.attributes[entry..]
            .iter()
            .take_while(|&&(r, _)| r == record)
            .filter_map(|&(_, span)| {
                Attributes::parse(&source[span.start as usize..span.end as usize])
            })
            .reduce(|mut a, later| {
                a.merge(later);
                a
            });
        if let Some(attributes) = own {
            targets.push((node, record, attributes));
        }
        if block.kind == Kind::Heading && block.flags & EMPTY_LAST_LINE != 0 {
            extend_heading_text(source, blocks, block, node, b);
        }
        if block.kind == Kind::Paragraph && block.flags & DESCRIPTION_TERM != 0 {
            b.arena_mut().nodes[node as usize].node_type = MdastNodeType::DescriptionTerm as u8;
        }
        if block.flags & DEFERRED_ATTRIBUTES != 0
            && let Some(d) = blocks.deferred.get(deferred).filter(|d| d.owner == record)
            && (inlines.kept.binary_search(&d.open).is_ok() || cut_plain_text(source, d, node, b))
            && let Some(attributes) =
                Attributes::parse(&source[d.inner.start as usize..d.inner.end as usize])
        {
            let (target, target_record) = if d.item == u32::MAX {
                (node, record)
            } else {
                (b.arena_ref().get_node(node).parent, d.item)
            };
            targets.push((target, target_record, attributes));
        }
        // A term ends with its text, before any attribute block taken off it.
        if block.kind == Kind::Paragraph
            && block.flags & DESCRIPTION_TERM != 0
            && let Some(&last) = b.arena_ref().get_children(node).last()
        {
            let end = b.arena_ref().get_node(last).end_offset;
            b.arena_mut().nodes[node as usize].end_offset = end;
        }
    }
    // A node's attributes merge in the order they were found: its own blocks first, then any deferred one.
    targets.sort_by_key(|t| t.0);
    let mut merged: Vec<Target<'_>> = Vec::with_capacity(targets.len());
    for target in targets {
        match merged.last_mut() {
            Some(last) if last.0 == target.0 => last.2.merge(target.2),
            _ => merged.push(target),
        }
    }
    for (node, record, mut attributes) in merged {
        if attributes
            .entries
            .iter()
            .any(|e| matches!(e, Entry::Classes(_)))
            && let Some(class) = task_class(blocks, record)
        {
            attributes.add_class(class);
        }
        b.arena_mut().set_node_data(node, attributes.encode());
    }
    inlines.deferred = None;
}

type Target<'s> = (u32, u32, Attributes<'s>);

/// The inline parser keeps a lone text node whole, so a deferred block in it is cut off here.
fn cut_plain_text(
    source: &str,
    d: &DeferredBlock,
    owner: u32,
    b: &mut DocumentBuilder<'_, Mdast>,
) -> bool {
    let doc = b.arena_ref();
    let &[text] = doc.get_children(owner) else {
        return false;
    };
    let node = *doc.get_node(text);
    if node.node_type != MdastNodeType::Text as u8
        || node.start_offset > d.open
        || node.end_offset != d.inner.end + 1
        || StringRef::from_bytes(doc.get_type_data(text))
            != StringRef::new(node.start_offset, node.end_offset - node.start_offset)
    {
        return false;
    }
    let bytes = source.as_bytes();
    let mut cut = d.open;
    while cut > node.start_offset && matches!(bytes[cut as usize - 1], b' ' | b'\t') {
        cut -= 1;
    }
    let position = NodePosition {
        start_offset: node.start_offset,
        end_offset: cut,
        ..NodePosition::default()
    };
    let value = StringRef::new(node.start_offset, cut - node.start_offset);
    b.update_leaf(text, position, &value.as_bytes());
    true
}

/// A block alone on a heading's last line leaves the line ending before it, which then reaches the block's line.
fn extend_heading_text(
    source: &str,
    blocks: &Blocks,
    block: &Block,
    heading: u32,
    b: &mut DocumentBuilder<'_, Mdast>,
) {
    let lines = block.lines(blocks);
    let (empty, tail) = match lines {
        [.., empty, tail] if block.flags & HEADING_TAIL != 0 => (*empty, Some(*tail)),
        [.., empty] => (*empty, None),
        [] => return,
    };
    let mut end = empty.start;
    let mut tail_start = u32::MAX;
    if let Some(tail) = tail {
        tail_start = tail.start;
        let bytes = source.as_bytes();
        end = tail.start;
        while end < tail.end && matches!(bytes[end as usize], b' ' | b'\t') {
            end += 1;
        }
    }
    let doc = b.arena_ref();
    let Some(&text) = doc
        .get_children(heading)
        .iter()
        .rev()
        .find(|&&c| doc.get_node(c).start_offset < tail_start)
    else {
        return;
    };
    let node = *doc.get_node(text);
    if node.node_type != MdastNodeType::Text as u8 || node.end_offset >= end {
        return;
    }
    let mut data = doc.get_type_data(text).to_vec();
    if tail_start < end {
        let mut value = doc.get_str(StringRef::from_bytes(&data)).to_string();
        value.push_str(&source[tail_start as usize..end as usize]);
        data = b.alloc_string(&value).as_bytes().to_vec();
    }
    let position = NodePosition {
        start_offset: node.start_offset,
        end_offset: end,
        ..NodePosition::default()
    };
    b.update_leaf(text, position, &data);
}

pub(crate) fn is_container(kind: Kind) -> bool {
    matches!(
        kind,
        Kind::Blockquote
            | Kind::List
            | Kind::ListItem
            | Kind::FootnoteDefinition
            | Kind::Table
            | Kind::TableRow
            | Kind::ContainerDirective
            | Kind::DescriptionList
            | Kind::DescriptionDetails
    )
}
