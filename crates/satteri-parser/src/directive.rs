use std::borrow::Cow;

use satteri_arena::{DocumentBuilder, Mdast, StringRef};
use satteri_ast::mdast::{MdastNodeType, encode_directive_data};

use crate::block::{Block, Blocks, Kind};
use crate::inline::autolink::is_js_whitespace;
use crate::inline::scan::is_punctuation;

/// Byte ranges of one directive's parts; `label` and `attributes` exclude their brackets.
#[derive(Clone, Copy)]
pub(crate) struct Parts {
    pub name_end: usize,
    pub label: Option<(usize, usize)>,
    pub attributes: Option<(usize, usize)>,
    pub end: usize,
}

pub(crate) fn parse(bytes: &[u8], start: usize) -> Option<Parts> {
    parse_remembering(bytes, start, None)
}

/// Like [`parse`], skipping attribute scans that reach a state an earlier failed scan in `failures` reached.
pub(crate) fn parse_remembering(
    bytes: &[u8],
    start: usize,
    failures: Option<&mut AttributeFailures>,
) -> Option<Parts> {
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
        && let Some(close) = attributes_close(bytes, end, failures)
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
    colons >= 2
        && parse(rest, colons)
            .is_some_and(|parts| rest[parts.end..].iter().all(|&c| c == b' ' || c == b'\t'))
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

/// The `]` closing the label opened at `open`. As in `micromark-extension-directive`, a label ends at
/// its 33rd open bracket or 1000th escape, and only `[`, `\` and `]` are escaped.
fn label_close(bytes: &[u8], open: usize) -> Option<usize> {
    let mut balance = 0u32;
    let mut escapes = 0u32;
    let mut i = open + 1;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' if matches!(bytes.get(i + 1), Some(b'[' | b'\\' | b']')) => {
                escapes += 1;
                if escapes > 999 {
                    return None;
                }
                i += 2;
                continue;
            }
            b'[' => {
                balance += 1;
                if balance > 32 {
                    return None;
                }
            }
            b']' if balance == 0 => return Some(i),
            b']' => balance -= 1,
            _ => {}
        }
        i += 1;
    }
    None
}

/// Positions and states that failed attribute scans of one text passed through; the scan is
/// deterministic, so any scan reaching one of them fails as well.
#[derive(Default)]
pub(crate) struct AttributeFailures {
    from: usize,
    states: Vec<u16>,
    run: Vec<(usize, u8)>,
}

impl AttributeFailures {
    pub(crate) fn clear(&mut self) {
        self.states.clear();
    }

    fn failed(&self, at: usize, state: u8) -> bool {
        at.checked_sub(self.from)
            .and_then(|i| self.states.get(i))
            .is_some_and(|s| s & (1 << state) != 0)
    }

    fn record_run(&mut self) {
        let (Some(&(first, _)), Some(&(last, _))) = (self.run.first(), self.run.last()) else {
            return;
        };
        if first < self.from || first > self.from + self.states.len() {
            self.from = first;
            self.states.clear();
        }
        if self.states.len() <= last - self.from {
            self.states.resize(last - self.from + 1, 0);
        }
        for &(at, state) in &self.run {
            self.states[at - self.from] |= 1 << state;
        }
    }
}

fn attributes_close(
    bytes: &[u8],
    open: usize,
    failures: Option<&mut AttributeFailures>,
) -> Option<usize> {
    let Some(failures) = failures else {
        return scan_attributes(bytes, open, |_, _| {}, |_, _| false);
    };
    failures.run.clear();
    let close = scan_attributes(
        bytes,
        open,
        |_, _| {},
        |at, state| {
            if failures.failed(at, state) {
                return true;
            }
            failures.run.push((at, state));
            false
        },
    );
    if close.is_none() {
        failures.record_run();
    }
    close
}

#[derive(Clone, Copy)]
enum Attr {
    Between,
    Shortcut(&'static str, usize),
    Name(usize),
    NameAfter(usize, usize),
    ValueBefore(usize, usize),
    Unquoted(usize, usize, usize),
    Quoted(char, usize, usize, usize),
    QuotedAfter,
}

impl Attr {
    /// What decides how the scan goes on: the state, and for a shortcut whether it is still empty.
    fn kind(self, at: usize) -> u8 {
        match self {
            Attr::Between => 0,
            Attr::Shortcut(_, start) if at == start => 1,
            Attr::Shortcut(..) => 2,
            Attr::Name(_) => 3,
            Attr::NameAfter(..) => 4,
            Attr::ValueBefore(..) => 5,
            Attr::Unquoted(..) => 6,
            Attr::Quoted('"', ..) => 7,
            Attr::Quoted(..) => 8,
            Attr::QuotedAfter => 9,
        }
    }
}

/// The `}` closing the attribute block opened at `open`, read as `micromark-extension-directive` reads
/// it; any character it rejects makes the block text. `pair` gets each attribute as it completes, and
/// `known_failure` can end the scan at a state that is known to fail.
fn scan_attributes(
    bytes: &[u8],
    open: usize,
    mut pair: impl FnMut(Text, Text),
    mut known_failure: impl FnMut(usize, u8) -> bool,
) -> Option<usize> {
    let mut state = Attr::Between;
    let mut i = open + 1;
    loop {
        if known_failure(i, state.kind(i)) {
            return None;
        }
        let (c, len) = char_at(bytes, i)?;
        let space = matches!(c, ' ' | '\t' | '\n' | '\r');
        let forbidden = matches!(c, '"' | '\'' | '<' | '=' | '>' | '`');
        state = match state {
            Attr::Between if c == '#' || c == '.' => {
                i += 1;
                Attr::Shortcut(if c == '#' { "id" } else { "class" }, i)
            }
            Attr::Between if space => {
                i += 1;
                Attr::Between
            }
            Attr::Between if c != '-' && c != '_' && (is_js_whitespace(c) || is_punctuation(c)) => {
                return (c == '}').then_some(i);
            }
            Attr::Between => {
                i += len;
                Attr::Name(i - len)
            }
            Attr::Shortcut(key, start) => {
                let ends = matches!(c, '#' | '.' | '}') || space;
                if forbidden || ends && i == start {
                    return None;
                }
                if ends {
                    pair(Text::Lit(key), Text::Src(start, i));
                    Attr::Between
                } else {
                    i += len;
                    state
                }
            }
            Attr::Name(start) => {
                if space
                    || is_js_whitespace(c)
                    || is_punctuation(c) && !matches!(c, '-' | '.' | ':' | '_')
                {
                    Attr::NameAfter(start, i)
                } else {
                    i += len;
                    state
                }
            }
            Attr::NameAfter(..) if space => {
                i += 1;
                state
            }
            Attr::NameAfter(start, end) if c == '=' => {
                i += 1;
                Attr::ValueBefore(start, end)
            }
            Attr::NameAfter(start, end) => {
                pair(Text::Src(start, end), Text::Src(end, end));
                Attr::Between
            }
            Attr::ValueBefore(..) if matches!(c, '<' | '=' | '>' | '`' | '}') => return None,
            Attr::ValueBefore(start, end) if c == '"' || c == '\'' => {
                i += 1;
                Attr::Quoted(c, start, end, i)
            }
            Attr::ValueBefore(..) if space => {
                i += 1;
                state
            }
            Attr::ValueBefore(start, end) => {
                i += len;
                Attr::Unquoted(start, end, i - len)
            }
            Attr::Unquoted(..) if forbidden => return None,
            Attr::Unquoted(start, end, value) if c == '}' || space => {
                pair(Text::Src(start, end), Text::Src(value, i));
                Attr::Between
            }
            Attr::Unquoted(..) => {
                i += len;
                state
            }
            Attr::Quoted(quote, start, end, value) if c == quote => {
                pair(Text::Src(start, end), Text::Src(value, i));
                i += 1;
                Attr::QuotedAfter
            }
            Attr::Quoted(..) => {
                i += len;
                state
            }
            Attr::QuotedAfter if c == '}' || space => Attr::Between,
            Attr::QuotedAfter => return None,
        };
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

/// The attributes of a block `scan_attributes` accepted, whose content runs from `start`.
fn attributes(text: &str, start: usize) -> Vec<(Text, Text)> {
    let mut attrs = Vec::new();
    let decoded = |value: Text| match value {
        Text::Src(a, e) => match crate::decode_html_entities(&text[a..e]) {
            Cow::Owned(s) => Text::Owned(s),
            Cow::Borrowed(_) => value,
        },
        _ => value,
    };
    scan_attributes(
        text.as_bytes(),
        start - 1,
        |key, value| set_attribute(text, &mut attrs, key, decoded(value)),
        |_, _| false,
    );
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
    let Some((start, _)) = attrs else {
        return encode_directive_data(name, &[]);
    };
    let attrs = attributes(text, start);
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
