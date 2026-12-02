mod entities;
mod punct;
pub(crate) mod scan;

use std::borrow::Cow;

use satteri_arena::{DocumentBuilder, Mdast, NodePosition, StringRef};
use satteri_ast::mdast::{
    ImageData, LinkData, MdastNodeType, ReferenceData, encode_image_reference_data,
};

use crate::defs::Definitions;
use crate::{ENABLE_FOOTNOTES, ENABLE_STRIKETHROUGH, Span};
use scan::{
    HtmlGuard, LINK_MAX_NESTED_PARENS, classify_delimiter_run, is_ascii_punctuation,
    is_space_or_tab, normalize_identifier, scan_autolink, scan_entity, scan_eol, scan_inline_html,
    scan_link_dest, scan_link_label_rest, unescape, unescape_backslashes,
};

const NONE: u32 = u32::MAX;
const OPEN: u8 = 1;
const CLOSE: u8 = 2;
const BACKSLASH: u8 = 4;
const IMAGE: u8 = 8;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum K {
    Text,
    Delim,
    Bracket,
    Escape,
    Entity,
    SoftWs,
    HardBreak,
    LiteralBackslash,
    Code,
    Html,
    Autolink,
    Emphasis,
    Strong,
    Delete,
    Link,
    FootnoteRef,
}

/// One inline construct, or one delimiter character, in a leaf's logical text.
#[derive(Clone, Copy, Debug)]
struct Mark {
    kind: K,
    c: u8,
    flags: u8,
    count: u32,
    pos: u32,
    end: u32,
    next: u32,
    child: u32,
    data: u32,
}

impl Mark {
    fn new(kind: K, pos: usize, end: usize) -> Self {
        Self {
            kind,
            c: 0,
            flags: 0,
            count: 0,
            pos: pos as u32,
            end: end as u32,
            next: NONE,
            child: NONE,
            data: 0,
        }
    }
}

#[derive(Clone, Copy)]
enum Val {
    Empty,
    Src(u32, u32),
    Synth(u32, u32),
}

#[derive(Clone, Copy)]
struct LinkInfo {
    content_end: u32,
    reference: Option<u8>,
    url: Val,
    title: Val,
    identifier: Val,
    label: Val,
}

#[derive(Clone, Copy)]
struct Bracket {
    mark: u32,
    pos: u32,
    image: bool,
    active: bool,
}

#[derive(Clone, Copy)]
struct InlineEl {
    start: u32,
    count: u32,
    run_length: u32,
    c: u8,
    both: bool,
}

#[derive(Clone, Copy)]
struct Seg {
    logical: u32,
    source: u32,
}

#[derive(Default)]
struct DelimStack {
    stack: Vec<InlineEl>,
    lower_bounds: [usize; 8],
}

impl DelimStack {
    const UNDERSCORE_NOT_BOTH: usize = 0;
    const ASTERISK_NOT_BOTH: usize = 1;
    const ASTERISK_BASE: usize = 2;
    const UNDERSCORE_BASE: usize = 5;

    fn get_lowerbound(&self, c: u8, count: u32, both: bool) -> usize {
        let m = (count % 3) as usize;
        let (base, not_both) = if c == b'_' {
            (Self::UNDERSCORE_BASE, Self::UNDERSCORE_NOT_BOTH)
        } else {
            (Self::ASTERISK_BASE, Self::ASTERISK_NOT_BOTH)
        };
        let mod3 = self.lower_bounds[base + m];
        if both {
            mod3
        } else {
            mod3.min(self.lower_bounds[not_both])
        }
    }

    fn set_lowerbound(&mut self, c: u8, count: u32, both: bool, bound: usize) {
        let m = (count % 3) as usize;
        if c == b'_' {
            if both {
                self.lower_bounds[Self::UNDERSCORE_BASE + m] = bound;
            } else {
                self.lower_bounds[Self::UNDERSCORE_NOT_BOTH] = bound;
            }
        } else {
            self.lower_bounds[Self::ASTERISK_BASE + m] = bound;
            if !both {
                self.lower_bounds[Self::ASTERISK_NOT_BOTH] = bound;
            }
        }
    }
}

/// Reusable scratch state for parsing the inline content of leaves.
#[derive(Default)]
pub(crate) struct Inlines {
    buf: String,
    segs: Vec<Seg>,
    line_ends: Vec<(u32, u32)>,
    marks: Vec<Mark>,
    brackets: Vec<Bracket>,
    delims: DelimStack,
    tildes: Vec<InlineEl>,
    links: Vec<LinkInfo>,
    synth: String,
    text: String,
    alt: String,
    work: Vec<u32>,
    frames: Vec<(u32, u32, u32)>,
    alt_frames: Vec<(u32, u32, u32)>,
    head: u32,
    tail: u32,
    delim_marks: u32,
    tilde_marks: u32,
    code_failed: u64,
    guard: HtmlGuard,
}

/// The leaf's logical text: its lines joined by their line endings, prefixes stripped.
struct Ctx<'t> {
    text: &'t str,
    base: u32,
    segmented: bool,
}

impl Inlines {
    /// `lines` are the leaf's content lines in order; the last line still carries its trailing whitespace.
    pub(crate) fn parse<'a>(
        &mut self,
        source: &'a str,
        options: u32,
        definitions: &Definitions,
        b: &mut DocumentBuilder<'a, Mdast>,
        lines: &[Span],
    ) {
        let Some(last) = lines.last() else { return };
        let bytes = source.as_bytes();
        let mut end = last.end as usize;
        while end > last.start as usize && is_space_or_tab(bytes[end - 1]) {
            end -= 1;
        }
        let start = lines[0].start as usize;
        if start >= end && lines.len() == 1 {
            return;
        }
        self.line_ends.clear();
        let mut contiguous = true;
        for i in 0..lines.len() - 1 {
            let le = lines[i].end as usize;
            contiguous &= lines[i + 1].start as usize == le + eol_len(bytes, le);
        }
        let mut buf = std::mem::take(&mut self.buf);
        let ctx = if contiguous {
            for line in &lines[..lines.len() - 1] {
                let le = line.end as usize;
                let next = le + eol_len(bytes, le);
                self.line_ends
                    .push(((le - start) as u32, (next - start) as u32));
            }
            Ctx {
                text: &source[start..end],
                base: start as u32,
                segmented: false,
            }
        } else {
            buf.clear();
            self.segs.clear();
            for (i, line) in lines.iter().enumerate() {
                let ls = line.start as usize;
                let is_last = i + 1 == lines.len();
                let le = if is_last {
                    end.max(ls)
                } else {
                    line.end as usize
                };
                self.segs.push(Seg {
                    logical: buf.len() as u32,
                    source: ls as u32,
                });
                buf.push_str(&source[ls..le]);
                if !is_last {
                    let logical_end = buf.len() as u32;
                    buf.push_str(&source[le..le + eol_len(bytes, le)]);
                    self.line_ends.push((logical_end, buf.len() as u32));
                }
            }
            Ctx {
                text: &buf,
                base: 0,
                segmented: true,
            }
        };
        if !ctx.text.is_empty() {
            self.run(&ctx, options, definitions, b);
        }
        self.buf = buf;
    }

    fn run<'a>(
        &mut self,
        ctx: &Ctx<'_>,
        options: u32,
        definitions: &Definitions,
        b: &mut DocumentBuilder<'a, Mdast>,
    ) {
        self.marks.clear();
        self.brackets.clear();
        self.links.clear();
        self.synth.clear();
        self.head = NONE;
        self.tail = NONE;
        self.delim_marks = 0;
        self.tilde_marks = 0;
        self.code_failed = 0;
        self.guard = HtmlGuard::default();
        self.scan(ctx.text, options, definitions);
        if self.delim_marks > 0 {
            self.resolve(ctx.text, options);
        }
        self.emit(ctx, b);
    }

    fn push(&mut self, mark: Mark) -> u32 {
        let ix = self.marks.len() as u32;
        self.marks.push(mark);
        if self.tail == NONE {
            self.head = ix;
        } else {
            self.marks[self.tail as usize].next = ix;
        }
        self.tail = ix;
        ix
    }

    fn scan(&mut self, text: &str, options: u32, definitions: &Definitions) {
        let bytes = text.as_bytes();
        let n = bytes.len();
        let strikethrough = options & ENABLE_STRIKETHROUGH != 0;
        let nlines = self.line_ends.len();
        let mut line = 0;
        let mut line_end = if nlines > 0 {
            self.line_ends[0].0 as usize
        } else {
            n
        };
        let mut pos = 0;
        loop {
            while pos < line_end && !is_special(bytes[pos], strikethrough) {
                pos += 1;
            }
            if pos >= line_end {
                if line == nlines {
                    break;
                }
                let (le, next) = self.line_ends[line];
                self.line_break(bytes, le as usize, next as usize);
                pos = next as usize;
                line += 1;
                line_end = if line < nlines {
                    self.line_ends[line].0 as usize
                } else {
                    n
                };
                continue;
            }
            pos = match bytes[pos] {
                b'\\' => {
                    if pos + 1 == line_end && line < nlines {
                        let next = self.line_ends[line].1 as usize;
                        let mut m = Mark::new(K::HardBreak, pos, next);
                        m.flags = BACKSLASH;
                        self.push(m);
                        self.delim_marks += 1;
                        next
                    } else if pos + 1 < n && is_ascii_punctuation(bytes[pos + 1]) {
                        self.push(Mark::new(K::Escape, pos, pos + 2));
                        pos + 2
                    } else {
                        pos + 1
                    }
                }
                b'`' => self.code_span(bytes, pos),
                b'<' => {
                    if let Some((close, email)) = scan_autolink(bytes, pos + 1) {
                        let mut m = Mark::new(K::Autolink, pos, close + 1);
                        m.flags = u8::from(email);
                        self.push(m);
                        close + 1
                    } else if let Some(end) = scan_inline_html(bytes, pos, &mut self.guard) {
                        self.push(Mark::new(K::Html, pos, end));
                        end
                    } else {
                        pos + 1
                    }
                }
                b'&' => match scan_entity(&bytes[pos..]) {
                    Some((len, value)) => {
                        let off = self.synth.len();
                        value.push_to(&mut self.synth);
                        let mut m = Mark::new(K::Entity, pos, pos + len);
                        m.data = off as u32;
                        m.child = (self.synth.len() - off) as u32;
                        self.push(m);
                        pos + len
                    }
                    None => pos + 1,
                },
                b'[' => {
                    let ix = self.push(Mark::new(K::Bracket, pos, pos + 1));
                    self.brackets.push(Bracket {
                        mark: ix,
                        pos: pos as u32,
                        image: false,
                        active: true,
                    });
                    pos + 1
                }
                b'!' => {
                    if bytes.get(pos + 1) == Some(&b'[') {
                        let mut m = Mark::new(K::Bracket, pos, pos + 2);
                        m.flags = IMAGE;
                        let ix = self.push(m);
                        self.brackets.push(Bracket {
                            mark: ix,
                            pos: pos as u32,
                            image: true,
                            active: true,
                        });
                        pos + 2
                    } else {
                        pos + 1
                    }
                }
                b']' => self.close_bracket(text, pos, options, definitions),
                c => self.delimiter_run(text, pos, c, strikethrough),
            };
            while line < nlines && pos > self.line_ends[line].0 as usize {
                line += 1;
            }
            line_end = if line < nlines {
                self.line_ends[line].0 as usize
            } else {
                n
            };
        }
    }

    fn line_break(&mut self, bytes: &[u8], le: usize, next: usize) {
        let mut spaces = 0;
        while spaces < le && bytes[le - spaces - 1] == b' ' {
            spaces += 1;
        }
        if spaces >= 2 && !(le > spaces && bytes[le - spaces - 1] == b'\t') {
            self.push(Mark::new(K::HardBreak, le - spaces, next));
            return;
        }
        let mut ws = spaces;
        while ws < le && is_space_or_tab(bytes[le - ws - 1]) {
            ws += 1;
        }
        if ws > 0 {
            self.push(Mark::new(K::SoftWs, le - ws, le));
        }
    }

    fn code_span(&mut self, bytes: &[u8], pos: usize) -> usize {
        let run = scan::scan_while(&bytes[pos..], |c| c == b'`');
        let bit = if run < 64 { 1u64 << run } else { 0 };
        if self.code_failed & bit != 0 {
            return pos + run;
        }
        let mut i = pos + run;
        while let Some(off) = memchr::memchr(b'`', &bytes[i..]) {
            let q = i + off;
            let len = scan::scan_while(&bytes[q..], |c| c == b'`');
            if len == run {
                let (mut a, mut b) = (pos + run, q);
                let inner = &bytes[a..b];
                let lead = if inner.starts_with(b"\r\n") {
                    2
                } else {
                    usize::from(matches!(inner.first(), Some(b' ' | b'\n' | b'\r')))
                };
                let trail = if inner.ends_with(b"\r\n") {
                    2
                } else {
                    usize::from(matches!(inner.last(), Some(b' ' | b'\n' | b'\r')))
                };
                if lead > 0
                    && trail > 0
                    && !inner.iter().all(|&c| matches!(c, b' ' | b'\n' | b'\r'))
                {
                    a += lead;
                    b = (b - trail).max(a);
                }
                let mut m = Mark::new(K::Code, pos, q + run);
                m.data = a as u32;
                m.child = b as u32;
                self.push(m);
                return q + run;
            }
            i = q + len;
        }
        self.code_failed |= bit;
        pos + run
    }

    fn delimiter_run(&mut self, text: &str, pos: usize, c: u8, strikethrough: bool) -> usize {
        let bytes = text.as_bytes();
        let count = scan::scan_while(&bytes[pos..], |x| x == c);
        if c == b'~' && count > 2 {
            return pos + count;
        }
        let prev = text[..pos].chars().next_back();
        let next = text[pos + count..].chars().next();
        let (can_open, can_close) = classify_delimiter_run(prev, next, c, count, strikethrough);
        if !can_open && !can_close {
            return pos + count;
        }
        let flags = (if can_open { OPEN } else { 0 }) | (if can_close { CLOSE } else { 0 });
        for i in 0..count {
            let mut m = Mark::new(K::Delim, pos + i, pos + i + 1);
            m.c = c;
            m.flags = flags;
            m.count = (count - i) as u32;
            self.push(m);
        }
        if c == b'~' {
            self.tilde_marks += 1;
        }
        self.delim_marks += 1;
        pos + count
    }

    fn wrap(&mut self, open: u32) {
        let o = open as usize;
        if self.tail != open {
            let tail = self.tail as usize;
            self.marks[tail].next = NONE;
            self.marks[o].child = self.marks[o].next;
        } else {
            self.marks[o].child = NONE;
        }
        self.marks[o].next = NONE;
        self.tail = open;
    }

    fn collapse(&mut self, open: u32) {
        let o = open as usize;
        self.marks[o].next = NONE;
        self.marks[o].child = NONE;
        self.tail = open;
    }

    fn val(&mut self, text: &str, cow: Cow<'_, str>) -> Val {
        match cow {
            Cow::Borrowed(s) => {
                let off = (s.as_ptr() as usize).wrapping_sub(text.as_ptr() as usize);
                if off <= text.len() && off + s.len() <= text.len() {
                    Val::Src(off as u32, (off + s.len()) as u32)
                } else {
                    self.synth_val(s)
                }
            }
            Cow::Owned(s) => self.synth_val(&s),
        }
    }

    fn synth_val(&mut self, s: &str) -> Val {
        if s.is_empty() {
            return Val::Empty;
        }
        let off = self.synth.len() as u32;
        self.synth.push_str(s);
        Val::Synth(off, self.synth.len() as u32)
    }

    fn footnote_ref(&mut self, text: &str, bracket: Bracket, close: usize) {
        let label_start = bracket.pos as usize + usize::from(bracket.image) + 2;
        let raw = &text[label_start..=close];
        let label = match scan_link_label_rest(raw, false) {
            Some((_, label)) => label,
            None => Cow::Borrowed(&text[label_start..close]),
        };
        let identifier = normalize_identifier(&label).into_owned();
        let identifier = self.synth_val(&identifier);
        let label = self.val(text, label);
        let ix = self.links.len() as u32;
        self.links.push(LinkInfo {
            content_end: close as u32,
            reference: None,
            url: Val::Empty,
            title: Val::Empty,
            identifier,
            label,
        });
        let m = &mut self.marks[bracket.mark as usize];
        m.kind = K::FootnoteRef;
        m.pos = bracket.pos + u32::from(bracket.image);
        m.end = close as u32 + 1;
        m.data = ix;
        self.collapse(bracket.mark);
        self.brackets.clear();
    }

    fn footnote_label_defined(
        &self,
        text: &str,
        start: usize,
        close: usize,
        strict: bool,
        definitions: &Definitions,
    ) -> bool {
        let bytes = text.as_bytes();
        if bytes.get(start + 1) != Some(&b'^') || bytes.get(start + 2) == Some(&b']') {
            return false;
        }
        let Some((len, label)) = scan_link_label_rest(&text[start + 2..], false) else {
            return false;
        };
        if start + 2 + len != close + 1 {
            return false;
        }
        if strict
            && bytes[start + 2..close]
                .iter()
                .any(|b| matches!(b, b' ' | b'\t' | b'\n' | b'\r'))
        {
            return false;
        }
        definitions.has_footnote(&label)
    }

    fn close_bracket(
        &mut self,
        text: &str,
        pos: usize,
        options: u32,
        definitions: &Definitions,
    ) -> usize {
        let Some(bracket) = self.brackets.pop() else {
            return pos + 1;
        };
        if !bracket.active {
            return pos + 1;
        }
        let bytes = text.as_bytes();
        let footnotes = options & ENABLE_FOOTNOTES != 0;
        let label_open = bracket.pos as usize + usize::from(bracket.image);
        if footnotes
            && !bracket.image
            && self.footnote_label_defined(text, label_open, pos, true, definitions)
        {
            self.footnote_ref(text, bracket, pos);
            return pos + 1;
        }
        if bytes.get(pos + 1) == Some(&b'(')
            && let Some((end, url, title)) = self.scan_inline_link(text, pos + 1)
        {
            let ix = self.links.len() as u32;
            self.links.push(LinkInfo {
                content_end: pos as u32,
                reference: None,
                url,
                title,
                identifier: Val::Empty,
                label: Val::Empty,
            });
            self.finish_link(bracket, end, ix);
            return end;
        }
        let next = pos + 1;
        let kind: u8;
        let end;
        let mut full = None;
        if bytes[next..].starts_with(b"[]") {
            kind = 1;
            end = next + 2;
        } else if bytes.get(next) == Some(&b'[') {
            match scan_link_label(text, next, footnotes) {
                Some((len, Label::Link(label))) => {
                    full = Some((next + 1, label, next + len - 1));
                    kind = 2;
                    end = next + len;
                }
                _ => return pos + 1,
            }
        } else {
            kind = 0;
            end = next;
        }
        let (label_start, label, label_end) = match full {
            Some(full) => full,
            None => match scan_link_label(&text[..=pos], label_open, footnotes) {
                Some((len, label)) if label_open + len == pos + 1 => match label {
                    Label::Footnote(_) => {
                        if footnotes
                            && self.footnote_label_defined(
                                text,
                                label_open,
                                pos,
                                false,
                                definitions,
                            )
                        {
                            self.footnote_ref(text, bracket, pos);
                        }
                        return pos + 1;
                    }
                    Label::Link(label) => (label_open + 1, label, pos),
                },
                _ => return pos + 1,
            },
        };
        let identifier = normalize_identifier(&label);
        if !definitions.has_link(&identifier) {
            return pos + 1;
        }
        let identifier = identifier.into_owned();
        let identifier = self.synth_val(&identifier);
        let label = unescape_backslashes(&text[label_start..label_end]);
        let label = self.val(text, label);
        let ix = self.links.len() as u32;
        self.links.push(LinkInfo {
            content_end: pos as u32,
            reference: Some(kind),
            url: Val::Empty,
            title: Val::Empty,
            identifier,
            label,
        });
        self.finish_link(bracket, end, ix);
        end
    }

    fn finish_link(&mut self, bracket: Bracket, end: usize, link: u32) {
        let m = &mut self.marks[bracket.mark as usize];
        m.kind = K::Link;
        m.end = end as u32;
        m.data = link;
        self.wrap(bracket.mark);
        if !bracket.image {
            for b in &mut self.brackets {
                if !b.image {
                    b.active = false;
                }
            }
        }
    }

    fn scan_inline_link(&mut self, text: &str, open: usize) -> Option<(usize, Val, Val)> {
        let bytes = text.as_bytes();
        let mut ix = open + 1;
        let separator = |ix: &mut usize| {
            *ix += scan::scan_while(&bytes[*ix..], is_space_or_tab);
            if let Some(n) = scan_eol(&bytes[*ix..]) {
                *ix += n;
            }
            *ix += scan::scan_while(&bytes[*ix..], is_space_or_tab);
        };
        separator(&mut ix);
        let (dest_len, dest) = scan_link_dest(text, ix, LINK_MAX_NESTED_PARENS)?;
        ix += dest_len;
        let dest_end = ix;
        separator(&mut ix);
        let mut title = None;
        if ix > dest_end
            && let Some((len, t)) = scan_link_title(text, ix)
        {
            title = Some(t);
            ix += len;
            separator(&mut ix);
        }
        if bytes.get(ix) != Some(&b')') {
            return None;
        }
        let url = unescape(dest);
        let url = self.val(text, url);
        let title = match title {
            Some(t) => self.val(text, t),
            None => Val::Empty,
        };
        Some((ix + 1, url, title))
    }

    fn resolve(&mut self, text: &str, options: u32) {
        let strikethrough = options & ENABLE_STRIKETHROUGH != 0;
        let st_first = strikethrough
            && self.tilde_marks > 0
            && self.tilde_marks < self.delim_marks
            && self.first_marker(text) == Some(b'~');
        self.work.clear();
        let mut first = true;
        self.work.push(self.head);
        while let Some(start) = self.work.pop() {
            let st = if first { st_first } else { true };
            first = false;
            if strikethrough && st {
                self.resolve_tildes(start);
                self.resolve_emphasis(start);
            } else {
                self.resolve_emphasis(start);
                if strikethrough {
                    self.resolve_tildes(start);
                }
            }
            let mut cur = start;
            while cur != NONE {
                let m = self.marks[cur as usize];
                if matches!(m.kind, K::Emphasis | K::Strong | K::Delete | K::Link)
                    && m.child != NONE
                {
                    self.work.push(m.child);
                }
                cur = m.next;
            }
        }
    }

    fn first_marker(&self, text: &str) -> Option<u8> {
        let bytes = text.as_bytes();
        let mut from = 0usize;
        let mut cur = self.head;
        loop {
            let gap_end = if cur == NONE {
                bytes.len()
            } else {
                self.marks[cur as usize].pos as usize
            };
            if from < gap_end
                && let Some(p) = memchr::memchr3(b'*', b'_', b'~', &bytes[from..gap_end])
            {
                return Some(bytes[from + p]);
            }
            if cur == NONE {
                return None;
            }
            let m = self.marks[cur as usize];
            match m.kind {
                K::Delim => return Some(m.c),
                K::Text | K::Bracket | K::SoftWs => from = from.max(m.pos as usize + 1),
                _ => from = m.end as usize,
            }
            cur = m.next;
        }
    }

    fn find_match(&mut self, c: u8, count: u32, both: bool) -> Option<InlineEl> {
        let lowerbound = self
            .delims
            .stack
            .len()
            .min(self.delims.get_lowerbound(c, count, both));
        let found = self.delims.stack[lowerbound..]
            .iter()
            .enumerate()
            .rfind(|(_, el)| {
                el.c == c
                    && (!both && !el.both
                        || !(count + el.count).is_multiple_of(3)
                        || count.is_multiple_of(3))
            })
            .map(|(i, el)| (i + lowerbound, *el));
        match found {
            Some((ix, el)) => {
                for above in &self.delims.stack[ix + 1..] {
                    for i in 0..above.count {
                        self.marks[(above.start + i) as usize].kind = K::Text;
                    }
                }
                self.delims.stack.truncate(ix);
                for bound in &mut self.delims.lower_bounds {
                    if *bound > ix {
                        *bound = ix;
                    }
                }
                Some(el)
            }
            None => {
                let len = self.delims.stack.len();
                self.delims.set_lowerbound(c, count, both, len);
                None
            }
        }
    }

    fn resolve_emphasis(&mut self, start: u32) {
        let mut prev = NONE;
        let mut cur = start;
        while cur != NONE {
            let mut cur_ix = cur;
            let m = self.marks[cur_ix as usize];
            match m.kind {
                K::Delim => {
                    let mut count = m.count;
                    let run_length = count;
                    let c = m.c;
                    if c == b'~' {
                        let p = cur_ix + count - 1;
                        prev = p;
                        cur = self.marks[p as usize].next;
                        continue;
                    }
                    let can_open = m.flags & OPEN != 0;
                    let can_close = m.flags & CLOSE != 0;
                    let both = can_open && can_close;
                    if can_close {
                        while let Some(el) = self.find_match(c, count, both) {
                            if prev != NONE {
                                self.marks[prev as usize].next = NONE;
                            }
                            let match_count = 2.min(count.min(el.count));
                            let mut end = cur_ix - 1;
                            let mut start = el.start + el.count;
                            while start > el.start + el.count - match_count {
                                let inc = if start > el.start + el.count - match_count + 1 {
                                    2
                                } else {
                                    1
                                };
                                let root = start - inc;
                                end += inc;
                                let end_pos = self.marks[end as usize].end;
                                let r = &mut self.marks[root as usize];
                                r.kind = if inc == 2 { K::Strong } else { K::Emphasis };
                                r.count = inc;
                                r.end = end_pos;
                                r.child = if start == cur_ix { NONE } else { start };
                                r.next = NONE;
                                start = root;
                            }
                            let p = el.start + el.count - match_count;
                            prev = p;
                            cur = self.marks[(cur_ix + match_count - 1) as usize].next;
                            self.marks[p as usize].next = cur;
                            if el.count > match_count {
                                self.delims.stack.push(InlineEl {
                                    count: el.count - match_count,
                                    ..el
                                });
                            }
                            count -= match_count;
                            if count > 0 {
                                cur_ix = cur;
                            } else {
                                break;
                            }
                        }
                    }
                    if count > 0 {
                        if can_open {
                            self.delims.stack.push(InlineEl {
                                start: cur_ix,
                                count,
                                run_length,
                                c,
                                both,
                            });
                        } else {
                            for i in 0..count {
                                self.marks[(cur_ix + i) as usize].kind = K::Text;
                            }
                        }
                        let p = cur_ix + count - 1;
                        prev = p;
                        cur = self.marks[p as usize].next;
                    }
                }
                K::HardBreak if m.flags & BACKSLASH != 0 => {
                    if m.next == NONE {
                        self.marks[cur_ix as usize].kind = K::LiteralBackslash;
                    }
                    prev = cur;
                    cur = m.next;
                }
                _ => {
                    prev = cur;
                    cur = m.next;
                }
            }
        }
        for el in self.delims.stack.drain(..) {
            for i in 0..el.count {
                self.marks[(el.start + i) as usize].kind = K::Text;
            }
        }
        self.delims.lower_bounds = [0; 8];
    }

    fn resolve_tildes(&mut self, start: u32) {
        let mut stack = std::mem::take(&mut self.tildes);
        stack.clear();
        let mut cur = start;
        let mut prev = NONE;
        while cur != NONE {
            let mut cur_ix = cur;
            let m = self.marks[cur_ix as usize];
            if m.kind == K::Delim && m.c == b'~' {
                let run_length = m.count;
                let mut remaining = m.count;
                let can_open = m.flags & OPEN != 0;
                if m.flags & CLOSE != 0 {
                    while remaining > 0 {
                        let Some(mi) = stack.iter().rposition(|el| el.run_length == run_length)
                        else {
                            break;
                        };
                        let el = stack[mi];
                        if prev != NONE {
                            self.marks[prev as usize].next = NONE;
                        }
                        for above in &stack[mi + 1..] {
                            for i in 0..above.count {
                                self.marks[(above.start + i) as usize].kind = K::Text;
                            }
                        }
                        stack.truncate(mi);
                        let match_count = 2.min(remaining.min(el.count));
                        let mut end = cur_ix - 1;
                        let mut sub = el.start + el.count;
                        while sub > el.start + el.count - match_count {
                            let inc = if sub > el.start + el.count - match_count + 1 {
                                2
                            } else {
                                1
                            };
                            let root = sub - inc;
                            end += inc;
                            let end_pos = self.marks[end as usize].end;
                            let r = &mut self.marks[root as usize];
                            r.kind = K::Delete;
                            r.count = inc;
                            r.end = end_pos;
                            r.child = if sub == cur_ix { NONE } else { sub };
                            r.next = NONE;
                            sub = root;
                        }
                        let new_prev = el.start + el.count - match_count;
                        let new_cur = self.marks[(cur_ix + match_count - 1) as usize].next;
                        self.marks[new_prev as usize].next = new_cur;
                        prev = new_prev;
                        if el.count > match_count {
                            stack.push(InlineEl {
                                count: el.count - match_count,
                                ..el
                            });
                        }
                        remaining -= match_count;
                        if remaining > 0 && new_cur != NONE {
                            cur_ix = new_cur;
                        } else {
                            break;
                        }
                    }
                }
                if remaining > 0 {
                    if can_open {
                        stack.push(InlineEl {
                            start: cur_ix,
                            count: remaining,
                            run_length,
                            c: b'~',
                            both: false,
                        });
                    } else {
                        for i in 0..remaining {
                            self.marks[(cur_ix + i) as usize].kind = K::Text;
                        }
                    }
                    let p = cur_ix + remaining - 1;
                    prev = p;
                    cur = self.marks[p as usize].next;
                } else {
                    cur = self.marks[prev as usize].next;
                }
                continue;
            }
            prev = cur;
            cur = m.next;
        }
        for el in stack.drain(..) {
            for i in 0..el.count {
                self.marks[(el.start + i) as usize].kind = K::Text;
            }
        }
        self.tildes = stack;
    }

    fn emit<'a>(&mut self, ctx: &Ctx<'_>, b: &mut DocumentBuilder<'a, Mdast>) {
        let text = ctx.text;
        let mut acc = TextAcc::default();
        let mut buf = std::mem::take(&mut self.text);
        let mut frames = std::mem::take(&mut self.frames);
        frames.clear();
        let mut cur = self.head;
        let mut text_from = 0u32;
        let mut content_end = text.len() as u32;
        loop {
            if cur == NONE {
                acc.raw(&mut buf, text, text_from, content_end);
                acc.flush(&mut buf, ctx, &self.segs, b);
                let Some((next, from, end)) = frames.pop() else {
                    break;
                };
                b.close_node();
                cur = next;
                text_from = from;
                content_end = end;
                continue;
            }
            let m = self.marks[cur as usize];
            match m.kind {
                K::Text | K::Delim | K::Bracket => {}
                K::Escape => {
                    acc.raw(&mut buf, text, text_from, m.pos);
                    let value = &text[m.pos as usize + 1..m.end as usize];
                    acc.synth(&mut buf, text, value, m.pos, m.end);
                    text_from = m.end;
                }
                K::Entity => {
                    acc.raw(&mut buf, text, text_from, m.pos);
                    let value = &self.synth[m.data as usize..(m.data + m.child) as usize];
                    acc.synth(&mut buf, text, value, m.pos, m.end);
                    text_from = m.end;
                }
                K::SoftWs => {
                    acc.raw(&mut buf, text, text_from, m.pos);
                    text_from = m.end;
                }
                K::LiteralBackslash => {
                    acc.raw(&mut buf, text, text_from, m.pos);
                    acc.synth(&mut buf, text, "\\", m.pos, m.pos + 1);
                    text_from = m.end;
                }
                K::HardBreak => {
                    acc.raw(&mut buf, text, text_from, m.pos);
                    acc.flush(&mut buf, ctx, &self.segs, b);
                    b.add_leaf_with_position(
                        MdastNodeType::Break as u8,
                        ctx.position(&self.segs, m.pos, m.end),
                        &[],
                    );
                    text_from = m.end;
                }
                _ => {
                    acc.raw(&mut buf, text, text_from, m.pos);
                    acc.flush(&mut buf, ctx, &self.segs, b);
                    text_from = m.end;
                    if let Some((child, from, end)) = self.emit_construct(ctx, b, &m) {
                        frames.push((m.next, text_from, content_end));
                        cur = child;
                        text_from = from;
                        content_end = end;
                        continue;
                    }
                }
            }
            cur = m.next;
        }
        self.text = buf;
        self.frames = frames;
    }

    /// Emits one construct; returns the child chain to descend into for containers.
    fn emit_construct<'a>(
        &mut self,
        ctx: &Ctx<'_>,
        b: &mut DocumentBuilder<'a, Mdast>,
        m: &Mark,
    ) -> Option<(u32, u32, u32)> {
        let text = ctx.text;
        let pos = ctx.position(&self.segs, m.pos, m.end);
        match m.kind {
            K::Code => {
                let value = ctx.str_ref(&self.segs, b, m.data, m.child);
                b.add_leaf_with_position(MdastNodeType::InlineCode as u8, pos, &value.as_bytes());
                None
            }
            K::Html => {
                let value = ctx.str_ref(&self.segs, b, m.pos, m.end);
                b.add_leaf_with_position(MdastNodeType::Html as u8, pos, &value.as_bytes());
                None
            }
            K::Autolink => {
                let inner = ctx.str_ref(&self.segs, b, m.pos + 1, m.end - 1);
                let url = if m.flags & 1 != 0 {
                    let prefix = b.alloc_string("mailto:");
                    b.arena_mut()
                        .append_string(prefix, &text[m.pos as usize + 1..m.end as usize - 1])
                } else {
                    inner
                };
                let link = b.add_leaf_with_position(
                    MdastNodeType::Link as u8,
                    pos,
                    &LinkData {
                        url,
                        title: StringRef::empty(),
                    }
                    .to_bytes(),
                );
                b.add_only_child_with_position(
                    link,
                    MdastNodeType::Text as u8,
                    ctx.position(&self.segs, m.pos + 1, m.end - 1),
                    &inner.as_bytes(),
                );
                None
            }
            K::Emphasis | K::Strong | K::Delete => {
                let ty = match m.kind {
                    K::Emphasis => MdastNodeType::Emphasis,
                    K::Strong => MdastNodeType::Strong,
                    _ => MdastNodeType::Delete,
                };
                b.open_node_with_position(ty as u8, pos, &[]);
                Some((m.child, m.pos + m.count, m.end - m.count))
            }
            K::FootnoteRef => {
                let info = self.links[m.data as usize];
                let identifier = self.val_ref(ctx, b, info.identifier);
                let label = self.val_ref(ctx, b, info.label);
                b.add_leaf_with_position(
                    MdastNodeType::FootnoteReference as u8,
                    pos,
                    &ReferenceData {
                        identifier,
                        label,
                        reference_kind: 0,
                        _pad: [0; 3],
                    }
                    .to_bytes(),
                );
                None
            }
            K::Link => {
                let info = self.links[m.data as usize];
                let image = m.flags & IMAGE != 0;
                let content_start = m.pos + 1 + u32::from(image);
                if image {
                    let mut alt = std::mem::take(&mut self.alt);
                    alt.clear();
                    self.collect_alt(text, m.child, content_start, info.content_end, &mut alt);
                    let alt_ref = if alt.is_empty() {
                        StringRef::empty()
                    } else {
                        b.alloc_string(&alt)
                    };
                    self.alt = alt;
                    match info.reference {
                        Some(kind) => {
                            let identifier = self.val_ref(ctx, b, info.identifier);
                            let label = self.val_ref(ctx, b, info.label);
                            b.add_leaf_with_position(
                                MdastNodeType::ImageReference as u8,
                                pos,
                                &encode_image_reference_data(identifier, label, kind, alt_ref),
                            );
                        }
                        None => {
                            let url = self.val_ref(ctx, b, info.url);
                            let title = self.val_ref(ctx, b, info.title);
                            b.add_leaf_with_position(
                                MdastNodeType::Image as u8,
                                pos,
                                &ImageData {
                                    url,
                                    alt: alt_ref,
                                    title,
                                }
                                .to_bytes(),
                            );
                        }
                    }
                    return None;
                }
                match info.reference {
                    Some(kind) => {
                        let identifier = self.val_ref(ctx, b, info.identifier);
                        let label = self.val_ref(ctx, b, info.label);
                        b.open_node_with_position(
                            MdastNodeType::LinkReference as u8,
                            pos,
                            &ReferenceData {
                                identifier,
                                label,
                                reference_kind: kind,
                                _pad: [0; 3],
                            }
                            .to_bytes(),
                        );
                    }
                    None => {
                        let url = self.val_ref(ctx, b, info.url);
                        let title = self.val_ref(ctx, b, info.title);
                        b.open_node_with_position(
                            MdastNodeType::Link as u8,
                            pos,
                            &LinkData { url, title }.to_bytes(),
                        );
                    }
                }
                Some((m.child, content_start, info.content_end))
            }
            _ => None,
        }
    }

    fn val_ref<'a>(&self, ctx: &Ctx<'_>, b: &mut DocumentBuilder<'a, Mdast>, v: Val) -> StringRef {
        match v {
            Val::Empty => StringRef::empty(),
            Val::Src(a, e) => ctx.str_ref(&self.segs, b, a, e),
            Val::Synth(a, e) => b.alloc_string(&self.synth[a as usize..e as usize]),
        }
    }

    fn collect_alt(&mut self, text: &str, first: u32, from: u32, to: u32, alt: &mut String) {
        let mut frames = std::mem::take(&mut self.alt_frames);
        frames.clear();
        let mut cur = first;
        let mut text_from = from;
        let mut content_end = to;
        loop {
            if cur == NONE {
                if text_from < content_end {
                    alt.push_str(&text[text_from as usize..content_end as usize]);
                }
                let Some((next, f, e)) = frames.pop() else {
                    break;
                };
                cur = next;
                text_from = f;
                content_end = e;
                continue;
            }
            let m = self.marks[cur as usize];
            if matches!(m.kind, K::Text | K::Delim | K::Bracket) {
                cur = m.next;
                continue;
            }
            if text_from < m.pos {
                alt.push_str(&text[text_from as usize..m.pos as usize]);
            }
            match m.kind {
                K::Escape => alt.push_str(&text[m.pos as usize + 1..m.end as usize]),
                K::Entity => {
                    alt.push_str(&self.synth[m.data as usize..(m.data + m.child) as usize]);
                }
                K::LiteralBackslash => alt.push('\\'),
                K::Code => alt.push_str(&text[m.data as usize..m.child as usize]),
                K::Html => alt.push_str(&text[m.pos as usize..m.end as usize]),
                K::Autolink => alt.push_str(&text[m.pos as usize + 1..m.end as usize - 1]),
                K::Emphasis | K::Strong | K::Delete => {
                    frames.push((m.next, m.end, content_end));
                    cur = m.child;
                    text_from = m.pos + m.count;
                    content_end = m.end - m.count;
                    continue;
                }
                K::Link => {
                    let info = self.links[m.data as usize];
                    frames.push((m.next, m.end, content_end));
                    cur = m.child;
                    text_from = m.pos + 1 + u32::from(m.flags & IMAGE != 0);
                    content_end = info.content_end;
                    continue;
                }
                _ => {}
            }
            text_from = m.end;
            cur = m.next;
        }
        self.alt_frames = frames;
    }
}

#[derive(Default)]
struct TextAcc {
    start: u32,
    end: u32,
    active: bool,
    clean: bool,
}

impl TextAcc {
    fn raw(&mut self, buf: &mut String, text: &str, a: u32, e: u32) {
        if a >= e {
            return;
        }
        if !self.active {
            self.active = true;
            self.clean = true;
            self.start = a;
            self.end = e;
            return;
        }
        if self.clean {
            if a == self.end {
                self.end = e;
                return;
            }
            buf.clear();
            buf.push_str(&text[self.start as usize..self.end as usize]);
            self.clean = false;
        }
        buf.push_str(&text[a as usize..e as usize]);
        self.end = e;
    }

    fn synth(&mut self, buf: &mut String, text: &str, value: &str, a: u32, e: u32) {
        if !self.active {
            self.active = true;
            self.clean = false;
            self.start = a;
            buf.clear();
        } else if self.clean {
            buf.clear();
            buf.push_str(&text[self.start as usize..self.end as usize]);
            self.clean = false;
        }
        buf.push_str(value);
        self.end = e;
    }

    fn flush<'a>(
        &mut self,
        buf: &mut String,
        ctx: &Ctx<'_>,
        segs: &[Seg],
        b: &mut DocumentBuilder<'a, Mdast>,
    ) {
        if !self.active {
            return;
        }
        self.active = false;
        let value = if self.clean {
            ctx.str_ref(segs, b, self.start, self.end)
        } else {
            if buf.is_empty() {
                return;
            }
            b.alloc_string(buf)
        };
        b.add_leaf_with_position(
            MdastNodeType::Text as u8,
            ctx.position(segs, self.start, self.end),
            &value.as_bytes(),
        );
    }
}

impl Ctx<'_> {
    fn offset(&self, segs: &[Seg], o: u32) -> u32 {
        if !self.segmented {
            return self.base + o;
        }
        let i = segs.partition_point(|s| s.logical <= o).saturating_sub(1);
        segs[i].source + (o - segs[i].logical)
    }

    fn position(&self, segs: &[Seg], start: u32, end: u32) -> NodePosition {
        let end_offset = if end > start {
            self.offset(segs, end - 1) + 1
        } else {
            self.offset(segs, start)
        };
        NodePosition {
            start_offset: self.offset(segs, start),
            end_offset,
            ..NodePosition::default()
        }
    }

    fn str_ref<'a>(
        &self,
        segs: &[Seg],
        b: &mut DocumentBuilder<'a, Mdast>,
        start: u32,
        end: u32,
    ) -> StringRef {
        if start >= end {
            return StringRef::empty();
        }
        if !self.segmented {
            return StringRef::new(self.base + start, end - start);
        }
        let i = segs.partition_point(|s| s.logical <= start).saturating_sub(1);
        let seg_end = segs.get(i + 1).map_or(u32::MAX, |s| s.logical);
        if end <= seg_end {
            return StringRef::new(segs[i].source + (start - segs[i].logical), end - start);
        }
        b.alloc_string(&self.text[start as usize..end as usize])
    }
}

enum Label<'t> {
    Link(Cow<'t, str>),
    Footnote(Cow<'t, str>),
}

/// `start` is the `[`; returns the bytes read including both brackets.
fn scan_link_label(text: &str, start: usize, footnotes: bool) -> Option<(usize, Label<'_>)> {
    let bytes = text.as_bytes();
    if bytes.len() < start + 2 || bytes[start] != b'[' {
        return None;
    }
    if footnotes
        && bytes[start + 1] == b'^'
        && bytes.get(start + 2) != Some(&b']')
        && let Some((n, label)) = scan_link_label_rest(&text[start + 2..], false)
    {
        return Some((n + 2, Label::Footnote(label)));
    }
    let (n, label) = scan_link_label_rest(&text[start + 1..], true)?;
    Some((n + 1, Label::Link(label)))
}

/// Remark keeps an unescaped `(` inside a parenthesized title as content.
fn scan_link_title(text: &str, start: usize) -> Option<(usize, Cow<'_, str>)> {
    let bytes = text.as_bytes();
    let open = *bytes.get(start)?;
    let close = match open {
        b'\'' | b'"' => open,
        b'(' => b')',
        _ => return None,
    };
    let mut title = String::new();
    let mut owned = false;
    let mut mark = start + 1;
    let mut i = start + 1;
    while i < bytes.len() {
        let c = bytes[i];
        if c == close {
            let value = if owned {
                title.push_str(&text[mark..i]);
                Cow::Owned(title)
            } else {
                Cow::Borrowed(&text[mark..i])
            };
            return Some((i - start + 1, value));
        }
        if c == b'&'
            && let Some((n, value)) = scan_entity(&bytes[i..])
        {
            title.push_str(&text[mark..i]);
            value.push_to(&mut title);
            owned = true;
            i += n;
            mark = i;
            continue;
        }
        if c == b'\\' && i + 1 < bytes.len() && is_ascii_punctuation(bytes[i + 1]) {
            title.push_str(&text[mark..i]);
            owned = true;
            i += 1;
            mark = i;
        }
        i += 1;
    }
    None
}

fn eol_len(bytes: &[u8], at: usize) -> usize {
    match bytes.get(at) {
        Some(b'\r') if bytes.get(at + 1) == Some(&b'\n') => 2,
        Some(b'\n' | b'\r') => 1,
        _ => 0,
    }
}

#[inline(always)]
fn is_special(c: u8, strikethrough: bool) -> bool {
    matches!(
        c,
        b'\\' | b'`' | b'*' | b'_' | b'[' | b']' | b'!' | b'<' | b'&'
    ) || (c == b'~' && strikethrough)
}
