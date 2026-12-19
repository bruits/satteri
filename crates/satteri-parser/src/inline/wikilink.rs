use super::scan::is_ascii_punctuation;
use super::{IMAGE, Inlines, K, LinkInfo, NONE, SOFT, Val};

/// A wikilink without a pipe shows its target verbatim, so nothing inside it is parsed.
pub(super) const RAW: u8 = 32;

impl Inlines {
    #[inline(never)]
    pub(super) fn wiki_open(&mut self, bytes: &[u8], inner: usize) {
        if bytes.get(inner) == Some(&b'[')
            && let Some(&bracket) = self.brackets.last()
        {
            self.wikis.push((bracket, self.links_closed, u32::MAX));
        }
    }

    /// The target ends at the first raw pipe; escapes and code spans do not hide it.
    #[inline(never)]
    pub(super) fn wikilink(&mut self, text: &str, close: usize) -> Option<usize> {
        let (open, closed, link_opened) = self.wikis.pop()?;
        // The links counted on the top entry also closed after the openers below it.
        if let Some(below) = self.wikis.last_mut() {
            below.2 = below.2.min(link_opened);
        }
        // A link around this opener that closed first would cross the wikilink.
        if !open.image && closed != self.links_closed
            || link_opened < open.pos
            || self.marks[open.mark as usize].kind != K::Bracket
        {
            return None;
        }
        let bytes = text.as_bytes();
        let image = u32::from(open.image);
        let start = self.target_start(bytes, open.mark, open.pos as usize + 2 + image as usize);
        let pipe = memchr::memchr(b'|', &bytes[start.min(close)..close]).map(|p| start + p);
        let target_end = pipe.unwrap_or(close);
        if target_end <= start {
            return None;
        }
        // The wikilink's own brackets go, so a later `]` can still close a bracket around it.
        if let Some(i) = self.brackets.iter().rposition(|b| b.mark == open.mark) {
            self.brackets.truncate(i);
        } else {
            self.brackets.pop();
            // A bracket opened inside the wikilink would close outside it.
            let inside = self.brackets.partition_point(|b| b.pos < open.pos);
            self.brackets.truncate(inside);
        }
        // An embed is an image, so like any image it leaves the brackets around it able to form a link.
        if !open.image {
            self.disable_link_openers();
        }
        let ix = self.links.len() as u32;
        self.links.push(LinkInfo {
            content_end: close as u32,
            reference: None,
            url: Val::Src(start as u32, target_end as u32),
            title: Val::Empty,
            identifier: Val::Empty,
            label: Val::Empty,
        });
        let content_start = pipe.map_or(start, |p| p + 1) as u32;
        let end = close + 2;
        let m = &mut self.marks[open.mark as usize];
        m.kind = K::Link;
        m.end = end as u32;
        m.data = ix;
        m.count = content_start - (open.pos + 1 + image);
        m.flags = if open.image { IMAGE } else { 0 } | if pipe.is_none() { RAW } else { 0 };
        if pipe.is_some() {
            self.wrap(open.mark);
            self.skip_target(open.mark, content_start);
        } else {
            self.collapse(open.mark);
        }
        self.floor = end as u32;
        self.first_marker_wrapped |= self.first_marker != NONE && open.pos <= self.first_marker;
        Some(end)
    }

    /// The target starts at the first construct after `[[`, past a link the inner bracket already made.
    fn target_start(&self, bytes: &[u8], opener: u32, mut start: usize) -> usize {
        let inner = self.marks[opener as usize].next;
        if inner == NONE {
            return start;
        }
        let m = &self.marks[inner as usize];
        if matches!(m.kind, K::Link | K::FootnoteRef) {
            start = m.end as usize;
        }
        if bytes[start] == b'\\'
            && bytes
                .get(start + 1)
                .is_some_and(|&b| is_ascii_punctuation(b))
        {
            return start + 1;
        }
        match m.next {
            NONE => start,
            first => match self.marks[first as usize] {
                f if f.pos as usize != start => start,
                f if f.kind == K::SoftWs => f.data as usize,
                f if f.kind == K::HardBreak && f.flags & SOFT != 0 => (f.pos + f.count) as usize,
                _ => start,
            },
        }
    }

    fn skip_target(&mut self, link: u32, label: u32) {
        let mut child = self.marks[link as usize].child;
        while child != NONE {
            let m = &self.marks[child as usize];
            if m.end > label || m.pos >= label {
                break;
            }
            child = m.next;
        }
        self.marks[link as usize].child = child;
    }
}
