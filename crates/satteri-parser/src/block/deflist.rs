use super::{Block, DESCRIPTION_TERM, HAS_ATTRIBUTES, Kind, Open, Parser, SPREAD, is_space_or_tab};
use crate::defs::{Definitions, take_definitions};

impl<const MDX: bool> Parser<'_, '_, MDX> {
    #[inline(never)]
    pub(super) fn open_definition(&mut self, depth: &mut usize, in_paragraph: bool) -> bool {
        let marker = self.first_nonspace;
        if !matches!(self.peek(marker + 1), b' ' | b'\t' | b'\n') {
            return false;
        }
        let parent = if *depth == 0 {
            None
        } else {
            Some(self.open[*depth - 1].kind)
        };
        let loose = if parent == Some(Kind::DescriptionList) {
            self.previous_line_blank(*depth)
        } else {
            let Some(loose) = self.make_term(*depth, in_paragraph) else {
                return false;
            };
            *depth = self.open.len();
            loose
        };
        let marker_offset = self.indent;
        let start = self.offset;
        self.advance_to(marker + 1);
        let (offset, column, partial_tab) = (self.offset, self.column, self.partial_tab);
        while self.column - column <= 5 && is_space_or_tab(self.peek(self.offset)) {
            self.advance_offset(1, true);
        }
        let spaces = self.column - column;
        let padding = if spaces >= 5 {
            (self.offset, self.column, self.partial_tab) = (offset, column, partial_tab);
            self.advance_offset(1, true);
            2
        } else {
            1 + spaces
        };
        self.add_container(depth, Kind::DescriptionDetails, start);
        let line_end = self.line_end as u32;
        let details = self.open.last_mut().unwrap();
        details.content_indent = marker_offset + padding;
        details.marker_line_end = line_end;
        if loose {
            let record = details.record as usize;
            self.out.items[record].flags |= SPREAD;
        }
        true
    }

    fn previous_line_blank(&self, depth: usize) -> bool {
        self.open[depth - 1..].iter().any(|c| c.last_line_blank)
            || self.leaf.is_some_and(|l| l.last_line_blank)
    }

    /// Returns whether a blank line separates the term from the marker.
    fn make_term(&mut self, depth: usize, in_paragraph: bool) -> Option<bool> {
        let mut loose = false;
        if in_paragraph && depth == self.open.len() {
            let record = self.leaf?.record as usize;
            let p = self.out.items[record];
            // A task marker alone on its line takes the next line as its paragraph.
            if self
                .pending_task
                .is_some_and(|(_, _, paragraph)| paragraph as usize == record)
                || (p.line_count != 1 && !self.only_definitions_before_last(&p))
            {
                return None;
            }
            self.close_leaf();
        } else if self.leaf.is_some() || depth != self.open.len() {
            return None;
        }
        let record = self.out.items.len().checked_sub(1)?;
        let p = self.out.items[record];
        if p.kind != Kind::Paragraph || p.line_count != 1 {
            return None;
        }
        let reopens = self
            .closed_description_list
            .filter(|&(_, close)| close as usize + 1 == record);
        let gap = memchr::memchr2_iter(b'\n', b'\r', &self.src[p.end as usize..self.line_start])
            .filter(|&i| {
                let at = p.end as usize + i;
                !(self.src[at] == b'\n' && at > 0 && self.src[at - 1] == b'\r')
            })
            .count();
        if !in_paragraph {
            if reopens.is_none() && gap > 2 {
                return None;
            }
            loose = gap >= 2;
            if loose {
                self.note_child(depth);
            }
        }
        let line = self.out.lines[p.first_line as usize];
        let mut end = line.end as usize;
        while end > line.start as usize && is_space_or_tab(self.src[end - 1]) {
            end -= 1;
        }
        let mut term = p;
        term.flags |= DESCRIPTION_TERM | HAS_ATTRIBUTES;
        term.end = end as u32;
        let list = match reopens {
            Some((list, _)) => {
                self.out.items.remove(record - 1);
                self.out.items[record - 1] = term;
                list as usize
            }
            None => {
                let mut list = Block::new(Kind::DescriptionList, p.start as usize);
                list.end = end as u32;
                self.out.items[record] = list;
                self.out.items.push(term);
                record
            }
        };
        self.closed_description_list = None;
        self.container_mut(depth).last_child = list as u32;
        let mut open = Open::new(Kind::DescriptionList, list, self.line_number);
        open.has_child = true;
        open.last_child = self.out.items.len() as u32 - 1;
        self.open.push(open);
        Some(loose)
    }

    /// Definitions before a term's line leave it a one-line paragraph once taken.
    fn only_definitions_before_last(&self, p: &Block) -> bool {
        let lines = p.lines(&self.out);
        if lines.len() < 2 || self.src.get(lines[0].start as usize) != Some(&b'[') {
            return false;
        }
        let mut scratch = Vec::new();
        let consumed =
            take_definitions(self.text, lines, &mut Definitions::default(), &mut scratch);
        consumed + 1 == lines.len()
    }

    pub(super) fn note_closed_description_list(&mut self, record: u32) {
        self.closed_description_list = Some((record, self.out.items.len() as u32 - 1));
    }
}
