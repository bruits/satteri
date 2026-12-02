use super::{FENCED, Kind, LeafKind, Parser, is_space_or_tab, skip_spaces, starts_list_item};
use crate::Span;

impl<const MDX: bool> Parser<'_, '_, MDX> {
    /// A display math block is a fenced leaf whose fence character is `$`.
    pub(super) fn open_math(&mut self, depth: &mut usize) -> bool {
        let start = self.first_nonspace;
        let mut i = start;
        while i < self.line_end && self.src[i] == b'$' {
            i += 1;
        }
        if i - start < 2 || memchr::memchr(b'$', &self.src[i..self.line_end]).is_some() {
            return false;
        }
        let mut meta = i;
        while meta < self.line_end && is_space_or_tab(self.src[meta]) {
            meta += 1;
        }
        let fence = LeafKind::Fenced {
            ch: b'$',
            len: (i - start) as u32,
            indent: self.indent,
        };
        self.add_leaf(depth, fence, Kind::Code, start);
        let aux = self.out.infos.len() as u32;
        self.out.infos.push(Span::new(meta, self.line_end));
        let end = self.line_end as u32;
        let b = self.leaf_block_mut();
        b.tag = b'$';
        b.flags = FENCED;
        b.aux = aux;
        b.end = end;
        true
    }

    pub(super) fn close_math(&mut self, record: usize) {
        let settled = std::mem::take(&mut self.leaf_settled);
        let parent = self.open.last().map(|c| c.kind);
        let mut gap_is_blank = false;
        if self.at_eof {
            let b = &mut self.out.items[record];
            if b.line_count > 0 {
                let last_ix = b.first_line + b.line_count - 1;
                let last = self.out.lines[last_ix as usize];
                if last.start == last.end
                    && last.end as usize == self.src.len()
                    && !has_pad(&self.out.pads, last_ix)
                {
                    b.line_count -= 1;
                }
            }
            b.end = math_end(self.src, self.src.len(), parent);
        } else if !settled {
            let b = &mut self.out.items[record];
            let mut raw_end = self.line_start;
            let mut blank_dropped = false;
            if b.line_count > 0 {
                let last_ix = b.first_line + b.line_count - 1;
                let last = self.out.lines[last_ix as usize];
                if last.start == last.end && eol_len(self.src, last.end as usize) == 1 {
                    b.line_count -= 1;
                    blank_dropped = true;
                    raw_end = last.start as usize;
                    while raw_end > 0 && !matches!(self.src[raw_end - 1], b'\n' | b'\r') {
                        raw_end -= 1;
                    }
                }
            }
            let end = math_end(self.src, raw_end, parent);
            b.end = end;
            // Remark measures looseness from the source gap after the item, which an extended item end skips.
            let rest = &self.src
                [skip_spaces(self.src, self.after_prefixes as u32) as usize..self.line_end];
            let item_end_extends = parent == Some(Kind::ListItem)
                && end > 0
                && matches!(self.src[end as usize - 1], b'\n' | b'\r')
                && item_with_content(rest);
            gap_is_blank = blank_dropped && (end as usize) < raw_end && !item_end_extends;
        }
        let depth = self.open.len();
        let container = self.container_mut(depth);
        container.last_child_blank = gap_is_blank;
        container.last_child_inner_blank = false;
        if gap_is_blank {
            container.last_line_blank = container.kind != Kind::Blockquote;
        }
    }
}

fn has_pad(pads: &[(u32, u8)], line: u32) -> bool {
    pads.binary_search_by_key(&line, |&(l, _)| l).is_ok()
}

/// Remark drops the one line-ending byte before `end` unless it is the last byte outside a blockquote or a list marker follows.
fn math_end(src: &[u8], end: usize, parent: Option<Kind>) -> u32 {
    if end == 0 || !matches!(src[end - 1], b'\n' | b'\r') {
        return end as u32;
    }
    let eol = if end >= 2 && src[end - 2] == b'\r' && src[end - 1] == b'\n' {
        2
    } else {
        1
    };
    let keeps = if end >= src.len() {
        parent != Some(Kind::Blockquote)
    } else {
        end > eol
            && !matches!(src[end - eol - 1], b'\n' | b'\r')
            && parent == Some(Kind::ListItem)
            && starts_marker(&src[end..])
    };
    if keeps {
        end as u32
    } else {
        (end - eol) as u32
    }
}

fn starts_marker(rest: &[u8]) -> bool {
    match rest[0] {
        b'-' | b'*' | b'+' | b'>' => true,
        c if c.is_ascii_digit() => {
            let digits = rest.iter().take_while(|b| b.is_ascii_digit()).count();
            matches!(rest.get(digits), Some(b'.' | b')'))
        }
        _ => false,
    }
}

fn eol_len(src: &[u8], at: usize) -> usize {
    match src.get(at) {
        Some(b'\r') if src.get(at + 1) == Some(&b'\n') => 2,
        Some(b'\n' | b'\r') => 1,
        _ => 0,
    }
}

fn item_with_content(rest: &[u8]) -> bool {
    let marker = rest.iter().take_while(|b| b.is_ascii_digit()).count() + 1;
    starts_list_item(rest) && rest[marker..].iter().any(|&b| !is_space_or_tab(b))
}
