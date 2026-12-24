mod attributes;
pub(crate) mod autolink;
mod brace;
mod cjk;
mod directive;
mod entities;
mod math;
#[cfg(feature = "mdx")]
pub(crate) mod mdx;
#[cfg(not(feature = "mdx"))]
mod mdx {
    use satteri_arena::{DocumentBuilder, Mdast, NodePosition};

    use super::{Ctx, Inlines, Mark};

    impl Inlines {
        pub(super) fn mdx_tag(&mut self, _: &[u8], pos: usize) -> usize {
            pos + 1
        }

        pub(super) fn mdx_expression(&mut self, _: &[u8], pos: usize) -> usize {
            pos + 1
        }

        pub(super) fn mdx_flush_errors(&mut self, _: &Ctx<'_>) {}

        pub(super) fn mdx_emit_tag<'a>(
            &mut self,
            _: &Ctx<'_>,
            _: &mut DocumentBuilder<'a, Mdast>,
            _: &Mark,
            _: NodePosition,
        ) {
        }

        pub(super) fn mdx_emit_expression<'a>(
            &mut self,
            _: &Ctx<'_>,
            _: &mut DocumentBuilder<'a, Mdast>,
            _: &Mark,
            _: NodePosition,
        ) {
        }

        pub(super) fn mdx_alt_expression(&mut self, _: &Ctx<'_>, _: &Mark, _: &mut String) {}

        pub(super) fn mdx_orphan_close(&mut self, _: &Ctx<'_>, _: &Mark) -> bool {
            false
        }

        pub(super) fn mdx_drain<'a>(&mut self, _: &Ctx<'_>, _: &mut DocumentBuilder<'a, Mdast>) {}
    }
}
mod punct;
pub(crate) mod scan;
mod script;
mod smart;
mod wikilink;

use std::borrow::Cow;

use satteri_arena::{DocumentBuilder, Mdast, NodePosition, StringRef};
use satteri_ast::mdast::{
    ImageData, LinkData, MdastNodeType, ReferenceData, encode_image_reference_data,
};

use crate::defs::Definitions;
use crate::{Options, Span};
use scan::{
    CLOSE, HtmlGuard, LINK_MAX_NESTED_PARENS, OPEN, classify_delimiter_run, is_ascii_punctuation,
    is_space_or_tab, normalize_identifier, scan_autolink, scan_entity, scan_inline_html,
    scan_link_dest, scan_link_label_rest, unescape, unescape_backslashes,
};
use script::run_char;

const NONE: u32 = u32::MAX;
const BACKSLASH: u8 = 4;
const IMAGE: u8 = 8;
const SOFT: u8 = 16;
const CODE_SYNTH: u8 = 1;
const LITERAL_URL: u8 = 0;
const LITERAL_WWW: u8 = 1;
const LITERAL_EMAIL: u8 = 2;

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
    BraceSpan,
    Math,
    Html,
    Autolink,
    Literal,
    Emphasis,
    Strong,
    Delete,
    Sub,
    Sup,
    Link,
    FootnoteRef,
    Directive,
    #[cfg_attr(not(feature = "mdx"), allow(dead_code))]
    Jsx,
    #[cfg_attr(not(feature = "mdx"), allow(dead_code))]
    Expr,
    /// Closes the text's JSX elements that are still open.
    #[cfg_attr(not(feature = "mdx"), allow(dead_code))]
    JsxEnd,
}

// A power-of-two stride turns mark indexing into a shift.
#[derive(Clone, Copy, Debug)]
#[repr(align(32))]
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
    /// `Inlines::scope_links_closed` when pushed; a link closing since then disables a link opener.
    scope_links_closed: u32,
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
    virtual_spaces: bool,
}

#[derive(Default)]
struct DelimStack {
    stack: Vec<InlineEl>,
    lower_bounds: [usize; 8],
    max_bound: usize,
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
        self.max_bound = self.max_bound.max(bound);
        let m = (count % 3) as usize;
        if c == b'_' {
            self.lower_bounds[Self::UNDERSCORE_BASE + m] = bound;
            if !both {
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

/// Empty until a closer search fails, then the last start of each run length from there to the end.
#[derive(Default)]
struct LastRuns(Vec<u32>);

impl LastRuns {
    fn clear(&mut self) {
        self.0.clear();
    }

    fn has_no_closer(&self, run: usize, pos: usize) -> bool {
        !self.0.is_empty() && self.0.get(run).is_none_or(|&last| last as usize <= pos)
    }

    #[cold]
    #[inline(never)]
    fn record(&mut self, bytes: &[u8], mut i: usize, c: u8) {
        self.0.clear();
        self.0.push(0);
        while let Some(off) = scan::find1(&bytes[i..], c) {
            let q = i + off;
            let len = scan::scan_while(&bytes[q..], |b| b == c);
            if len >= self.0.len() {
                self.0.resize(len + 1, 0);
            }
            self.0[len] = q as u32;
            i = q + len;
        }
    }
}

#[expect(
    clippy::struct_excessive_bools,
    reason = "independent parser state flags, each read on its own"
)]
#[derive(Default)]
pub(crate) struct Inlines {
    pub(crate) keep_first_indent: bool,
    buf: String,
    segs: Vec<Seg>,
    marks: Vec<Mark>,
    brackets: Vec<Bracket>,
    /// Each `[[` opener with the `links_closed` count at the time and, on the top entry, the earliest opening of a link closed since; a link closing after it disables it.
    wikis: Vec<(Bracket, u32, u32)>,
    links_closed: u32,
    /// Links closed in the current bracket scope; a directive label is a scope of its own.
    scope_links_closed: u32,
    delims: DelimStack,
    tildes: Vec<InlineEl>,
    /// Open `tildes` per `tilde_key`, so a closer with none of its run skips the stack search.
    tilde_openers: Vec<u32>,
    links: Vec<LinkInfo>,
    synth: String,
    alt: String,
    work: Vec<u32>,
    frames: Vec<(u32, u32, u32, bool)>,
    alt_frames: Vec<(u32, u32, u32)>,
    smart_frames: Vec<(u32, usize, usize, usize, u32)>,
    head: u32,
    tail: u32,
    delim_marks: u32,
    tilde_marks: u32,
    code_runs: LastRuns,
    math_runs: LastRuns,
    /// The `{` no `}` closes, filled by a failed search so none of them searches again.
    unclosed_braces: Vec<u32>,
    /// The braces still open in the current search.
    brace_stack: Vec<u32>,
    /// A `(` title opening after this offset has no closing `)` either.
    paren_title_failed: u32,
    /// The last atext run scanned for a following `@`, as (first offset scanned from, end).
    atext_run: (u32, u32),
    /// An `@` no address could end at, which every `_` before it in its run would retry.
    email_failed_at: u32,
    attribute_failures: crate::directive::AttributeFailures,
    floor: u32,
    first_marker: u32,
    first_marker_wrapped: bool,
    source_continues: bool,
    fnr: bool,
    in_table: bool,
    segmented: bool,
    guard: HtmlGuard,
    acc: TextAcc,
    inline_attributes: bool,
    cjk_friendly: bool,
    pub(crate) keep_final_break: bool,
    /// Where the block that ends the text and that its last inline element may read first opens.
    pub(crate) deferred: Option<u32>,
    /// Source offsets of the deferred blocks their paragraph, heading, cell or term keeps.
    pub(crate) kept: Vec<u32>,
    #[cfg(feature = "mdx")]
    pub(crate) mdx: crate::mdx::Mdx,
    mdx_pending: Vec<(u32, &'static str)>,
    mdx_opened: bool,
    simd_min: usize,
}

struct Ctx<'t> {
    #[cfg_attr(not(feature = "mdx"), allow(dead_code))]
    source: &'t str,
    text: &'t str,
    base: u32,
    segmented: bool,
}

impl Inlines {
    /// `lines` are the leaf's content lines in order; the last line still carries its trailing whitespace.
    pub(crate) fn parse<'a>(
        &mut self,
        source: &'a str,
        options: Options,
        definitions: &Definitions,
        b: &mut DocumentBuilder<'a, Mdast>,
        lines: &[Span],
        (first_line, pads): (u32, &[(u32, u8)]),
    ) {
        let Some(last) = lines.last() else { return };
        let bytes = source.as_bytes();
        let mut end = last.end as usize;
        while end > last.start as usize && is_space_or_tab(bytes[end - 1]) {
            end -= 1;
        }
        let mut start = lines[0].start as usize;
        if !self.keep_first_indent && bytes.get(start).is_some_and(|&b| is_space_or_tab(b)) {
            start = skip_indent(bytes, start).min(lines[0].end as usize);
        }
        if start >= end && lines.len() == 1 {
            return;
        }
        let mut contiguous = true;
        for i in 0..lines.len() - 1 {
            let le = lines[i].end as usize;
            contiguous &= lines[i + 1].start as usize == le + eol_len(bytes, le);
        }
        let mut buf = std::mem::take(&mut self.buf);
        let ctx = if contiguous {
            Ctx {
                source,
                text: &source[start..end],
                base: start as u32,
                segmented: false,
            }
        } else {
            buf.clear();
            self.segs.clear();
            let mut pads = pads.iter().peekable();
            for (i, line) in lines.iter().enumerate() {
                let ls = if i == 0 { start } else { line.start as usize };
                let pad = match pads.next_if(|&&(l, _)| l == first_line + i as u32) {
                    Some(&(_, n))
                        if ls == line.start as usize && (i > 0 || self.keep_first_indent) =>
                    {
                        n
                    }
                    _ => 0,
                };
                if pad > 0 {
                    self.segs.push(Seg {
                        logical: buf.len() as u32,
                        source: ls as u32 - 1,
                        virtual_spaces: true,
                    });
                    buf.extend(std::iter::repeat_n(' ', pad as usize));
                }
                let is_last = i + 1 == lines.len();
                let le = if is_last {
                    end.max(ls)
                } else {
                    line.end as usize
                };
                self.segs.push(Seg {
                    logical: buf.len() as u32,
                    source: ls as u32,
                    virtual_spaces: false,
                });
                buf.push_str(&source[ls..le]);
                if !is_last {
                    buf.push_str(&source[le..le + eol_len(bytes, le)]);
                }
            }
            Ctx {
                source,
                text: &buf,
                base: 0,
                segmented: true,
            }
        };
        if !ctx.text.is_empty() {
            self.source_continues = end < source.len();
            self.run(&ctx, options, definitions, b);
        }
        self.buf = buf;
    }

    fn run(
        &mut self,
        ctx: &Ctx<'_>,
        options: Options,
        definitions: &Definitions,
        b: &mut DocumentBuilder<'_, Mdast>,
    ) {
        self.marks.clear();
        self.brackets.clear();
        self.wikis.clear();
        self.links.clear();
        self.synth.clear();
        self.head = NONE;
        self.tail = NONE;
        self.delim_marks = 0;
        self.tilde_marks = 0;
        self.code_runs.clear();
        self.math_runs.clear();
        self.unclosed_braces.clear();
        self.paren_title_failed = u32::MAX;
        self.atext_run = (0, 0);
        self.email_failed_at = u32::MAX;
        self.attribute_failures.clear();
        self.floor = 0;
        self.first_marker = NONE;
        self.first_marker_wrapped = false;
        self.fnr = false;
        self.guard = HtmlGuard::default();
        self.in_table =
            b.arena_ref().get_node(b.current_node_id()).node_type == MdastNodeType::TableCell as u8;
        self.segmented = ctx.segmented;
        self.scan(ctx.text, 0, options, definitions);
        if options.intersects(smart::ANY | Options::ENABLE_MDX) {
            // Before the smart marks, as `push` would unlink any they put after the tail.
            if self.mdx_opened {
                self.mdx_opened = false;
                let end = ctx.text.len();
                self.push(Mark::new(K::JsxEnd, end, end));
            }
            if options.intersects(smart::ANY) {
                self.smart_marks(ctx.text, options);
            }
            if !self.mdx_pending.is_empty() {
                self.mdx_flush_errors(ctx);
            }
        }
        if self.delim_marks > 0 {
            self.resolve(ctx.text, options);
        }
        let fnr = self.fnr && options.contains(Options::ENABLE_GFM);
        if self.head == NONE && !fnr && !ctx.segmented {
            let len = ctx.text.len() as u32;
            b.add_leaf_with_position(
                MdastNodeType::Text as u8,
                NodePosition {
                    start_offset: ctx.base,
                    end_offset: ctx.base + len,
                    ..NodePosition::default()
                },
                &StringRef::new(ctx.base, len).as_bytes(),
            );
            return;
        }
        self.emit(ctx, b, fnr);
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
        self.floor = mark.end;
        ix
    }

    #[expect(
        clippy::too_many_lines,
        reason = "the hot dispatch over candidate bytes"
    )]
    fn scan(&mut self, text: &str, start: usize, options: Options, definitions: &Definitions) {
        let bytes = text.as_bytes();
        let n = bytes.len();
        let strikethrough = options.contains(Options::ENABLE_STRIKETHROUGH);
        let gfm = options.contains(Options::ENABLE_GFM);
        let directives = options.contains(Options::ENABLE_TEXT_DIRECTIVE);
        let breaks = options.contains(Options::ENABLE_BREAKS);
        let wikilinks = options.contains(Options::ENABLE_WIKILINKS);
        let tildes = gfm || strikethrough;
        let math = options
            .intersects(Options::ENABLE_MATH_SINGLE_DOLLAR | Options::ENABLE_MATH_MULTI_DOLLAR);
        let mut base = start;
        let mut mask = candidates64(bytes, start, self.simd_min);
        let mut pos = start;
        loop {
            if pos >= base + 64 {
                if pos >= n {
                    break;
                }
                base = pos;
                mask = candidates64(bytes, pos, self.simd_min);
            }
            let pending = mask & (u64::MAX << (pos - base));
            if pending == 0 {
                base += 64;
                if base >= n {
                    break;
                }
                mask = candidates64(bytes, base, self.simd_min);
                pos = base;
                continue;
            }
            pos = base + pending.trailing_zeros() as usize;
            pos = match bytes[pos] {
                b'\n' | b'\r' => self.line_break(bytes, pos, breaks),
                b'\\' => {
                    if matches!(bytes.get(pos + 1), Some(b'\n' | b'\r')) {
                        let after_eol = pos + 1 + eol_len(bytes, pos + 1);
                        let next = skip_indent(bytes, after_eol);
                        let mut m = Mark::new(K::HardBreak, pos, next);
                        m.flags = BACKSLASH;
                        m.data = after_eol as u32;
                        self.push(m);
                        self.delim_marks += 1;
                        next
                    } else if pos + 1 < n && is_ascii_punctuation(bytes[pos + 1]) {
                        self.fnr |= matches!(bytes[pos + 1], b'.' | b':' | b'/' | b'@');
                        self.push(Mark::new(K::Escape, pos, pos + 2));
                        pos + 2
                    } else {
                        pos + 1
                    }
                }
                b'`' => self.code_span(bytes, pos),
                b'$' if math => self.math_span(bytes, pos, options),
                b'<' if options.contains(Options::ENABLE_MDX) => self.mdx_tag(bytes, pos),
                b'{' if options.contains(Options::ENABLE_MDX) => self.mdx_expression(bytes, pos),
                b'{' => self.brace_span(bytes, pos),
                b'<' => {
                    if let Some((close, email)) = scan_autolink(bytes, pos + 1) {
                        let mut m = Mark::new(K::Autolink, pos, close + 1);
                        m.flags = u8::from(email);
                        self.push(m);
                        close + 1
                    } else if let Some(end) = scan_inline_html(bytes, pos, &mut self.guard) {
                        let mut m = Mark::new(K::Html, pos, end);
                        if !self.segmented
                            && let Some(value) = dedent_html(&text[pos..end])
                            && let Val::Synth(a, e) = self.synth_val(&value)
                        {
                            m.flags = CODE_SYNTH;
                            m.data = a;
                            m.child = e;
                        }
                        self.push(m);
                        end
                    } else {
                        pos + 1
                    }
                }
                b'&' => match scan_entity(&bytes[pos..]) {
                    Some((len, value)) => {
                        self.fnr = true;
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
                        scope_links_closed: self.scope_links_closed,
                    });
                    if wikilinks {
                        self.wiki_open(bytes, pos + 1);
                    }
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
                            scope_links_closed: self.scope_links_closed,
                        });
                        if wikilinks {
                            self.wiki_open(bytes, pos + 2);
                        }
                        pos + 2
                    } else {
                        pos + 1
                    }
                }
                b']' => self.close_bracket(text, pos, options, definitions),
                b'.' if gfm => {
                    if pos >= 3 && bytes[pos - 3..pos].iter().all(|&b| b | 0x20 == b'w') {
                        self.www(bytes, pos).unwrap_or_else(|| {
                            self.fnr = true;
                            pos + 1
                        })
                    } else {
                        pos + 1
                    }
                }
                b':' if gfm || directives => {
                    if gfm && bytes.get(pos + 1..pos + 3) == Some(b"//") {
                        self.protocol(bytes, pos).unwrap_or_else(|| {
                            self.fnr = true;
                            pos + 1
                        })
                    } else if directives {
                        self.text_directive(text, pos, options, definitions)
                            .unwrap_or(pos + 1)
                    } else {
                        pos + 1
                    }
                }
                b'@' if gfm => self.email(bytes, pos, pos, options).unwrap_or_else(|| {
                    self.fnr = true;
                    pos + 1
                }),
                b'_' if gfm => match self.email_through(bytes, pos, options) {
                    Some(end) => end,
                    None => self.delimiter_run(text, pos, b'_', strikethrough),
                },
                b'*' | b'_' => self.delimiter_run(text, pos, bytes[pos], strikethrough),
                b'~' if options.contains(Options::ENABLE_SUBSCRIPT) => {
                    self.script_run(text, pos, b'~', strikethrough)
                }
                b'~' if tildes => self.delimiter_run(text, pos, b'~', strikethrough),
                b'^' if options.contains(Options::ENABLE_SUPERSCRIPT) => {
                    self.script_run(text, pos, b'^', strikethrough)
                }
                _ => pos + 1,
            };
        }
    }

    fn line_break(&mut self, bytes: &[u8], le: usize, breaks: bool) -> usize {
        let next = le + eol_len(bytes, le);
        let resume = skip_indent(bytes, next);
        let mut spaces = 0;
        while spaces < le && bytes[le - spaces - 1] == b' ' {
            spaces += 1;
        }
        if spaces >= 2 && !(le > spaces && bytes[le - spaces - 1] == b'\t') {
            let mut m = Mark::new(K::HardBreak, le - spaces, resume);
            m.data = next as u32;
            self.push(m);
            return resume;
        }
        let mut ws = spaces;
        while ws < le && is_space_or_tab(bytes[le - ws - 1]) {
            ws += 1;
        }
        if breaks {
            self.soft_break(le - ws, le, next, resume);
        } else if ws > 0 || resume > next {
            let mut m = Mark::new(K::SoftWs, le - ws, resume);
            m.data = le as u32;
            m.child = next as u32;
            self.push(m);
        }
        resume
    }

    /// The break covers only the line ending; `count` is its offset past the dropped trailing whitespace.
    #[inline(never)]
    fn soft_break(&mut self, start: usize, le: usize, next: usize, resume: usize) {
        let mut m = Mark::new(K::HardBreak, start, resume);
        m.flags = SOFT;
        m.count = (le - start) as u32;
        m.data = next as u32;
        self.push(m);
    }

    fn literal(&mut self, start: usize, end: usize, kind: u8) -> usize {
        let mut m = Mark::new(K::Literal, start, end);
        m.flags = kind;
        self.push(m);
        end
    }

    #[inline(never)]
    fn www(&mut self, bytes: &[u8], dot: usize) -> Option<usize> {
        let s = dot - 3;
        if s < self.floor as usize || !self.brackets.is_empty() {
            return None;
        }
        let prev = autolink::char_before(bytes, s);
        if !autolink::previous_www(prev) {
            return None;
        }
        if autolink::previous_email(prev) {
            let mut at = s;
            while at < bytes.len() && autolink::is_atext(bytes[at]) {
                at += 1;
            }
            if bytes.get(at) == Some(&b'@')
                && let Some(end) = autolink::email_construct(bytes, at)
            {
                return Some(self.literal(s, end, LITERAL_EMAIL));
            }
        }
        let end = autolink::www_construct(bytes, s, self.source_continues)?;
        Some(self.literal(s, end, LITERAL_WWW))
    }

    #[inline(never)]
    fn protocol(&mut self, bytes: &[u8], colon: usize) -> Option<usize> {
        let s = if colon >= 5 && bytes[colon - 5..colon].eq_ignore_ascii_case(b"https") {
            colon - 5
        } else if colon >= 4 && bytes[colon - 4..colon].eq_ignore_ascii_case(b"http") {
            colon - 4
        } else {
            return None;
        };
        if s < self.floor as usize
            || !self.brackets.is_empty()
            || !autolink::previous_protocol(autolink::char_before(bytes, s))
        {
            return None;
        }
        let end = autolink::protocol_construct(bytes, colon + 3)?;
        Some(self.literal(s, end, LITERAL_URL))
    }

    /// Only smart punctuation before `scanned`, which the scan has passed, splits the address.
    #[inline(never)]
    fn email(
        &mut self,
        bytes: &[u8],
        at: usize,
        scanned: usize,
        options: Options,
    ) -> Option<usize> {
        let mut s = at;
        while s > 0 && autolink::is_atext(bytes[s - 1]) {
            s -= 1;
        }
        if s == at
            || s < self.floor as usize
            || options.intersects(smart::ANY) && smart::splits_email(&bytes[s..scanned], options)
            || !self.brackets.is_empty()
            || !autolink::previous_email(autolink::char_before(bytes, s))
        {
            return None;
        }
        let end = autolink::email_construct(bytes, at)?;
        Some(self.literal(s, end, LITERAL_EMAIL))
    }

    /// Every `_` in one atext run shares its end and the `@` after it, so each is scanned once.
    #[inline(never)]
    fn email_through(&mut self, bytes: &[u8], from: usize, options: Options) -> Option<usize> {
        let (run_from, run_end) = self.atext_run;
        let at = if (run_from..run_end).contains(&(from as u32)) {
            run_end as usize
        } else {
            let mut at = from;
            while at < bytes.len() && autolink::is_atext(bytes[at]) {
                at += 1;
            }
            self.atext_run = (from as u32, at as u32);
            at
        };
        if bytes.get(at) != Some(&b'@') {
            return None;
        }
        let end = if self.email_failed_at == at as u32 {
            None
        } else {
            self.email(bytes, at, from, options)
        };
        if end.is_none() {
            self.email_failed_at = at as u32;
            self.fnr = true;
        }
        end
    }

    fn code_span(&mut self, bytes: &[u8], pos: usize) -> usize {
        let run = scan::scan_while(&bytes[pos..], |c| c == b'`');
        if self.code_runs.has_no_closer(run, pos) {
            return pos + run;
        }
        let mut i = pos + run;
        while let Some(off) = scan::find1(&bytes[i..], b'`') {
            let q = i + off;
            let len = scan::scan_while(&bytes[q..], |c| c == b'`');
            if len == run {
                let (mut from, mut to) = (pos + run, q);
                let inner = &bytes[from..to];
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
                    from += lead;
                    to = (to - trail).max(from);
                }
                self.literal_value(K::Code, bytes, (pos, q + run), (from, to));
                return q + run;
            }
            i = q + len;
        }
        self.code_runs.record(bytes, pos + run, b'`');
        pos + run
    }

    /// A construct holding `from..to` as written, but for the `\|` a table cell reads as `|`.
    fn literal_value(
        &mut self,
        kind: K,
        bytes: &[u8],
        (pos, end): (usize, usize),
        (from, to): (usize, usize),
    ) {
        let mut m = Mark::new(kind, pos, end);
        m.data = from as u32;
        m.child = to as u32;
        if self.in_table && bytes[from..to].windows(2).any(|w| w == b"\\|") {
            let value = String::from_utf8_lossy(&bytes[from..to]).replace("\\|", "|");
            if let Val::Synth(sa, sb) = self.synth_val(&value) {
                m.flags = CODE_SYNTH;
                m.data = sa;
                m.child = sb;
            }
        }
        self.push(m);
    }

    fn delimiter_run(&mut self, text: &str, pos: usize, c: u8, strikethrough: bool) -> usize {
        let bytes = text.as_bytes();
        let mut end = pos + 1;
        while end < bytes.len() && bytes[end] == c {
            end += 1;
        }
        let count = end - pos;
        if self.first_marker == NONE {
            self.first_marker = pos as u32;
        }
        if c == b'~' && count > 2 {
            return end;
        }
        let prev = scan::side_before(text, pos, strikethrough);
        let next = scan::side_at(text, end, strikethrough);
        let flags = if self.cjk_friendly && matches!(c, b'*' | b'_' | b'~') {
            cjk::flanking(text, pos, end, c, (prev, next), |prev, next| {
                classify_delimiter_run(prev, next, c, count, strikethrough)
            })
        } else {
            classify_delimiter_run(prev, next, c, count, strikethrough)
        };
        if flags == 0 {
            return end;
        }
        let mut m = Mark::new(K::Delim, pos, end);
        m.c = c;
        m.flags = flags;
        m.count = count as u32;
        self.push(m);
        if c == b'~' {
            self.tilde_marks += 1;
        }
        self.delim_marks += 1;
        end
    }

    fn wrap(&mut self, open: u32) {
        let o = open as usize;
        if self.tail == open {
            self.marks[o].child = NONE;
        } else {
            let tail = self.tail as usize;
            self.marks[tail].next = NONE;
            self.marks[o].child = self.marks[o].next;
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
        let label = match label {
            Cow::Borrowed(raw) => unescape(raw),
            Cow::Owned(raw) => Cow::Owned(unescape(&raw).into_owned()),
        };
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
        self.floor = close as u32 + 1;
        self.first_marker_wrapped |= self.first_marker != NONE && bracket.pos <= self.first_marker;
    }

    fn footnote_label_defined(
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

    #[expect(
        clippy::too_many_lines,
        reason = "resolves a `]` against links, references, footnotes and wikilinks in CommonMark's order"
    )]
    fn close_bracket(
        &mut self,
        text: &str,
        pos: usize,
        options: Options,
        definitions: &Definitions,
    ) -> usize {
        if !self.wikis.is_empty()
            && text.as_bytes().get(pos + 1) == Some(&b']')
            && let Some(end) = self.wikilink(text, pos)
        {
            return end;
        }
        let Some(bracket) = self.brackets.pop() else {
            return pos + 1;
        };
        if !bracket.image && bracket.scope_links_closed != self.scope_links_closed {
            return pos + 1;
        }
        let bytes = text.as_bytes();
        let footnotes = options.contains(Options::ENABLE_FOOTNOTES);
        let label_open = bracket.pos as usize + usize::from(bracket.image);
        let footnote_call = footnotes && bytes.get(label_open + 1) == Some(&b'^');
        if footnote_call
            && !bracket.image
            && Self::footnote_label_defined(text, label_open, pos, true, definitions)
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
        // An image over a footnote label stays one only with a link or a full reference that resolves.
        if footnote_call
            && !(bracket.image && full_reference_resolves(text, pos + 1, definitions))
            && Self::footnote_label_defined(text, label_open, pos, false, definitions)
        {
            self.footnote_ref(text, bracket, pos);
            return pos + 1;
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
                    Label::Footnote => {
                        if footnotes
                            && Self::footnote_label_defined(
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
        if !definitions.take_link(&identifier) {
            return pos + 1;
        }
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
        if let Some(wiki) = self.wikis.last_mut() {
            wiki.2 = wiki.2.min(bracket.pos);
        }
        let m = &mut self.marks[bracket.mark as usize];
        m.kind = K::Link;
        m.end = end as u32;
        m.data = link;
        self.wrap(bracket.mark);
        self.floor = end as u32;
        self.first_marker_wrapped |= self.first_marker != NONE && bracket.pos <= self.first_marker;
        if !bracket.image {
            self.disable_link_openers();
        }
    }

    fn disable_link_openers(&mut self) {
        self.links_closed = self.links_closed.wrapping_add(1);
        self.scope_links_closed = self.scope_links_closed.wrapping_add(1);
    }

    fn scan_inline_link(&mut self, text: &str, open: usize) -> Option<(usize, Val, Val)> {
        let bytes = text.as_bytes();
        let separator = |ix: usize| {
            let ix = skip_indent(bytes, ix);
            skip_indent(bytes, ix + eol_len(bytes, ix))
        };
        let mut ix = separator(open + 1);
        let (dest_len, dest) = scan_link_dest(text, ix, LINK_MAX_NESTED_PARENS)?;
        ix += dest_len;
        let dest_end = ix;
        ix = separator(ix);
        let mut title = None;
        if ix > dest_end {
            let paren = bytes.get(ix) == Some(&b'(');
            if paren && ix as u32 > self.paren_title_failed {
                return None;
            }
            match scan_link_title(text, ix) {
                Some((len, t)) => {
                    title = Some(t);
                    ix = separator(ix + len);
                }
                None if paren => {
                    self.paren_title_failed = ix as u32;
                    return None;
                }
                None => {}
            }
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

    fn resolve(&mut self, text: &str, options: Options) {
        if options.intersects(smart::QUOTES) {
            self.resolve_quoted(text, options);
        } else {
            self.resolve_with::<false>(text, options);
        }
    }

    /// Quotes pair within the scopes emphasis resolves, so they resolve just before it.
    fn resolve_with<const QUOTES: bool>(&mut self, text: &str, options: Options) {
        let st_first = self.tilde_marks > 0
            && self.tilde_marks < self.delim_marks
            && matches!(self.first_marker_char(text, options), Some(b'~' | b'^'));
        self.work.clear();
        let mut first = true;
        let text_end = text.len() as u32;
        self.work.push(self.head);
        while let Some(start) = self.work.pop() {
            let top = first;
            first = false;
            let st = !top || st_first;
            let (mut emphasis, mut tildes) = (false, false);
            if top {
                tildes = self.tilde_marks > 0;
                emphasis = self.delim_marks > self.tilde_marks;
            } else {
                let mut cur = start;
                while cur != NONE {
                    let m = &self.marks[cur as usize];
                    match m.kind {
                        K::Delim if m.c == b'~' => tildes = true,
                        K::Delim | K::HardBreak => emphasis = true,
                        _ => {}
                    }
                    cur = m.next;
                }
            }
            if tildes && (st || !emphasis) {
                self.resolve_tildes(start, options);
                if emphasis {
                    if QUOTES {
                        self.resolve_quotes(start);
                    }
                    self.resolve_emphasis(start, text_end);
                }
            } else if emphasis {
                if QUOTES {
                    self.resolve_quotes(start);
                }
                self.resolve_emphasis(start, text_end);
                if tildes {
                    self.resolve_tildes(start, options);
                }
            }
            let mut cur = start;
            while cur != NONE {
                let m = self.marks[cur as usize];
                if m.child != NONE {
                    match m.kind {
                        K::Emphasis
                        | K::Strong
                        | K::Delete
                        | K::Sub
                        | K::Sup
                        | K::Link
                        | K::Directive => self.work.push(m.child),
                        _ => {}
                    }
                }
                cur = m.next;
            }
        }
    }

    // Each `resolve_with` copy is a caller; outlined, this costs the emphasis-heavy path.
    #[inline(always)]
    fn first_marker_char(&self, text: &str, options: Options) -> Option<u8> {
        if self.first_marker_wrapped {
            return self.first_marker_slow(text, options);
        }
        text.as_bytes().get(self.first_marker as usize).copied()
    }

    fn first_marker_slow(&self, text: &str, options: Options) -> Option<u8> {
        if options.contains(Options::ENABLE_SUPERSCRIPT) {
            let tildes =
                options.intersects(Options::ENABLE_STRIKETHROUGH | Options::ENABLE_SUBSCRIPT);
            return self.first_marker_by(text, |gap| {
                gap.iter()
                    .position(|&b| matches!(b, b'*' | b'_' | b'^') || b == b'~' && tildes)
            });
        }
        self.first_marker_by(text, |gap| memchr::memchr3(b'*', b'_', b'~', gap))
    }

    fn first_marker_by(&self, text: &str, find: impl Fn(&[u8]) -> Option<usize>) -> Option<u8> {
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
                && let Some(p) = find(&bytes[from..gap_end])
            {
                return Some(bytes[from + p]);
            }
            if cur == NONE {
                return None;
            }
            let m = self.marks[cur as usize];
            match m.kind {
                K::Delim if !smart::is_quote(m.c) => return Some(m.c),
                K::Text | K::Bracket => from = from.max(m.pos as usize + 1),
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
        if let Some((ix, el)) = found {
            for above in &self.delims.stack[ix + 1..] {
                self.marks[above.start as usize].kind = K::Text;
            }
            self.delims.stack.truncate(ix);
            if self.delims.max_bound > ix {
                for bound in &mut self.delims.lower_bounds {
                    if *bound > ix {
                        *bound = ix;
                    }
                }
                self.delims.max_bound = ix;
            }
            Some(el)
        } else {
            let len = self.delims.stack.len();
            self.delims.set_lowerbound(c, count, both, len);
            None
        }
    }

    fn resolve_emphasis(&mut self, start: u32, text_end: u32) {
        let mut prev = NONE;
        let mut cur = start;
        while cur != NONE {
            let m = self.marks[cur as usize];
            match m.kind {
                K::Delim if m.c != b'~' => {
                    let can_open = m.flags & OPEN != 0;
                    let both = can_open && m.flags & CLOSE != 0;
                    let mut count = m.count;
                    if m.flags & CLOSE != 0 {
                        while let Some(el) = self.find_match(m.c, count, both) {
                            if prev != NONE {
                                self.marks[prev as usize].next = NONE;
                            }
                            let n = 2.min(count.min(el.count));
                            count -= n;
                            let opener = self.marks[el.start as usize];
                            let node = Mark {
                                kind: if n == 2 { K::Strong } else { K::Emphasis },
                                c: 0,
                                flags: 0,
                                count: n,
                                pos: opener.pos + el.count - n,
                                end: m.end - count,
                                next: if count > 0 { cur } else { m.next },
                                child: if opener.next == cur {
                                    NONE
                                } else {
                                    opener.next
                                },
                                data: 0,
                            };
                            prev = if el.count > n {
                                let ix = self.marks.len() as u32;
                                self.marks.push(node);
                                self.marks[el.start as usize].next = ix;
                                self.delims.stack.push(InlineEl {
                                    count: el.count - n,
                                    ..el
                                });
                                ix
                            } else {
                                self.marks[el.start as usize] = node;
                                el.start
                            };
                            if count == 0 {
                                break;
                            }
                        }
                    }
                    if count == 0 {
                        cur = m.next;
                        continue;
                    }
                    if can_open {
                        // Closing consumed this run from the left; opening consumes from the right.
                        self.marks[cur as usize].pos = m.end - count;
                        self.delims.stack.push(InlineEl {
                            start: cur,
                            count,
                            run_length: m.count,
                            c: m.c,
                            both,
                        });
                    } else {
                        self.marks[cur as usize].kind = K::Text;
                    }
                    prev = cur;
                    cur = m.next;
                }
                K::HardBreak if m.flags & BACKSLASH != 0 => {
                    if m.next == NONE && m.end >= text_end && !self.keep_final_break {
                        self.marks[cur as usize].kind = K::LiteralBackslash;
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
            self.marks[el.start as usize].kind = K::Text;
        }
        self.delims.lower_bounds = [0; 8];
        self.delims.max_bound = 0;
    }

    fn resolve_tildes(&mut self, start: u32, options: Options) {
        if options.intersects(Options::ENABLE_SUBSCRIPT | Options::ENABLE_SUPERSCRIPT) {
            self.pair_tildes::<true>(
                start,
                options.contains(Options::ENABLE_SUBSCRIPT),
                options.contains(Options::ENABLE_STRIKETHROUGH),
            );
        } else {
            self.pair_tildes::<false>(start, false, true);
        }
    }

    fn pair_tildes<const SCRIPTS: bool>(
        &mut self,
        start: u32,
        subscript: bool,
        strikethrough: bool,
    ) {
        let mut stack = std::mem::take(&mut self.tildes);
        stack.clear();
        let mut openers = std::mem::take(&mut self.tilde_openers);
        openers.clear();
        let mut cur = start;
        let mut prev = NONE;
        while cur != NONE {
            let m = self.marks[cur as usize];
            if m.kind == K::Delim && m.c == b'~' {
                let c = if SCRIPTS { run_char(&m) } else { b'~' };
                let key = tilde_key(m.count, c);
                if m.flags & CLOSE != 0
                    && openers.get(key).is_some_and(|&n| n > 0)
                    && let Some(mi) = stack
                        .iter()
                        .rposition(|el| el.run_length == m.count && el.c == c)
                {
                    let opener = stack[mi].start;
                    openers[key] -= 1;
                    for above in &stack[mi + 1..] {
                        openers[tilde_key(above.run_length, above.c)] -= 1;
                        self.marks[above.start as usize].kind = K::Text;
                    }
                    stack.truncate(mi);
                    // Without strikethrough a `~~` pair stays text, but still closes the runs inside it.
                    if SCRIPTS && !strikethrough && m.count == 2 && run_char(&m) == b'~' {
                        self.marks[opener as usize].kind = K::Text;
                        self.marks[cur as usize].kind = K::Text;
                        prev = cur;
                        cur = m.next;
                        continue;
                    }
                    if prev != NONE {
                        self.marks[prev as usize].next = NONE;
                    }
                    let o = &mut self.marks[opener as usize];
                    o.kind = K::Delete;
                    o.child = if o.next == cur { NONE } else { o.next };
                    o.end = m.end;
                    o.next = m.next;
                    if SCRIPTS {
                        self.script_kind(opener, subscript);
                    }
                    prev = opener;
                    cur = m.next;
                    continue;
                }
                if m.flags & OPEN != 0 {
                    stack.push(InlineEl {
                        start: cur,
                        count: m.count,
                        run_length: m.count,
                        c,
                        both: false,
                    });
                    if key >= openers.len() {
                        openers.resize(key + 1, 0);
                    }
                    openers[key] += 1;
                } else {
                    self.marks[cur as usize].kind = K::Text;
                }
            }
            prev = cur;
            cur = m.next;
        }
        for el in stack.drain(..) {
            self.marks[el.start as usize].kind = K::Text;
        }
        self.tildes = stack;
        self.tilde_openers = openers;
    }

    #[expect(clippy::too_many_lines, reason = "the hot loop over marks")]
    fn emit(&mut self, ctx: &Ctx<'_>, b: &mut DocumentBuilder<'_, Mdast>, gfm: bool) {
        let text = ctx.text;
        let mut acc = std::mem::take(&mut self.acc);
        acc.active = false;
        let mut frames = std::mem::take(&mut self.frames);
        frames.clear();
        let mut content_end = text.len() as u32;
        if self.deferred.is_some() {
            self.keep_deferred_block_as_written(ctx, content_end);
        }
        let mut cur = self.head;
        let mut text_from = 0u32;
        let mut link_depth = 0u32;
        loop {
            if cur == NONE {
                if self.deferred.is_some() && frames.is_empty() {
                    content_end = self.settle_deferred(ctx, text_from, content_end);
                }
                acc.finish(
                    ctx,
                    &self.segs,
                    b,
                    text_from,
                    content_end,
                    gfm && link_depth == 0,
                );
                let Some((next, from, end, link)) = frames.pop() else {
                    break;
                };
                self.mdx_drain(ctx, b);
                b.close_node();
                link_depth -= u32::from(link);
                cur = next;
                text_from = from;
                content_end = end;
                if self.inline_attributes {
                    (text_from, cur) = self.read_attributes(ctx, b, next, end, text_from);
                }
                continue;
            }
            let m = self.marks[cur as usize];
            match m.kind {
                K::Text | K::Delim | K::Bracket => {}
                K::Escape => {
                    acc.raw(text, text_from, m.pos);
                    let value = &text[m.pos as usize + 1..m.end as usize];
                    acc.synth(text, value, m.pos, m.end);
                    text_from = m.end;
                }
                K::Entity => {
                    acc.raw(text, text_from, m.pos);
                    let value = &self.synth[m.data as usize..(m.data + m.child) as usize];
                    acc.synth(text, value, m.pos, m.end);
                    text_from = m.end;
                }
                K::SoftWs => {
                    acc.raw(text, text_from, m.pos);
                    acc.raw(text, m.data, m.child);
                    text_from = m.end;
                }
                K::LiteralBackslash => {
                    acc.raw(text, text_from, m.pos);
                    acc.synth(text, "\\", m.pos, m.pos + 1);
                    text_from = m.end;
                }
                K::Jsx if self.mdx_orphan_close(ctx, &m) => {
                    acc.raw(text, text_from, m.pos);
                    text_from = m.end;
                }
                K::HardBreak => {
                    acc.finish(ctx, &self.segs, b, text_from, m.pos, gfm && link_depth == 0);
                    // The break ends after the line ending; the next line's indentation is skipped text.
                    b.add_leaf_with_position(
                        MdastNodeType::Break as u8,
                        ctx.position(&self.segs, m.pos + m.count, m.data),
                        &[],
                    );
                    text_from = m.end;
                }
                _ => {
                    acc.finish(ctx, &self.segs, b, text_from, m.pos, gfm && link_depth == 0);
                    text_from = m.end;
                    let autolinks = gfm && link_depth == 0;
                    if let Some((child, from, end)) = self.emit_construct(ctx, b, &m, autolinks) {
                        let link = m.kind == K::Link;
                        frames.push((m.next, text_from, content_end, link));
                        link_depth += u32::from(link);
                        cur = child;
                        text_from = from;
                        content_end = end;
                        continue;
                    }
                    if self.inline_attributes && m.kind != K::Literal {
                        (text_from, cur) =
                            self.read_attributes(ctx, b, m.next, content_end, text_from);
                        continue;
                    }
                }
            }
            cur = m.next;
        }
        self.acc = acc;
        self.frames = frames;
    }

    #[expect(clippy::too_many_lines, reason = "one arm per inline construct")]
    fn emit_construct(
        &mut self,
        ctx: &Ctx<'_>,
        b: &mut DocumentBuilder<'_, Mdast>,
        m: &Mark,
        autolinks: bool,
    ) -> Option<(u32, u32, u32)> {
        let text = ctx.text;
        let pos = ctx.position(&self.segs, m.pos, m.end);
        match m.kind {
            K::Code | K::BraceSpan => {
                let node_type = if m.kind == K::Code {
                    MdastNodeType::InlineCode
                } else {
                    MdastNodeType::BraceSpan
                };
                let value = if m.flags == CODE_SYNTH {
                    b.alloc_string(&self.synth[m.data as usize..m.child as usize])
                } else {
                    ctx.str_ref(&self.segs, b, m.data, m.child)
                };
                b.add_leaf_with_position(node_type as u8, pos, &value.as_bytes());
                None
            }
            K::Math => {
                self.emit_math(ctx, b, m, pos);
                None
            }
            K::Html => {
                let value = if m.flags == CODE_SYNTH {
                    b.alloc_string(&self.synth[m.data as usize..m.child as usize])
                } else {
                    ctx.str_ref(&self.segs, b, m.pos, m.end)
                };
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
            K::Literal => {
                let value = ctx.str_ref(&self.segs, b, m.pos, m.end);
                let url = match m.flags {
                    LITERAL_URL => value,
                    kind => {
                        let prefix = if kind == LITERAL_WWW {
                            "http://"
                        } else {
                            "mailto:"
                        };
                        let prefix = b.alloc_string(prefix);
                        b.arena_mut()
                            .append_string(prefix, &text[m.pos as usize..m.end as usize])
                    }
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
                    pos,
                    &value.as_bytes(),
                );
                None
            }
            K::Emphasis | K::Strong | K::Delete | K::Sub | K::Sup => {
                let ty = match m.kind {
                    K::Emphasis => MdastNodeType::Emphasis,
                    K::Strong => MdastNodeType::Strong,
                    K::Delete => MdastNodeType::Delete,
                    K::Sub => MdastNodeType::Subscript,
                    _ => MdastNodeType::Superscript,
                };
                let (from, to) = (m.pos + m.count, m.end - m.count);
                if !autolinks && self.inert(m.child) {
                    let id = b.add_leaf_with_position(ty as u8, pos, &[]);
                    self.only_text_child(ctx, b, id, from, to);
                    return None;
                }
                b.open_node_with_position(ty as u8, pos, &[]);
                Some((m.child, from, to))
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
                let content_start = m.pos + 1 + u32::from(image) + m.count;
                if image {
                    let mut alt = std::mem::take(&mut self.alt);
                    alt.clear();
                    self.collect_alt(ctx, m.child, content_start, info.content_end, &mut alt);
                    let alt_ref = if alt.is_empty() {
                        StringRef::empty()
                    } else {
                        b.alloc_string(&alt)
                    };
                    self.alt = alt;
                    if let Some(kind) = info.reference {
                        let identifier = self.val_ref(ctx, b, info.identifier);
                        let label = self.val_ref(ctx, b, info.label);
                        b.add_leaf_with_position(
                            MdastNodeType::ImageReference as u8,
                            pos,
                            &encode_image_reference_data(identifier, label, kind, alt_ref),
                        );
                    } else {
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
                    return None;
                }
                let leaf = self.inert(m.child);
                let id = if let Some(kind) = info.reference {
                    let identifier = self.val_ref(ctx, b, info.identifier);
                    let label = self.val_ref(ctx, b, info.label);
                    let data = ReferenceData {
                        identifier,
                        label,
                        reference_kind: kind,
                        _pad: [0; 3],
                    }
                    .to_bytes();
                    if leaf {
                        b.add_leaf_with_position(MdastNodeType::LinkReference as u8, pos, &data)
                    } else {
                        b.open_node_with_position(MdastNodeType::LinkReference as u8, pos, &data)
                    }
                } else {
                    let url = self.val_ref(ctx, b, info.url);
                    let title = self.val_ref(ctx, b, info.title);
                    let data = LinkData { url, title }.to_bytes();
                    if leaf {
                        b.add_leaf_with_position(MdastNodeType::Link as u8, pos, &data)
                    } else {
                        b.open_node_with_position(MdastNodeType::Link as u8, pos, &data)
                    }
                };
                if leaf {
                    self.only_text_child(ctx, b, id, content_start, info.content_end);
                    return None;
                }
                Some((m.child, content_start, info.content_end))
            }
            K::Directive => self.emit_text_directive(ctx, b, m, pos),
            K::Jsx => {
                self.mdx_emit_tag(ctx, b, m, pos);
                None
            }
            K::Expr => {
                self.mdx_emit_expression(ctx, b, m, pos);
                None
            }
            K::JsxEnd => {
                self.mdx_drain(ctx, b);
                None
            }
            _ => None,
        }
    }

    fn inert(&self, mut cur: u32) -> bool {
        while cur != NONE {
            let m = &self.marks[cur as usize];
            if !matches!(m.kind, K::Text | K::Delim | K::Bracket) {
                return false;
            }
            cur = m.next;
        }
        true
    }

    fn only_text_child(
        &self,
        ctx: &Ctx<'_>,
        b: &mut DocumentBuilder<'_, Mdast>,
        parent: u32,
        from: u32,
        to: u32,
    ) {
        if from < to {
            let value = ctx.str_ref(&self.segs, b, from, to);
            b.add_only_child_with_position(
                parent,
                MdastNodeType::Text as u8,
                ctx.position(&self.segs, from, to),
                &value.as_bytes(),
            );
        }
    }

    fn val_ref(&self, ctx: &Ctx<'_>, b: &mut DocumentBuilder<'_, Mdast>, v: Val) -> StringRef {
        match v {
            Val::Empty => StringRef::empty(),
            Val::Src(a, e) => ctx.str_ref(&self.segs, b, a, e),
            Val::Synth(a, e) => b.alloc_string(&self.synth[a as usize..e as usize]),
        }
    }

    #[inline(never)]
    fn collect_alt(&mut self, ctx: &Ctx<'_>, first: u32, from: u32, to: u32, alt: &mut String) {
        let text = ctx.text;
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
                K::Code | K::BraceSpan | K::Html if m.flags == CODE_SYNTH => {
                    alt.push_str(&self.synth[m.data as usize..m.child as usize]);
                }
                K::Code | K::BraceSpan | K::SoftWs => {
                    alt.push_str(&text[m.data as usize..m.child as usize]);
                }
                K::Html | K::Literal => alt.push_str(&text[m.pos as usize..m.end as usize]),
                K::Autolink => alt.push_str(&text[m.pos as usize + 1..m.end as usize - 1]),
                K::Expr => self.mdx_alt_expression(ctx, &m, alt),
                K::HardBreak if m.flags & SOFT != 0 => {
                    alt.push_str(&text[(m.pos + m.count) as usize..m.data as usize]);
                }
                K::Emphasis | K::Strong | K::Delete | K::Sub | K::Sup => {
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
                    text_from = m.pos + 1 + u32::from(m.flags & IMAGE != 0) + m.count;
                    content_end = info.content_end;
                    continue;
                }
                K::Directive => {
                    frames.push((m.next, m.end, content_end));
                    cur = m.child;
                    text_from = m.data;
                    content_end = m.count;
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
    buf: String,
    pieces: Vec<(u32, u32, u32)>,
    items: Vec<(u32, u32, &'static str)>,
}

impl TextAcc {
    fn dirty(&mut self, text: &str) {
        self.buf.clear();
        self.pieces.clear();
        self.buf
            .push_str(&text[self.start as usize..self.end as usize]);
        self.pieces.push((0, self.start, self.end));
        self.clean = false;
    }

    fn raw(&mut self, text: &str, a: u32, e: u32) {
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
            self.dirty(text);
        }
        self.pieces.push((self.buf.len() as u32, a, e));
        self.buf.push_str(&text[a as usize..e as usize]);
        self.end = e;
    }

    fn synth(&mut self, text: &str, value: &str, a: u32, e: u32) {
        if !self.active {
            self.active = true;
            self.clean = false;
            self.start = a;
            self.buf.clear();
            self.pieces.clear();
        } else if self.clean {
            self.dirty(text);
        }
        self.pieces.push((self.buf.len() as u32, a, e));
        self.buf.push_str(value);
        self.end = e;
    }

    #[inline]
    fn map(&self, off: u32, is_end: bool) -> u32 {
        if self.clean {
            return self.start + off;
        }
        let probe = if is_end { off.saturating_sub(1) } else { off };
        let i = self
            .pieces
            .partition_point(|p| p.0 <= probe)
            .saturating_sub(1);
        let (v, a, e) = self.pieces[i];
        let next_v = self
            .pieces
            .get(i + 1)
            .map_or(self.buf.len() as u32, |p| p.0);
        if next_v - v == e - a {
            a + (off - v)
        } else if is_end {
            e
        } else {
            a
        }
    }

    #[inline]
    fn value_ref(
        &self,
        ctx: &Ctx<'_>,
        segs: &[Seg],
        b: &mut DocumentBuilder<'_, Mdast>,
        a: u32,
        e: u32,
    ) -> StringRef {
        if self.clean {
            ctx.str_ref(segs, b, self.start + a, self.start + e)
        } else {
            b.alloc_string(&self.buf[a as usize..e as usize])
        }
    }

    #[inline(always)]
    fn finish(
        &mut self,
        ctx: &Ctx<'_>,
        segs: &[Seg],
        b: &mut DocumentBuilder<'_, Mdast>,
        a: u32,
        e: u32,
        autolinks: bool,
    ) {
        if !self.active && !autolinks && !ctx.segmented {
            if a < e {
                ctx.add_text(b, a, e);
            }
            return;
        }
        self.finish_slow(ctx, segs, b, a, e, autolinks);
    }

    #[inline(never)]
    fn finish_slow(
        &mut self,
        ctx: &Ctx<'_>,
        segs: &[Seg],
        b: &mut DocumentBuilder<'_, Mdast>,
        a: u32,
        e: u32,
        autolinks: bool,
    ) {
        self.raw(ctx.text, a, e);
        self.flush(ctx, segs, b, autolinks);
    }

    #[inline]
    fn flush(
        &mut self,
        ctx: &Ctx<'_>,
        segs: &[Seg],
        b: &mut DocumentBuilder<'_, Mdast>,
        autolinks: bool,
    ) {
        if !self.active {
            return;
        }
        self.active = false;
        if autolinks && self.flush_autolinks(ctx, segs, b) {
            return;
        }
        if self.clean && !ctx.segmented {
            ctx.add_text(b, self.start, self.end);
            return;
        }
        self.flush_slow(ctx, segs, b);
    }

    #[inline(never)]
    fn flush_slow(&mut self, ctx: &Ctx<'_>, segs: &[Seg], b: &mut DocumentBuilder<'_, Mdast>) {
        let len = if self.clean {
            self.end - self.start
        } else {
            self.buf.len() as u32
        };
        if len == 0 {
            return;
        }
        let value = self.value_ref(ctx, segs, b, 0, len);
        b.add_leaf_with_position(
            MdastNodeType::Text as u8,
            ctx.position(segs, self.map(0, false), self.map(len, true)),
            &value.as_bytes(),
        );
    }

    #[inline(never)]
    fn flush_autolinks(
        &mut self,
        ctx: &Ctx<'_>,
        segs: &[Seg],
        b: &mut DocumentBuilder<'_, Mdast>,
    ) -> bool {
        if !self.find_autolinks(ctx.text) {
            return false;
        }
        let items = std::mem::take(&mut self.items);
        for &(a, e, prefix) in &items {
            let pos = ctx.position(segs, self.map(a, false), self.map(e, true));
            let value = self.value_ref(ctx, segs, b, a, e);
            if prefix == TEXT_ITEM {
                b.add_leaf_with_position(MdastNodeType::Text as u8, pos, &value.as_bytes());
                continue;
            }
            let url = if prefix == URL_PREFIX {
                value
            } else {
                let prefix_ref = b.alloc_string(prefix);
                let raw = if self.clean {
                    &ctx.text[(self.start + a) as usize..(self.start + e) as usize]
                } else {
                    &self.buf[a as usize..e as usize]
                };
                b.arena_mut().append_string(prefix_ref, raw)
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
            b.add_only_child_with_position(link, MdastNodeType::Text as u8, pos, &value.as_bytes());
        }
        self.items = items;
        true
    }

    fn find_autolinks(&mut self, text: &str) -> bool {
        let value = if self.clean {
            &text.as_bytes()[self.start as usize..self.end as usize]
        } else {
            self.buf.as_bytes()
        };
        if !autolink::may_autolink(value) {
            return false;
        }
        self.items.clear();
        let mut start = 0;
        let mut from = 0;
        while let Some((found, trail_end)) = autolink::find_url(value, from) {
            push_emails(&mut self.items, value, start, found.start);
            self.items.push((
                found.start as u32,
                found.end as u32,
                link_prefix(found.prefix),
            ));
            push_emails(&mut self.items, value, found.end, trail_end);
            start = trail_end;
            from = trail_end;
        }
        push_emails(&mut self.items, value, start, value.len());
        self.items.len() > 1 || self.items.first().is_some_and(|i| i.2 != TEXT_ITEM)
    }
}

const TEXT_ITEM: &str = "";
const URL_PREFIX: &str = "\0";

fn link_prefix(prefix: &'static str) -> &'static str {
    if prefix.is_empty() {
        URL_PREFIX
    } else {
        prefix
    }
}

fn push_emails(items: &mut Vec<(u32, u32, &'static str)>, value: &[u8], a: usize, e: usize) {
    if a >= e {
        return;
    }
    let sub = &value[a..e];
    let mut start = 0;
    let mut from = 0;
    while let Some(found) = autolink::find_email(sub, from) {
        if found.start > start {
            items.push(((a + start) as u32, (a + found.start) as u32, TEXT_ITEM));
        }
        items.push((
            (a + found.start) as u32,
            (a + found.end) as u32,
            found.prefix,
        ));
        start = found.end;
        from = found.end;
    }
    if start < sub.len() {
        items.push(((a + start) as u32, e as u32, TEXT_ITEM));
    }
}

impl Ctx<'_> {
    #[inline(always)]
    fn add_text(&self, b: &mut DocumentBuilder<'_, Mdast>, start: u32, end: u32) {
        let (start, end) = (self.base + start, self.base + end);
        b.add_leaf_with_position(
            MdastNodeType::Text as u8,
            NodePosition {
                start_offset: start,
                end_offset: end,
                ..NodePosition::default()
            },
            &StringRef::new(start, end - start).as_bytes(),
        );
    }

    #[inline]
    fn offset(&self, segs: &[Seg], o: u32) -> u32 {
        if !self.segmented {
            return self.base + o;
        }
        let i = segs.partition_point(|s| s.logical <= o).saturating_sub(1);
        segs[i].source + (o - segs[i].logical)
    }

    #[inline]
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

    #[inline(always)]
    fn str_ref(
        &self,
        segs: &[Seg],
        b: &mut DocumentBuilder<'_, Mdast>,
        start: u32,
        end: u32,
    ) -> StringRef {
        if start >= end {
            return StringRef::empty();
        }
        if !self.segmented {
            return StringRef::new(self.base + start, end - start);
        }
        let i = segs
            .partition_point(|s| s.logical <= start)
            .saturating_sub(1);
        let seg_end = segs.get(i + 1).map_or(u32::MAX, |s| s.logical);
        if end <= seg_end && !segs[i].virtual_spaces {
            return StringRef::new(segs[i].source + (start - segs[i].logical), end - start);
        }
        b.alloc_string(&self.text[start as usize..end as usize])
    }
}

fn full_reference_resolves(text: &str, at: usize, definitions: &Definitions) -> bool {
    matches!(
        scan_link_label(text, at, true),
        Some((_, Label::Link(label))) if definitions.has_link(&normalize_identifier(&label))
    )
}

enum Label<'t> {
    Link(Cow<'t, str>),
    Footnote,
}

fn scan_link_label(text: &str, start: usize, footnotes: bool) -> Option<(usize, Label<'_>)> {
    let bytes = text.as_bytes();
    if bytes.len() < start + 2 || bytes[start] != b'[' {
        return None;
    }
    // A footnote label holds no whitespace; one that does is a link label.
    if footnotes
        && bytes[start + 1] == b'^'
        && bytes.get(start + 2) != Some(&b']')
        && let Some((n, _)) = scan_link_label_rest(&text[start + 2..], false)
        && !bytes[start + 2..start + 1 + n]
            .iter()
            .any(u8::is_ascii_whitespace)
    {
        return Some((n + 2, Label::Footnote));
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
        if matches!(c, b'\n' | b'\r') {
            let eol_end = i + eol_len(bytes, i);
            let content = skip_indent(bytes, eol_end);
            if content > eol_end {
                title.push_str(&text[mark..eol_end]);
                owned = true;
                mark = content;
            }
            i = content;
            continue;
        }
        i += 1;
    }
    None
}

fn tilde_key(run_length: u32, c: u8) -> usize {
    (run_length as usize) << 1 | usize::from(c == b'^')
}

fn eol_len(bytes: &[u8], at: usize) -> usize {
    match bytes.get(at) {
        Some(b'\r') if bytes.get(at + 1) == Some(&b'\n') => 2,
        Some(b'\n' | b'\r') => 1,
        _ => 0,
    }
}

const SIMD_MIN: usize = 16;
/// One past [`SIMD_MIN`], which marks text where `{` opens a construct, so it scans for it too.
const BRACE_SIMD_MIN: usize = SIMD_MIN + 1;
static CANDIDATES: [bool; 256] = candidate_table(false);
static BRACE_CANDIDATES: [bool; 256] = candidate_table(true);

const fn candidate_table(braces: bool) -> [bool; 256] {
    let mut table = [false; 256];
    let bytes = b"\\`*_[]!<&$\n\r~.:@^";
    let mut i = 0;
    while i < bytes.len() {
        table[bytes[i] as usize] = true;
        i += 1;
    }
    table[b'{' as usize] = braces;
    table
}

#[inline(always)]
fn candidates64(bytes: &[u8], start: usize, simd_min: usize) -> u64 {
    if bytes.len() >= simd_min && crate::simd::enabled() {
        return if simd_min == SIMD_MIN {
            crate::simd::candidates64::<false>(bytes, start)
        } else {
            crate::simd::candidates64::<true>(bytes, start)
        };
    }
    let table = if simd_min == SIMD_MIN {
        &CANDIDATES
    } else {
        &BRACE_CANDIDATES
    };
    let mut mask = 0u64;
    for (i, &b) in bytes[start..].iter().take(64).enumerate() {
        if table[b as usize] {
            mask |= 1 << i;
        }
    }
    mask
}

/// micromark drops up to three columns of indent from each continuation line of inline HTML.
fn dedent_html(html: &str) -> Option<String> {
    let bytes = html.as_bytes();
    let first = bytes.iter().position(|&b| b == b'\n' || b == b'\r')?;
    let mut out = String::with_capacity(html.len());
    out.push_str(&html[..first]);
    let mut i = first;
    while i < bytes.len() {
        let eol = eol_len(bytes, i);
        out.push_str(&html[i..i + eol]);
        i += eol;
        let mut col = 0;
        while col < 3 && i < bytes.len() {
            match bytes[i] {
                b' ' => col += 1,
                b'\t' => {
                    let width = 4 - col % 4;
                    if col + width > 3 {
                        out.extend(std::iter::repeat_n(' ', col + width - 3));
                    }
                    col = (col + width).min(3);
                }
                _ => break,
            }
            i += 1;
        }
        let line_end = bytes[i..]
            .iter()
            .position(|&b| b == b'\n' || b == b'\r')
            .map_or(bytes.len(), |p| i + p);
        out.push_str(&html[i..line_end]);
        i = line_end;
    }
    (out != html).then_some(out)
}

fn skip_indent(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() && is_space_or_tab(bytes[i]) {
        i += 1;
    }
    i
}
