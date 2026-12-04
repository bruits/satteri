use std::borrow::Cow;
use std::cell::Cell;

use rustc_hash::{FxHashMap, FxHashSet};

use satteri_arena::{DocumentBuilder, Mdast, NodePosition, StringRef};
use satteri_ast::mdast::{DefinitionData, MdastNodeType};

use crate::Span;
use crate::inline::scan::{
    LINK_MAX_NESTED_PARENS, is_space_or_tab, normalize_identifier, scan_eol, scan_link_dest,
    scan_link_label_rest, unescape,
};

#[derive(Clone, Copy, Debug)]
enum DefVal {
    Empty,
    Source(u32, u32),
    Own(u32, u32),
}

#[derive(Clone, Debug)]
pub(crate) struct Definition {
    pub start: u32,
    pub end: u32,
    url: DefVal,
    title: DefVal,
    identifier: DefVal,
    label: DefVal,
}

/// Bytes reference links and images may expand to when the document is short, as in pulldown-cmark.
const MIN_EXPANSION_BUDGET: usize = 100_000;

#[derive(Default)]
pub(crate) struct Definitions {
    /// Each link definition's URL plus title length, the bytes a reference to it copies into the output.
    links: FxHashMap<String, usize>,
    /// Bytes references may still expand to, so one long definition referenced many times can't blow up the output.
    expansion_budget: Cell<usize>,
    footnotes: FxHashSet<String>,
    strings: String,
    buf: String,
    segs: Vec<(u32, u32)>,
    line_ends: Vec<u32>,
}

impl Definitions {
    pub(crate) fn clear(&mut self, source_len: usize) {
        self.links.clear();
        self.expansion_budget
            .set(source_len.max(MIN_EXPANSION_BUDGET));
        self.footnotes.clear();
        self.strings.clear();
        self.buf.clear();
        self.segs.clear();
        self.line_ends.clear();
    }

    /// Whether a reference to `identifier` would resolve.
    pub(crate) fn has_link(&self, identifier: &str) -> bool {
        !self.links.is_empty()
            && self.expansion_budget.get() > 0
            && self.links.contains_key(identifier)
    }

    /// Resolves a reference to `identifier`, charging its expansion to the budget.
    pub(crate) fn take_link(&self, identifier: &str) -> bool {
        let budget = self.expansion_budget.get();
        if budget == 0 || self.links.is_empty() {
            return false;
        }
        let Some(&size) = self.links.get(identifier) else {
            return false;
        };
        self.expansion_budget.set(budget.saturating_sub(size));
        true
    }

    pub(crate) fn has_footnote(&self, label: &str) -> bool {
        !self.footnotes.is_empty()
            && self
                .footnotes
                .contains(normalize_identifier(label).as_ref())
    }

    /// `label` is the text between `[^` and `]`.
    pub(crate) fn add_footnote(&mut self, source: &str, label: Span) {
        let label = &source[label.start as usize..label.end as usize];
        let id = normalize_identifier(label).into_owned();
        self.footnotes.insert(id);
    }

    fn own(&mut self, s: &str) -> DefVal {
        if s.is_empty() {
            return DefVal::Empty;
        }
        let start = self.strings.len() as u32;
        self.strings.push_str(s);
        DefVal::Own(start, self.strings.len() as u32)
    }

    fn source_offset(&self, base: Option<u32>, o: u32) -> u32 {
        match base {
            Some(base) => base + o,
            None => {
                let i = self
                    .segs
                    .partition_point(|&(logical, _)| logical <= o)
                    .saturating_sub(1);
                self.segs[i].1 + (o - self.segs[i].0)
            }
        }
    }

    fn val(&mut self, text: &str, base: Option<u32>, cow: Cow<'_, str>) -> DefVal {
        let s = match cow {
            Cow::Owned(s) => return self.own(&s),
            Cow::Borrowed(s) => s,
        };
        if s.is_empty() {
            return DefVal::Empty;
        }
        let off = (s.as_ptr() as usize).wrapping_sub(text.as_ptr() as usize);
        if off > text.len() {
            return self.own(s);
        }
        let (a, e) = (off as u32, (off + s.len()) as u32);
        match base {
            Some(base) => DefVal::Source(base + a, e - a),
            None => {
                let i = self
                    .segs
                    .partition_point(|&(logical, _)| logical <= a)
                    .saturating_sub(1);
                let seg_end = self.segs.get(i + 1).map_or(u32::MAX, |&(l, _)| l);
                if e <= seg_end {
                    DefVal::Source(self.segs[i].1 + (a - self.segs[i].0), e - a)
                } else {
                    self.own(s)
                }
            }
        }
    }
}

/// Returns how many whole leading lines of the paragraph the definitions consumed.
#[inline(always)]
pub(crate) fn take_definitions(
    source: &str,
    lines: &[Span],
    definitions: &mut Definitions,
    out: &mut Vec<Definition>,
) -> usize {
    let Some(first) = lines.first() else {
        return 0;
    };
    let bytes = source.as_bytes();
    let mut lead = first.start as usize;
    while lead < first.end as usize && is_space_or_tab(bytes[lead]) {
        lead += 1;
    }
    if bytes.get(lead) != Some(&b'[') {
        return 0;
    }
    take_definitions_from(source, lines, definitions, out)
}

#[inline(never)]
fn take_definitions_from(
    source: &str,
    lines: &[Span],
    definitions: &mut Definitions,
    out: &mut Vec<Definition>,
) -> usize {
    let first = lines[0];
    let bytes = source.as_bytes();
    let mut buf = std::mem::take(&mut definitions.buf);
    buf.clear();
    definitions.segs.clear();
    definitions.line_ends.clear();
    let mut contiguous = true;
    for (i, line) in lines.iter().enumerate() {
        let (ls, le) = (line.start as usize, line.end as usize);
        definitions.segs.push((buf.len() as u32, ls as u32));
        buf.push_str(&source[ls..le]);
        definitions.line_ends.push(buf.len() as u32);
        if i + 1 < lines.len() {
            let eol = match bytes.get(le) {
                Some(b'\r') if bytes.get(le + 1) == Some(&b'\n') => 2,
                Some(_) => 1,
                None => 0,
            };
            buf.push_str(&source[le..le + eol]);
            contiguous &= lines[i + 1].start as usize == le + eol;
        }
    }
    let base = contiguous.then_some(first.start);
    let mut consumed = 0;
    let mut p = 0usize;
    while consumed < lines.len() {
        let indent = buf.as_bytes()[p..]
            .iter()
            .take_while(|&&b| is_space_or_tab(b))
            .count();
        let Some(end) = parse_definition(&buf, p + indent, base, definitions, out) else {
            break;
        };
        let Some(line) = definitions
            .line_ends
            .iter()
            .position(|&le| le as usize >= end)
        else {
            break;
        };
        consumed = line + 1;
        if consumed < lines.len() {
            p = definitions.segs[consumed].0 as usize;
        }
    }
    definitions.buf = buf;
    consumed
}

fn scan_def_space(bytes: &[u8], mut i: usize) -> Option<(usize, usize)> {
    let mut newlines = 0;
    loop {
        while i < bytes.len() && is_space_or_tab(bytes[i]) {
            i += 1;
        }
        match scan_eol(&bytes[i..]) {
            Some(n) => {
                i += n;
                newlines += 1;
                if newlines > 1 {
                    return None;
                }
            }
            None => break,
        }
    }
    Some((i, newlines))
}

fn scan_def_title(text: &str) -> Option<(usize, Cow<'_, str>)> {
    let bytes = text.as_bytes();
    let close = match *bytes.first()? {
        b'\'' => b'\'',
        b'"' => b'"',
        b'(' => b')',
        _ => return None,
    };
    let mut owned: Option<String> = None;
    let mut mark = 1;
    let mut i = 1;
    while let Some(&c) = bytes.get(i) {
        match c {
            b'\n' | b'\r' => {
                i += 1;
                if c == b'\r' && bytes.get(i) == Some(&b'\n') {
                    i += 1;
                }
                let mut j = i;
                while j < bytes.len() && is_space_or_tab(bytes[j]) {
                    j += 1;
                }
                if scan_eol(&bytes[j..]).is_some() {
                    return None;
                }
                if j > i {
                    owned
                        .get_or_insert_with(String::new)
                        .push_str(&text[mark..i]);
                    mark = j;
                }
                i = j;
            }
            b'\\' => {
                i += 1;
                if bytes.get(i).is_some_and(|&c| c != b'\r' && c != b'\n') {
                    i += 1;
                }
            }
            c if c == close => {
                let value = match owned {
                    Some(mut s) => {
                        s.push_str(&text[mark..i]);
                        Cow::Owned(s)
                    }
                    None => Cow::Borrowed(&text[1..i]),
                };
                return Some((i + 1, value));
            }
            _ => i += 1,
        }
    }
    None
}

fn parse_definition(
    text: &str,
    start: usize,
    base: Option<u32>,
    definitions: &mut Definitions,
    out: &mut Vec<Definition>,
) -> Option<usize> {
    let bytes = text.as_bytes();
    if bytes.get(start) != Some(&b'[') {
        return None;
    }
    let (label_len, label) = scan_link_label_rest(&text[start + 1..], true)?;
    let mut i = start + 1 + label_len;
    if bytes.get(i) != Some(&b':') {
        return None;
    }
    i += 1;
    let (dest_start, _) = scan_def_space(bytes, i)?;
    i = dest_start;
    let (dest_len, dest) = scan_link_dest(text, i, LINK_MAX_NESTED_PARENS)?;
    if dest_len == 0 {
        return None;
    }
    i += dest_len;
    let mut def_end = i;
    while def_end < bytes.len() && is_space_or_tab(bytes[def_end]) {
        def_end += 1;
    }
    let mut title = None;
    if let Some((title_start, mut newlines)) = scan_def_space(bytes, i) {
        if i == text.len() {
            newlines += 1;
        }
        if title_start == i && newlines == 0 {
            return None;
        }
        match scan_def_title(&text[title_start..]) {
            Some((len, t)) => {
                let mut after = title_start + len;
                while after < bytes.len() && is_space_or_tab(bytes[after]) {
                    after += 1;
                }
                if scan_eol(&bytes[after..]).is_some() {
                    title = Some(t);
                    def_end = after;
                } else if newlines == 0 {
                    return None;
                }
            }
            None if newlines == 0 => return None,
            None => {}
        }
    }
    let raw_label = &text[start + 1..start + label_len];
    let normalized = normalize_identifier(&label);
    let size = dest.len() + title.as_ref().map_or(0, |t| t.len());
    let identifier = definitions.own(&normalized);
    definitions
        .links
        .entry(normalized.into_owned())
        .or_insert(size);
    let label = definitions.val(text, base, unescape(raw_label));
    let url = definitions.val(text, base, unescape(dest));
    let title = match title {
        Some(Cow::Borrowed(t)) => definitions.val(text, base, unescape(t)),
        Some(Cow::Owned(t)) => {
            let t = unescape(&t).into_owned();
            definitions.own(&t)
        }
        None => DefVal::Empty,
    };
    out.push(Definition {
        start: definitions.source_offset(base, start as u32),
        end: definitions.source_offset(base, def_end.max(1) as u32 - 1) + 1,
        url,
        title,
        identifier,
        label,
    });
    Some(def_end)
}

fn str_ref<'a>(
    definitions: &Definitions,
    b: &mut DocumentBuilder<'a, Mdast>,
    value: DefVal,
) -> StringRef {
    match value {
        DefVal::Empty => StringRef::empty(),
        DefVal::Source(start, len) => StringRef::new(start, len),
        DefVal::Own(a, e) => b.alloc_string(&definitions.strings[a as usize..e as usize]),
    }
}

pub(crate) fn emit_definition<'a>(
    b: &mut DocumentBuilder<'a, Mdast>,
    definitions: &Definitions,
    definition: &Definition,
) {
    let data = DefinitionData {
        url: str_ref(definitions, b, definition.url),
        title: str_ref(definitions, b, definition.title),
        identifier: str_ref(definitions, b, definition.identifier),
        label: str_ref(definitions, b, definition.label),
    }
    .to_bytes();
    b.add_leaf_with_position(
        MdastNodeType::Definition as u8,
        NodePosition {
            start_offset: definition.start,
            end_offset: definition.end,
            ..NodePosition::default()
        },
        &data,
    );
}
