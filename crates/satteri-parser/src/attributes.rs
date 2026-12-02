use satteri_arena::{DocumentBuilder, Mdast, NodePosition, StringRef};
use satteri_ast::mdast::MdastNodeType;

use crate::block::{Blocks, DESCRIPTION_TERM, EMPTY_LAST_LINE, HAS_ATTRIBUTES, HEADING_TAIL};

/// Entries keep source order: a key keeps its first place, a later `id` or key replaces the value, later classes join the first.
#[derive(Default)]
pub(crate) struct Attributes<'a> {
    entries: Vec<Entry<'a>>,
}

enum Entry<'a> {
    Id(&'a str),
    Classes(Vec<&'a str>),
    Other(&'a str, Option<&'a str>),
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
        for entry in &mut self.entries {
            if let Entry::Id(id) = entry {
                *id = value;
                return;
            }
        }
        self.entries.push(Entry::Id(value));
    }

    fn add_class(&mut self, value: &'a str) {
        for entry in &mut self.entries {
            if let Entry::Classes(classes) = entry {
                classes.push(value);
                return;
            }
        }
        self.entries.push(Entry::Classes(vec![value]));
    }

    fn set_other(&mut self, key: &'a str, value: Option<&'a str>) {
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

    fn encode(&self) -> Vec<u8> {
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

#[cold]
#[inline(never)]
pub(crate) fn apply(
    source: &str,
    block_flags: u8,
    blocks: &Blocks,
    cursor: &mut usize,
    node: u32,
    b: &mut DocumentBuilder<'_, Mdast>,
    text_ends: &mut Vec<TextEnd>,
) {
    if block_flags & DESCRIPTION_TERM != 0 {
        b.arena_mut().nodes[node as usize].node_type = MdastNodeType::DescriptionTerm as u8;
        if block_flags & HAS_ATTRIBUTES == 0 {
            return;
        }
    }
    let entries = &blocks.attributes;
    let owner = entries[*cursor].0;
    let mut merged: Option<Attributes<'_>> = None;
    while let Some(&(record, span)) = entries.get(*cursor)
        && record == owner
    {
        *cursor += 1;
        if let Some(attributes) = Attributes::parse(&source[span.start as usize..span.end as usize])
        {
            match &mut merged {
                Some(m) => m.merge(attributes),
                None => merged = Some(attributes),
            }
        }
    }
    if let Some(attributes) = merged {
        b.arena_mut().set_node_data(node, attributes.encode());
    }
    let block = &blocks.items[owner as usize];
    if block.flags & EMPTY_LAST_LINE != 0 {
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
        text_ends.push(TextEnd {
            heading: node,
            tail_start,
            end,
        });
    }
}

pub(crate) struct TextEnd {
    heading: u32,
    tail_start: u32,
    end: u32,
}

/// A block alone on a heading's last line leaves the line ending before it, which then reaches the block's line.
#[cold]
#[inline(never)]
pub(crate) fn extend_text_ends(
    source: &str,
    text_ends: &[TextEnd],
    b: &mut DocumentBuilder<'_, Mdast>,
) {
    for t in text_ends {
        let doc = b.arena_ref();
        let Some(&text) = doc
            .get_children(t.heading)
            .iter()
            .rev()
            .find(|&&c| doc.get_node(c).start_offset < t.tail_start)
        else {
            continue;
        };
        let node = *doc.get_node(text);
        if node.node_type != MdastNodeType::Text as u8 || node.end_offset >= t.end {
            continue;
        }
        let mut data = doc.get_type_data(text).to_vec();
        if t.tail_start < t.end {
            let mut value = doc.get_str(StringRef::from_bytes(&data)).to_string();
            value.push_str(&source[t.tail_start as usize..t.end as usize]);
            data = b.alloc_string(&value).as_bytes().to_vec();
        }
        let position = NodePosition {
            start_offset: node.start_offset,
            end_offset: t.end,
            ..NodePosition::default()
        };
        b.update_leaf(text, position, &data);
    }
}
