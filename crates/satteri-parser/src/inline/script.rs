use super::cjk;
use super::scan::{CLOSE, Side, classify_symmetric_run, side_at, side_before};
use super::{Inlines, K, Mark, NONE};

/// A `^` run is stored as `~` so emphasis resolution passes over it like any tilde run.
const CARET: u8 = 4;

pub(super) fn run_char(m: &Mark) -> u8 {
    if m.flags & CARET != 0 { b'^' } else { b'~' }
}

impl Inlines {
    /// A subscript `~` closes after anything but whitespace, unlike strikethrough.
    #[inline(never)]
    pub(super) fn script_run(
        &mut self,
        text: &str,
        pos: usize,
        c: u8,
        strikethrough: bool,
    ) -> usize {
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
        let prev = side_before(text, pos, strikethrough);
        let next = side_at(text, end, strikethrough);
        let mut flags = if self.cjk_friendly {
            cjk::flanking(text, pos, end, c, (prev, next), classify_symmetric_run)
        } else {
            classify_symmetric_run(prev, next)
        };
        if c == b'~' && !matches!(prev, Side::Edge | Side::Space) {
            flags |= CLOSE;
        }
        if flags == 0 {
            return end;
        }
        let mut m = Mark::new(K::Delim, pos, end);
        m.c = b'~';
        m.flags = flags | if c == b'^' { CARET } else { 0 };
        m.count = count as u32;
        self.push(m);
        self.tilde_marks += 1;
        self.delim_marks += 1;
        end
    }

    /// Turns a matched tilde-like pair into its node; each superscript takes two markers, the outermost any odd one.
    #[inline(never)]
    pub(super) fn script_kind(&mut self, opener: u32, subscript: bool) {
        let o = self.marks[opener as usize];
        if o.flags & CARET == 0 {
            if subscript && o.count == 1 {
                self.marks[opener as usize].kind = K::Sub;
            }
            return;
        }
        let first = 2 - o.count % 2;
        self.marks[opener as usize].kind = K::Sup;
        self.marks[opener as usize].count = first;
        let mut parent = opener as usize;
        let mut consumed = first;
        while consumed < o.count {
            let mut inner = Mark::new(
                K::Sup,
                (o.pos + consumed) as usize,
                (o.end - consumed) as usize,
            );
            inner.count = 2;
            inner.child = self.marks[parent].child;
            let ix = self.marks.len();
            self.marks.push(inner);
            self.marks[parent].child = ix as u32;
            parent = ix;
            consumed += 2;
        }
    }
}
