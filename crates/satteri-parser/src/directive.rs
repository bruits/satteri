use satteri_arena::{DocumentBuilder, Mdast, StringRef};
use satteri_ast::mdast::{MdastNodeType, encode_directive_data};

use crate::block::{Block, Blocks, Kind};

/// Byte ranges of one directive's parts; `label` and `attributes` exclude their brackets.
#[derive(Clone, Copy)]
pub(crate) struct Parts {
    pub name_end: usize,
    pub label: Option<(usize, usize)>,
    pub attributes: Option<(usize, usize)>,
    pub end: usize,
}

pub(crate) fn parse(bytes: &[u8], start: usize) -> Option<Parts> {
    let name_end = name_end(bytes, start)?;
    let mut end = name_end;
    let mut label = None;
    if bytes.get(end) == Some(&b'[')
        && let Some(close) = label_close(bytes, end)
    {
        label = Some((end + 1, close));
        end = close + 1;
    }
    let mut attributes = None;
    if bytes.get(end) == Some(&b'{')
        && let Some(close) = attributes_close(bytes, end)
    {
        attributes = Some((end + 1, close));
        end = close + 1;
    }
    Some(Parts {
        name_end,
        label,
        attributes,
        end,
    })
}

/// Only an ASCII name lets a directive interrupt a paragraph.
pub(crate) fn interrupts(rest: &[u8]) -> bool {
    let colons = colon_run(rest, 0);
    if colons < 2 || !rest.get(colons).is_some_and(u8::is_ascii_alphanumeric) {
        return false;
    }
    let mut end = colons;
    while rest
        .get(end)
        .is_some_and(|&c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
    {
        end += 1;
    }
    !matches!(rest[end - 1], b'-' | b'_')
}

pub(crate) fn colon_run(bytes: &[u8], start: usize) -> usize {
    bytes[start.min(bytes.len())..]
        .iter()
        .take_while(|&&c| c == b':')
        .count()
}

fn char_at(bytes: &[u8], at: usize) -> Option<(char, usize)> {
    let lead = *bytes.get(at)?;
    if lead < 0x80 {
        return Some((lead as char, 1));
    }
    let len = match lead {
        0xF0.. => 4,
        0xE0.. => 3,
        _ => 2,
    };
    let c = std::str::from_utf8(bytes.get(at..at + len)?)
        .ok()?
        .chars()
        .next()?;
    Some((c, len))
}

fn name_end(bytes: &[u8], start: usize) -> Option<usize> {
    let (first, len) = char_at(bytes, start)?;
    let starts = if first.is_ascii() {
        first.is_ascii_alphanumeric()
    } else {
        unicode_id_start::is_id_start(first)
    };
    if !starts {
        return None;
    }
    let mut end = start + len;
    while let Some((c, len)) = char_at(bytes, end) {
        let continues = if c.is_ascii() {
            c.is_ascii_alphanumeric() || c == '-' || c == '_'
        } else {
            unicode_id_start::is_id_continue(c)
        };
        if !continues {
            break;
        }
        end += len;
    }
    (!matches!(bytes[end - 1], b'-' | b'_')).then_some(end)
}

fn label_close(bytes: &[u8], open: usize) -> Option<usize> {
    let mut depth = 1u32;
    let mut i = open + 1;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' if i + 1 < bytes.len() => {
                i += 2;
                continue;
            }
            b'[' => depth += 1,
            b']' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            b'\n' | b'\r' => return None,
            _ => {}
        }
        i += 1;
    }
    None
}

fn attributes_close(bytes: &[u8], open: usize) -> Option<usize> {
    let mut i = open + 1;
    let mut quote = None;
    loop {
        let c = *bytes.get(i)?;
        match (quote, c) {
            (_, b'\\') if i + 1 < bytes.len() => i += 2,
            (Some(q), c) if c == q => {
                quote = None;
                i += 1;
            }
            (Some(_), _) => i += 1,
            (None, b'\'' | b'"') => {
                quote = Some(c);
                i += 1;
            }
            (None, b'}') => return Some(i),
            (None, b'\n' | b'\r') => return None,
            (None, _) => i += 1,
        }
    }
}

#[derive(Clone)]
enum Text {
    Lit(&'static str),
    Src(usize, usize),
    Owned(String),
}

impl Text {
    fn get<'t>(&'t self, text: &'t str) -> &'t str {
        match self {
            Text::Lit(s) => s,
            Text::Src(a, e) => &text[*a..*e],
            Text::Owned(s) => s,
        }
    }
}

fn is_shortcut_end(c: u8) -> bool {
    matches!(c, b'#' | b'.' | b'}' | b' ' | b'\t')
}

/// A later key replaces an earlier value in place, except that classes join.
fn set_attribute(text: &str, attrs: &mut Vec<(Text, Text)>, key: Text, value: Text) {
    let name = key.get(text);
    match attrs.iter_mut().find(|(k, _)| k.get(text) == name) {
        Some((_, existing)) if name == "class" => {
            *existing = Text::Owned(format!("{} {}", existing.get(text), value.get(text)));
        }
        Some((_, existing)) => *existing = value,
        None => attrs.push((key, value)),
    }
}

fn attributes(text: &str, start: usize, end: usize) -> Vec<(Text, Text)> {
    let bytes = text.as_bytes();
    let mut attrs = Vec::new();
    let mut i = start;
    while i < end {
        match bytes[i] {
            b' ' | b'\t' => i += 1,
            shortcut @ (b'#' | b'.') => {
                i += 1;
                let value_start = i;
                while i < end && !is_shortcut_end(bytes[i]) {
                    i += 1;
                }
                if i > value_start {
                    let key = if shortcut == b'#' { "id" } else { "class" };
                    set_attribute(text, &mut attrs, Text::Lit(key), Text::Src(value_start, i));
                }
            }
            _ => {
                let name_start = i;
                while i < end
                    && (bytes[i].is_ascii_alphanumeric()
                        || matches!(bytes[i], b'-' | b'.' | b':' | b'_'))
                {
                    i += 1;
                }
                if i == name_start {
                    i += 1;
                    continue;
                }
                let key = Text::Src(name_start, i);
                if i >= end || bytes[i] != b'=' {
                    set_attribute(text, &mut attrs, key, Text::Src(i, i));
                    continue;
                }
                i += 1;
                if i < end && matches!(bytes[i], b'"' | b'\'') {
                    let quote = bytes[i];
                    i += 1;
                    let value_start = i;
                    while i < end && bytes[i] != quote {
                        if bytes[i] == b'\\' && i + 1 < end {
                            i += 1;
                        }
                        i += 1;
                    }
                    let value = Text::Src(value_start, i.min(end));
                    if i < end {
                        i += 1;
                    }
                    set_attribute(text, &mut attrs, key, value);
                } else {
                    let value_start = i;
                    while i < end && !matches!(bytes[i], b' ' | b'\t' | b'}') {
                        i += 1;
                    }
                    set_attribute(text, &mut attrs, key, Text::Src(value_start, i));
                }
            }
        }
    }
    attrs
}

pub(crate) fn encode<'a>(
    text: &str,
    name: (usize, usize),
    attrs: Option<(usize, usize)>,
    b: &mut DocumentBuilder<'a, Mdast>,
    mut src_ref: impl FnMut(&mut DocumentBuilder<'a, Mdast>, usize, usize) -> StringRef,
) -> Vec<u8> {
    let name = src_ref(b, name.0, name.1);
    let Some((start, end)) = attrs else {
        return encode_directive_data(name, &[]);
    };
    let attrs = attributes(text, start, end);
    let mut resolve = |b: &mut DocumentBuilder<'a, Mdast>, t: &Text| match t {
        Text::Src(a, e) if a < e => src_ref(b, *a, *e),
        Text::Src(..) => StringRef::empty(),
        Text::Lit(s) => b.alloc_string(s),
        Text::Owned(s) => b.alloc_string(s),
    };
    let pairs: Vec<(StringRef, StringRef)> = attrs
        .iter()
        .map(|(k, v)| (resolve(b, k), resolve(b, v)))
        .collect();
    encode_directive_data(name, &pairs)
}

/// Node type and data for a directive block; a container's label is a plain paragraph.
pub(crate) fn block_node<'a, 'd>(
    source: &'a str,
    blocks: &Blocks,
    block: &Block,
    b: &mut DocumentBuilder<'a, Mdast>,
    data: &'d mut Vec<u8>,
) -> (u8, &'d [u8]) {
    let node_type = match block.kind {
        Kind::LeafDirective => MdastNodeType::LeafDirective,
        Kind::ContainerDirective => MdastNodeType::ContainerDirective,
        _ => return (MdastNodeType::Paragraph as u8, &[]),
    };
    let name = blocks.infos[block.aux as usize];
    let attrs = blocks.infos[block.aux as usize + 1];
    let attrs = (attrs.end > 0).then_some((attrs.start as usize, attrs.end as usize));
    *data = encode(
        source,
        (name.start as usize, name.end as usize),
        attrs,
        b,
        |_, a, e| StringRef::new(a as u32, (e - a) as u32),
    );
    (node_type as u8, data)
}

pub(crate) fn mark_label(b: &mut DocumentBuilder<'_, Mdast>, id: u32) {
    b.arena_mut()
        .set_node_data(id, b"{\"directiveLabel\":true}".to_vec());
}
