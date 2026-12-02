use super::{
    Block, KEEP_FIRST_INDENT, KEEPS_FINAL_EOL, Kind, Leaf, LeafKind, Parser, SPREAD,
    is_space_or_tab, skip_line_ending,
};
use crate::Span;
use crate::defs::take_definitions;
use crate::directive::{colon_run, interrupts, parse};

impl Parser<'_, '_> {
    pub(super) fn directive_ends_leaf(&mut self, all_matched: bool, leaf_matched: bool) -> bool {
        let Some(leaf) = self.leaf else { return false };
        self.find_first_nonspace();
        let paragraph = match leaf.kind {
            LeafKind::Paragraph => true,
            LeafKind::Table if leaf_matched => false,
            _ => return false,
        };
        let s = self.first_nonspace;
        if self.peek(s) != b':' {
            return false;
        }
        let run = colon_run(&self.src[..self.line_end], s) as u32;
        if self.indent < 4
            && (interrupts(&self.src[s..self.line_end])
                || (paragraph && !all_matched && run >= 3 && !self.lazy_line_continues(leaf)))
        {
            return true;
        }
        paragraph && self.fence_closes(self.open.len(), run).is_some()
    }

    /// A lazy line still completes a pending task item or an unfinished definition.
    fn lazy_line_continues(&mut self, leaf: Leaf) -> bool {
        if self
            .pending_task
            .is_some_and(|(_, _, paragraph)| paragraph == leaf.record)
        {
            return true;
        }
        let p = self.out.items[leaf.record as usize];
        let first = p.first_line as usize;
        let lines = &self.out.lines[first..first + p.line_count as usize];
        if lines.first().is_none_or(|l| {
            self.src[l.start as usize..l.end as usize]
                .trim_ascii_start()
                .first()
                != Some(&b'[')
        }) {
            return false;
        }
        let mut lines = lines.to_vec();
        lines.push(Span::new(self.offset, self.line_end));
        let found = self.out.definitions.len();
        let consumed = take_definitions(self.text, &lines, self.defs, &mut self.out.definitions);
        self.out.definitions.truncate(found);
        consumed == lines.len()
    }

    pub(super) fn directive_line(
        &mut self,
        depth: &mut usize,
        indented: bool,
        leaf_is_container: bool,
    ) -> bool {
        let may_open = match self.leaf.map(|l| l.kind) {
            Some(LeafKind::Paragraph) => return false,
            Some(LeafKind::Table) => !leaf_is_container,
            _ => true,
        };
        (!indented && may_open && self.open_directive(depth)) || self.close_directive_fence(*depth)
    }

    fn open_directive(&mut self, depth: &mut usize) -> bool {
        let s = self.first_nonspace;
        let line = &self.src[..self.line_end];
        let colons = colon_run(line, s);
        if colons < 2 || (colons > 2 && self.open.len() >= u8::MAX as usize) {
            return false;
        }
        let Some(parts) = parse(line, s + colons) else {
            return false;
        };
        if colons == 2 && !line[parts.end..].iter().all(|&c| is_space_or_tab(c)) {
            return false;
        }
        let aux = self.out.infos.len() as u32;
        self.out.infos.push(Span::new(s + colons, parts.name_end));
        let (attrs_start, attrs_end) = parts.attributes.unwrap_or((0, 0));
        self.out.infos.push(Span::new(attrs_start, attrs_end));
        let label = parts.label.filter(|(a, e)| a < e);
        if colons == 2 {
            self.close_unmatched(*depth);
            self.close_leaf();
            self.ensure_can_contain(depth, Kind::LeafDirective);
            let mut b = Block::new(Kind::LeafDirective, s);
            b.flags = KEEP_FIRST_INDENT;
            b.end = parts.end as u32;
            b.aux = aux;
            b.first_line = self.out.lines.len() as u32;
            if let Some((a, e)) = label {
                b.line_count = 1;
                self.out.lines.push(Span::new(a, e));
            }
            self.push_child(*depth, b);
            let line = self.line_number;
            for c in self.open[..*depth].iter_mut().rev() {
                if c.start_line != line {
                    break;
                }
                if c.kind == Kind::ListItem {
                    c.marker_line_end = parts.end as u32;
                }
            }
        } else {
            self.add_container(depth, Kind::ContainerDirective, s);
            let line_end = self.line_end as u32;
            let open = self.open.last_mut().unwrap();
            open.content_indent = colons as u32;
            open.marker_line_end = line_end;
            let record = open.record as usize;
            self.out.items[record].aux = aux;
            if let Some((a, e)) = label {
                let mut b = Block::new(Kind::DirectiveLabel, a - 1);
                b.flags = KEEP_FIRST_INDENT;
                b.end = e as u32 + 1;
                b.first_line = self.out.lines.len() as u32;
                b.line_count = 1;
                self.out.lines.push(Span::new(a, e));
                self.push_child(*depth, b);
            }
        }
        self.set_blank_flags(*depth, false);
        true
    }

    fn fence_closes(&self, depth: usize, run: u32) -> Option<usize> {
        for i in (0..depth).rev() {
            let c = &self.open[i];
            match c.kind {
                Kind::ContainerDirective if run >= c.content_indent => return Some(i),
                Kind::ContainerDirective | Kind::List | Kind::ListItem => {}
                _ => return None,
            }
        }
        None
    }

    pub(super) fn close_directive_fence(&mut self, depth: usize) -> bool {
        let mut at = self.offset;
        let mut column = self.column;
        while at < self.line_end && column - self.column < 3 && is_space_or_tab(self.src[at]) {
            column += if self.src[at] == b'\t' {
                4 - column % 4
            } else {
                1
            };
            at += 1;
        }
        if self.peek(at) != b':' {
            return false;
        }
        let run = colon_run(&self.src[..self.line_end], at);
        let pure = matches!(
            self.leaf.map(|l| l.kind),
            Some(LeafKind::Html(_) | LeafKind::Table)
        );
        if pure
            && !self.src[at + run..self.line_end]
                .iter()
                .all(|&c| is_space_or_tab(c))
        {
            return false;
        }
        let Some(found) = self.fence_closes(depth, run as u32) else {
            return false;
        };
        let len = self.open[found].content_indent;
        let mut count = depth - found;
        for c in self.open[..found].iter().rev() {
            match c.kind {
                Kind::ContainerDirective if c.content_indent == len => count += 1,
                Kind::List | Kind::ListItem => {}
                _ => break,
            }
        }
        if let Some(leaf) = self.leaf
            && matches!(leaf.kind, LeafKind::Html(t) if t <= 5)
        {
            let b = &mut self.out.items[leaf.record as usize];
            if b.line_count > 0 {
                let last = self.out.lines[(b.first_line + b.line_count - 1) as usize];
                b.end = skip_line_ending(self.src, last.end as usize) as u32;
                b.flags |= KEEPS_FINAL_EOL;
            }
            self.leaf_settled = true;
        }
        self.close_leaf();
        self.close_unmatched(depth);
        let line_end = self.line_end as u32;
        for _ in 0..count {
            if let Some(c) = self.open.last_mut()
                && c.kind == Kind::ContainerDirective
            {
                c.marker_line_end = line_end;
                c.last_line_blank = false;
            }
            self.close_container();
        }
        self.set_blank_flags(self.open.len(), false);
        true
    }

    /// A directive left open owns every line up to the one that closes it, except trailing empty ones.
    pub(super) fn unclosed_directive_end(&self) -> u32 {
        let mut end = if self.at_eof {
            self.src.len()
        } else {
            self.line_start
        };
        while end > 0 && matches!(self.src[end - 1], b'\n' | b'\r') {
            end -= 1;
        }
        end as u32
    }

    /// Remark makes a list item spread when a directive inside it holds a blank line.
    pub(super) fn directive_blank_line(&mut self, depth: usize) {
        if depth == 0 || self.open[depth - 1].kind != Kind::ContainerDirective {
            return;
        }
        // Only an empty line, not a whitespace one, loosens the enclosing list.
        let empty = self.line_end == self.line_start;
        for c in self.open[..depth].iter_mut().rev() {
            if c.kind != Kind::ContainerDirective {
                break;
            }
            c.last_line_blank = empty;
        }
        if let Some(item) = self.open[..depth]
            .iter()
            .rev()
            .find(|c| c.kind == Kind::ListItem)
        {
            self.out.items[item.record as usize].flags |= SPREAD;
        }
    }
}
