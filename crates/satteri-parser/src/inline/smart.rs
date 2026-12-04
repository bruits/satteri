use super::scan::{CLOSE, OPEN, Side, side_at, side_before};
use super::wikilink::RAW;
use super::{IMAGE, Inlines, K, Mark, NONE};
use crate::Options;

pub(super) const QUOTES: Options =
    Options::ENABLE_SMART_PUNCTUATION.union(Options::ENABLE_SMART_QUOTES);
const DASHES: Options = Options::ENABLE_SMART_PUNCTUATION.union(Options::ENABLE_SMART_DASHES);
const ELLIPSES: Options = Options::ENABLE_SMART_PUNCTUATION.union(Options::ENABLE_SMART_ELLIPSES);
pub(super) const ANY: Options = QUOTES.union(DASHES).union(ELLIPSES);

const EM_DASH: &str = "\u{2014}";
const EN_DASH: &str = "\u{2013}";

/// A dash or ellipsis is not atext, so an email cannot reach back across one.
pub(super) fn splits_email(local: &[u8], options: Options) -> bool {
    options.intersects(DASHES) && local.windows(2).any(|w| w == b"--")
        || options.intersects(ELLIPSES) && local.windows(3).any(|w| w == b"...")
}

/// Quotes wait for `resolve_quotes` as delimiters, which every scope runs before its emphasis.
pub(super) fn is_quote(c: u8) -> bool {
    matches!(c, b'"' | b'\'')
}

/// The next quote or hyphen and the next full stop, each searched for again only once passed.
struct Candidates<'t> {
    bytes: &'t [u8],
    options: Options,
    quotes_dashes: usize,
    dots: usize,
}

impl<'t> Candidates<'t> {
    fn new(bytes: &'t [u8], options: Options) -> Self {
        let mut next = Self {
            bytes,
            options,
            quotes_dashes: 0,
            dots: 0,
        };
        next.quotes_dashes = next.find_quotes_dashes(0);
        next.dots = next.find_dots(0);
        next
    }

    fn find_quotes_dashes(&self, from: usize) -> usize {
        let hay = &self.bytes[from..];
        let found = match (
            self.options.intersects(QUOTES),
            self.options.intersects(DASHES),
        ) {
            (true, true) => memchr::memchr3(b'-', b'"', b'\'', hay),
            (true, false) => memchr::memchr2(b'"', b'\'', hay),
            (false, true) => memchr::memchr(b'-', hay),
            (false, false) => None,
        };
        found.map_or(self.bytes.len(), |p| from + p)
    }

    fn find_dots(&self, from: usize) -> usize {
        if !self.options.intersects(ELLIPSES) {
            return self.bytes.len();
        }
        memchr::memchr(b'.', &self.bytes[from..]).map_or(self.bytes.len(), |p| from + p)
    }

    fn at_or_after(&mut self, from: usize) -> usize {
        if self.quotes_dashes < from {
            self.quotes_dashes = self.find_quotes_dashes(from);
        }
        if self.dots < from {
            self.dots = self.find_dots(from);
        }
        self.quotes_dashes.min(self.dots)
    }
}

#[derive(Clone, Copy)]
enum Slot {
    Head,
    Next(u32),
    Child(u32),
}

impl Inlines {
    /// Runs after the scan so the scan loop pays nothing for these bytes when the options are off.
    #[inline(never)]
    pub(super) fn smart_marks(&mut self, text: &str, options: Options) {
        let mut frames = std::mem::take(&mut self.smart_frames);
        frames.clear();
        let mut cur = self.head;
        let mut slot = Slot::Head;
        let mut from = 0usize;
        let mut end = text.len();
        let mut label = 0;
        let mut candidates = Candidates::new(text.as_bytes(), options);
        loop {
            let gap_end = if cur == NONE {
                end
            } else {
                (self.marks[cur as usize].pos as usize).min(end)
            };
            while from < gap_end {
                from = candidates.at_or_after(from);
                if from >= gap_end {
                    break;
                }
                match self.smart_mark(text, from, options, label) {
                    Some((mut m, after)) => {
                        m.next = cur;
                        let ix = self.marks.len() as u32;
                        self.marks.push(m);
                        self.link(slot, ix);
                        slot = Slot::Next(ix);
                        from = after;
                    }
                    None => from += 1,
                }
            }
            if cur == NONE {
                let Some((next, after, outer_end, outer_label, container)) = frames.pop() else {
                    self.smart_frames = frames;
                    break;
                };
                cur = next;
                from = after;
                end = outer_end;
                label = outer_label;
                slot = Slot::Next(container);
                continue;
            }
            let m = self.marks[cur as usize];
            match m.kind {
                K::Text | K::Delim | K::Bracket => from = from.max(m.end as usize),
                K::Link | K::Directive if m.flags & RAW == 0 => {
                    let (a, e) = if m.kind == K::Link {
                        let image = u32::from(m.flags & IMAGE != 0);
                        let start = m.pos + 1 + image + m.count;
                        (start, self.links[m.data as usize].content_end)
                    } else {
                        (m.data, m.count)
                    };
                    let inner = if m.kind == K::Directive {
                        a as usize
                    } else {
                        label
                    };
                    frames.push((
                        m.next,
                        m.end as usize,
                        end,
                        std::mem::replace(&mut label, inner),
                        cur,
                    ));
                    slot = Slot::Child(cur);
                    cur = m.child;
                    from = a as usize;
                    end = e as usize;
                    continue;
                }
                _ => from = m.end as usize,
            }
            slot = Slot::Next(cur);
            cur = m.next;
        }
    }

    fn link(&mut self, slot: Slot, ix: u32) {
        match slot {
            Slot::Head => self.head = ix,
            Slot::Next(p) => self.marks[p as usize].next = ix,
            Slot::Child(p) => self.marks[p as usize].child = ix,
        }
    }

    /// A quote opening a directive label sees no character before it, as if the label started the text.
    fn smart_mark(
        &mut self,
        text: &str,
        pos: usize,
        options: Options,
        label: usize,
    ) -> Option<(Mark, usize)> {
        let bytes = text.as_bytes();
        match bytes[pos] {
            b'.' if options.intersects(ELLIPSES) && bytes.get(pos + 1..pos + 3) == Some(b"..") => {
                let off = self.synth.len();
                self.synth.push('\u{2026}');
                Some((self.replacement(pos, pos + 3, off), pos + 3))
            }
            b'-' if options.intersects(DASHES) => {
                let mut end = pos + 1;
                while end < bytes.len() && bytes[end] == b'-' {
                    end += 1;
                }
                let count = end - pos;
                if count == 1 {
                    return None;
                }
                let (ems, ens) = match count % 6 {
                    0 | 3 => (count / 3, 0),
                    2 | 4 => (0, count / 2),
                    1 => (count / 3 - 1, 2),
                    _ => (count / 3, 1),
                };
                let off = self.synth.len();
                for dash in
                    std::iter::repeat_n(EM_DASH, ems).chain(std::iter::repeat_n(EN_DASH, ens))
                {
                    self.synth.push_str(dash);
                }
                Some((self.replacement(pos, end, off), end))
            }
            b'"' | b'\'' if options.intersects(QUOTES) => {
                self.delim_marks += 1;
                Some((quote(text, pos, label), pos + 1))
            }
            _ => None,
        }
    }

    /// An entity mark for the text pushed to `synth` since `off`.
    fn replacement(&self, pos: usize, end: usize, off: usize) -> Mark {
        let mut m = Mark::new(K::Entity, pos, end);
        m.data = off as u32;
        m.child = (self.synth.len() - off) as u32;
        m
    }

    /// Pairs quotes left to right within one scope, so a closer never reaches into a nested span.
    #[inline(never)]
    pub(super) fn resolve_quotes(&mut self, start: u32) {
        let mut single = NONE;
        let mut double = false;
        let mut cur = start;
        while cur != NONE {
            let m = self.marks[cur as usize];
            if m.kind == K::Delim && is_quote(m.c) {
                let can_open = m.flags & OPEN != 0;
                let can_close = m.flags & CLOSE != 0;
                let glyph = if m.c == b'\'' {
                    if single != NONE && can_close {
                        self.curl(single, "\u{2018}");
                        single = NONE;
                    } else if can_open {
                        single = cur;
                    }
                    "\u{2019}"
                } else if can_close && double {
                    double = false;
                    "\u{201d}"
                } else if can_open {
                    double = true;
                    "\u{201c}"
                } else if can_close {
                    "\u{201d}"
                } else {
                    "\u{201c}"
                };
                self.curl(cur, glyph);
            }
            cur = m.next;
        }
    }

    fn curl(&mut self, ix: u32, glyph: &str) {
        let off = self.synth.len();
        self.synth.push_str(glyph);
        let m = &mut self.marks[ix as usize];
        m.kind = K::Entity;
        m.data = off as u32;
        m.child = glyph.len() as u32;
    }

    #[inline(never)]
    pub(super) fn resolve_quoted(&mut self, text: &str, options: Options) {
        self.resolve_with::<true>(text, options);
    }
}

fn quote(text: &str, pos: usize, start: usize) -> Mark {
    let bytes = text.as_bytes();
    let c = bytes[pos];
    let prev = if pos == start {
        Side::Edge
    } else {
        side_before(text, pos, false)
    };
    let next = side_at(text, pos + 1, false);
    let punct = |s: Side| matches!(s, Side::Punct | Side::Marker);
    let can_open = match next {
        Side::Edge | Side::Space => false,
        _ if prev == Side::Edge => true,
        _ if c == b'"' => {
            !punct(next) && !bytes[pos - 1].is_ascii_digit() || prev == Side::Space || punct(prev)
        }
        _ => prev == Side::Space || punct(prev) && !matches!(bytes[pos - 1], b']' | b')'),
    };
    let can_close = match prev {
        Side::Edge | Side::Space => false,
        _ if next == Side::Edge => true,
        _ if c == b'"' && !punct(prev) => true,
        _ => next == Side::Space || punct(next),
    };
    let mut m = Mark::new(K::Delim, pos, pos + 1);
    m.c = c;
    m.flags = if can_open { OPEN } else { 0 } | if can_close { CLOSE } else { 0 };
    m
}
