use super::{
    AFTER_TASK_MARKER, DEFERRED_ATTRIBUTES, DESCRIPTION_TERM, EMPTY_LAST_LINE, HAS_ATTRIBUTES,
    HEADING_TAIL, Kind, Parser, SPREAD, UNCHECKED, is_space_or_tab,
};
use crate::attributes::{
    Attributes, DeferredBlock, block_open, chain_start, is_container, may_end_inline_element,
    plain, trailing_block,
};
use crate::directive::parse;
use crate::inline::scan::unescape;
use crate::{Options, Span};

#[derive(Clone, Copy)]
pub(super) struct HeadingBlock {
    pub open: usize,
    pub close: usize,
    /// Where a trailing run of text directives resumes the heading's text after the block.
    pub tail: Option<usize>,
}

impl<const MDX: bool> Parser<'_, '_, MDX> {
    #[cold]
    #[inline(never)]
    pub(super) fn heading_block(&self, start: usize, end: usize) -> Option<HeadingBlock> {
        let search_end = if self.options.contains(Options::ENABLE_TEXT_DIRECTIVE) {
            self.before_directive_run(start, end)
        } else {
            end
        };
        let (open, close) = trailing_block(&self.src[start..search_end])?;
        let (open, close) = (start + open, start + close);
        Attributes::parse(&self.text[open + 1..close])?;
        #[cfg(feature = "mdx")]
        if MDX && crate::mdx::is_expression(&self.text[open + 1..close]) {
            return None;
        }
        let tail = self.src[close + 1..end]
            .iter()
            .any(|&c| !is_space_or_tab(c))
            .then_some(close + 1);
        // An inline element ending right before the block reads it first, so the block pass decides.
        if tail.is_none()
            && self.options.contains(Options::ENABLE_ATTRIBUTES)
            && may_end_inline_element(self.src, chain_start(self.text, open))
        {
            return None;
        }
        Some(HeadingBlock { open, close, tail })
    }

    /// A trailing run of text directives is heading text that owns its own `{...}`.
    fn before_directive_run(&self, start: usize, end: usize) -> usize {
        let line = &self.src[..end];
        let mut spans = Vec::new();
        let mut i = start;
        while i < end {
            if line[i] == b':'
                && (i == 0 || line[i - 1] != b':')
                && let Some(parts) = parse(line, i + 1)
                && !(parts.end == parts.name_end && line.get(parts.end) == Some(&b':'))
            {
                spans.push((i, parts.end));
                i = parts.end;
                continue;
            }
            i += 1;
        }
        let mut pos = end;
        for &(span_start, span_end) in spans.iter().rev() {
            if span_end != pos {
                break;
            }
            pos = span_start;
            while pos > start && is_space_or_tab(line[pos - 1]) {
                pos -= 1;
            }
        }
        pos
    }

    #[cold]
    #[inline(never)]
    pub(super) fn setext_attributes(&mut self, record: usize) {
        let b = self.out.items[record];
        let last_ix = (b.first_line + b.line_count - 1) as usize;
        let last = self.out.lines[last_ix];
        let mut text_end = last.end as usize;
        while text_end > last.start as usize && is_space_or_tab(self.src[text_end - 1]) {
            text_end -= 1;
        }
        let Some(block) = self.heading_block(last.start as usize, text_end) else {
            return;
        };
        let mut end = block.open;
        while end > last.start as usize && is_space_or_tab(self.src[end - 1]) {
            end -= 1;
        }
        self.out.lines[last_ix].end = end as u32;
        if end == last.start as usize && b.line_count > 1 {
            self.out.items[record].flags |= EMPTY_LAST_LINE;
        }
        if let Some(tail) = block.tail {
            self.out.lines.push(Span::new(tail, text_end));
            self.out.items[record].line_count += 1;
            self.out.items[record].flags |= HEADING_TAIL;
        }
        self.record_attributes(record, Span::new(block.open + 1, block.close));
    }

    /// A trailing `{...}` in a fence's info string holds the code block's attributes; returns where the info then ends.
    #[cold]
    #[inline(never)]
    pub(super) fn fence_attributes(
        &self,
        info_start: usize,
        info_end: usize,
    ) -> Option<(usize, Span)> {
        let mut end = info_end;
        while end > info_start && is_space_or_tab(self.src[end - 1]) {
            end -= 1;
        }
        if end == 0 || self.src[end - 1] != b'}' {
            return None;
        }
        let open = block_open(self.src, info_start, end)?;
        let escaped = |at: usize| {
            self.src[..at]
                .iter()
                .rev()
                .take_while(|&&c| c == b'\\')
                .count()
                % 2
                == 1
        };
        if escaped(open) || escaped(end - 1) {
            return None;
        }
        Attributes::parse(&unescape(&self.text[open + 1..end - 1]))?;
        let mut before = open;
        while before > info_start && is_space_or_tab(self.src[before - 1]) {
            before -= 1;
        }
        Some((before, Span::new(open + 1, end - 1)))
    }

    pub(super) fn record_attributes(&mut self, record: usize, inner: Span) {
        self.out.items[record].flags |= HAS_ATTRIBUTES;
        self.out.attributes.push((record as u32, inner));
    }
}

#[derive(Clone, Copy)]
struct Frame {
    record: u32,
    kind: Kind,
    first: u32,
    prev: u32,
    /// For a list, whether it is tight, once a block inside has asked.
    tight: Option<bool>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Lead {
    Nothing,
    Text,
    LineBreak,
}

struct TrailingBlock {
    open: usize,
    inner: Span,
    lead: Lead,
}

impl<const MDX: bool> Parser<'_, '_, MDX> {
    /// Gives each `{...}` ending a paragraph, cell, term or heading to its block, as markdown-it-attrs places them.
    #[cold]
    #[inline(never)]
    pub(super) fn place_block_attributes(&mut self) {
        let none = u32::MAX;
        let mut stack = vec![Frame {
            record: none,
            kind: Kind::Close,
            first: none,
            prev: none,
            tight: None,
        }];
        let mut removed = Vec::new();
        for idx in 0..self.out.items.len() {
            let b = self.out.items[idx];
            if b.kind == Kind::Close {
                let frame = stack.pop().unwrap_or(stack[0]);
                if let Some(parent) = stack.last_mut() {
                    parent.prev = frame.record;
                }
                continue;
            }
            let parent = stack.last_mut().unwrap();
            if parent.first == none {
                parent.first = idx as u32;
            }
            match b.kind {
                Kind::Paragraph if b.flags & DESCRIPTION_TERM != 0 => self.single_line(idx),
                Kind::Paragraph if self.paragraph_attributes(idx, &mut stack) => {
                    removed.push(idx as u32);
                    continue;
                }
                Kind::TableCell => self.single_line(idx),
                Kind::Heading if b.flags & HAS_ATTRIBUTES == 0 => self.deferred_heading(idx),
                _ => {}
            }
            let parent = stack.last_mut().unwrap();
            if is_container(b.kind) {
                stack.push(Frame {
                    record: idx as u32,
                    kind: b.kind,
                    first: none,
                    prev: none,
                    tight: None,
                });
            } else {
                parent.prev = idx as u32;
            }
        }
        if !removed.is_empty() {
            self.remove_records(&removed);
        }
        self.out.attributes.sort_by_key(|&(record, _)| record);
        self.out.deferred.sort_by_key(|d| d.owner);
    }

    fn remove_records(&mut self, removed: &[u32]) {
        let mut moved = Vec::with_capacity(self.out.items.len());
        let mut gone = removed.iter().peekable();
        let mut kept = 0;
        for index in 0..self.out.items.len() as u32 {
            moved.push(kept);
            if gone.next_if_eq(&&index).is_none() {
                self.out.items[kept as usize] = self.out.items[index as usize];
                kept += 1;
            }
        }
        self.out.items.truncate(kept as usize);
        for entry in &mut self.out.attributes {
            entry.0 = moved[entry.0 as usize];
        }
        for d in &mut self.out.deferred {
            d.owner = moved[d.owner as usize];
            if d.item != u32::MAX {
                d.item = moved[d.item as usize];
            }
        }
    }

    fn trailing_block(&self, record: usize) -> Option<TrailingBlock> {
        let b = self.out.items[record];
        let lines = b.lines(&self.out);
        let last = *lines.last()?;
        let mut end = last.end as usize;
        while end > last.start as usize && is_space_or_tab(self.src[end - 1]) {
            end -= 1;
        }
        if end == 0 || self.src[end - 1] != b'}' {
            return None;
        }
        let open = block_open(self.src, last.start as usize, end)?;
        let inner = Span::new(open + 1, end - 1);
        Attributes::parse(&self.text[open + 1..end - 1])?;
        let first = lines[0].start as usize;
        // A backtick in the block may close a code span opened earlier in the paragraph.
        let code_span = memchr::memchr(b'`', &self.src[open..end]).is_some()
            && memchr::memchr(b'`', &self.src[first.min(open)..open]).is_some();
        // A cell is parsed on its own, so no directive in the cells before it can reach its block.
        let line_start = if b.kind == Kind::TableCell {
            last.start as usize
        } else {
            memchr::memrchr2(b'\n', b'\r', &self.src[..open]).map_or(0, |i| i + 1)
        };
        if code_span || !self.plain_text(line_start, open, end) {
            return None;
        }
        let lead = if self.src[last.start as usize..open]
            .iter()
            .any(|&c| !is_space_or_tab(c))
            || (lines.len() == 1 && b.flags & AFTER_TASK_MARKER != 0)
        {
            Lead::Text
        } else if lines.len() == 1 {
            Lead::Nothing
        } else {
            Lead::LineBreak
        };
        Some(TrailingBlock { open, inner, lead })
    }

    /// A block can only be read from text the inline parser leaves as text, outside any directive.
    fn plain_text(&self, line_start: usize, open: usize, end: usize) -> bool {
        let math = self
            .options
            .intersects(Options::ENABLE_MATH_SINGLE_DOLLAR | Options::ENABLE_MATH_MULTI_DOLLAR);
        let directives = self.options.contains(Options::ENABLE_TEXT_DIRECTIVE);
        let escaped = self.src[..open]
            .iter()
            .rev()
            .take_while(|&&c| c == b'\\')
            .count()
            % 2
            == 1;
        if escaped || !plain(&self.src[open..end], math) {
            return false;
        }
        !(directives
            && memchr::memchr_iter(b':', &self.src[line_start..open]).any(|i| {
                parse(&self.src[..end], line_start + i + 1).is_some_and(|parts| parts.end > open)
            }))
    }

    /// Returns whether the paragraph went away, its attributes having gone to the block before it.
    fn paragraph_attributes(&mut self, record: usize, stack: &mut [Frame]) -> bool {
        let Some(block) = self.trailing_block(record) else {
            return false;
        };
        let parent = *stack.last().unwrap();
        match block.lead {
            Lead::Nothing => {
                if parent.prev != u32::MAX
                    && matches!(
                        self.out.items[parent.prev as usize].kind,
                        Kind::List | Kind::Table | Kind::ThematicBreak
                    )
                {
                    if parent.kind == Kind::ListItem
                        && self.follows_blank_line(self.out.items[record].start as usize)
                    {
                        self.out.items[parent.record as usize].flags |= SPREAD;
                        if let [.., list, _] = stack {
                            list.tight = Some(false);
                        }
                    }
                    self.record_attributes(parent.prev as usize, block.inner);
                    return true;
                }
                self.out.items[record].line_count = 0;
                self.record_attributes(record, block.inner);
            }
            Lead::Text => self.line_end_attributes(record, &parent, &block),
            Lead::LineBreak => {
                let target = self.own_line_target(record, stack, block.open);
                if self.breaks_hard_before(record, block.open) {
                    let b = self.out.items[record];
                    let last = (b.first_line + b.line_count - 1) as usize;
                    self.out.lines[last] = Span::new(block.open, block.open);
                    self.out.items[record].flags |= EMPTY_LAST_LINE | HAS_ATTRIBUTES;
                } else {
                    self.out.items[record].line_count -= 1;
                }
                self.record_attributes(target, block.inner);
                if let Some(block) = self.trailing_block(record)
                    && block.lead == Lead::Text
                {
                    self.line_end_attributes(record, &parent, &block);
                }
            }
        }
        false
    }

    /// A hard break before the block's line stays, except a backslash one when the line has a prefix.
    fn breaks_hard_before(&self, record: usize, open: usize) -> bool {
        let b = self.out.items[record];
        let previous = self.out.lines[(b.first_line + b.line_count - 2) as usize];
        let line = &self.src[previous.start as usize..previous.end as usize];
        let spaces = line.iter().rev().take_while(|&&c| c == b' ').count();
        let backslashes = line.iter().rev().take_while(|&&c| c == b'\\').count();
        let line_start = memchr::memrchr2(b'\n', b'\r', &self.src[..open]).map_or(0, |i| i + 1);
        spaces >= 2 || (backslashes % 2 == 1 && open == line_start)
    }

    fn line_end_attributes(&mut self, record: usize, parent: &Frame, block: &TrailingBlock) {
        let item = (parent.first == record as u32
            && match parent.kind {
                Kind::ListItem => true,
                Kind::DescriptionDetails => {
                    self.out.items[parent.record as usize].flags & SPREAD == 0
                }
                _ => false,
            })
        .then_some(parent.record);
        let b = self.out.items[record];
        if b.line_count == 1 && self.out.lines[b.first_line as usize].start as usize == block.open {
            // Only a task marker comes before the block, so nothing inline can read it first.
            self.out.items[record].line_count = 0;
            self.record_attributes(item.unwrap_or(record as u32) as usize, block.inner);
            return;
        }
        self.defer(record, item, block);
    }

    fn defer(&mut self, record: usize, item: Option<u32>, block: &TrailingBlock) {
        self.out.items[record].flags |= DEFERRED_ATTRIBUTES | HAS_ATTRIBUTES;
        self.out.deferred.push(DeferredBlock {
            owner: record as u32,
            item: item.unwrap_or(u32::MAX),
            open: block.open as u32,
            inner: block.inner,
        });
    }

    fn single_line(&mut self, record: usize) {
        if let Some(block) = self.trailing_block(record)
            && block.lead == Lead::Text
        {
            self.defer(record, None, &block);
        }
    }

    fn deferred_heading(&mut self, record: usize) {
        if let Some(block) = self.trailing_block(record)
            && block.lead == Lead::Text
            && may_end_inline_element(self.src, chain_start(self.text, block.open))
        {
            self.defer(record, None, &block);
        }
    }

    /// A block on a line of its own goes on the block it is written after, at the level its `>` markers and indentation put it.
    fn own_line_target(&self, record: usize, stack: &mut [Frame], open: usize) -> usize {
        let line_start =
            |at: usize| memchr::memrchr2(b'\n', b'\r', &self.src[..at]).map_or(0, |i| i + 1);
        let prefix = &self.src[line_start(open)..open];
        let markers = memchr::memchr_iter(b'>', prefix).count();
        let ancestors = &stack[1..];
        let mut quotes = 0;
        for (i, frame) in ancestors.iter().enumerate() {
            match frame.kind {
                Kind::Blockquote => {
                    quotes += 1;
                    if markers < quotes {
                        return frame.record as usize;
                    }
                }
                Kind::ListItem | Kind::DescriptionDetails => {
                    let content = self.content_start(frame);
                    if prefix.len() < content - line_start(content) {
                        let target = if i > 0 { ancestors[i - 1] } else { *frame };
                        return target.record as usize;
                    }
                }
                _ => {}
            }
        }
        if let [.., list, item] = &mut *stack
            && item.kind == Kind::ListItem
            && list.kind == Kind::List
        {
            // Every item asks about the same list, so the answer is kept: scanning it for each one is quadratic.
            let list_record = list.record as usize;
            let tight = *list
                .tight
                .get_or_insert_with(|| self.list_is_tight(list_record));
            return if tight { item.record as usize } else { record };
        }
        match stack.last() {
            Some(item)
                if item.kind == Kind::DescriptionDetails
                    && self.out.items[item.record as usize].flags & SPREAD == 0 =>
            {
                item.record as usize
            }
            _ => record,
        }
    }

    /// A list is tight only when none of its items is spread either.
    fn list_is_tight(&self, list: usize) -> bool {
        let items = &self.out.items;
        if items[list].flags & SPREAD != 0 {
            return false;
        }
        let mut depth = 0;
        for b in &items[list + 1..] {
            match b.kind {
                Kind::Close if depth == 0 => break,
                Kind::Close => depth -= 1,
                Kind::ListItem if depth == 0 && b.flags & SPREAD != 0 => return false,
                kind if is_container(kind) => depth += 1,
                _ => {}
            }
        }
        true
    }

    /// A task item's checkbox marks where its content starts.
    fn content_start(&self, frame: &Frame) -> usize {
        let container = self.out.items[frame.record as usize];
        if frame.kind == Kind::ListItem && container.tag != UNCHECKED {
            let mut i = container.start as usize;
            while i < self.src.len()
                && (self.src[i].is_ascii_digit()
                    || matches!(self.src[i], b'-' | b'+' | b'*' | b'.' | b')'))
            {
                i += 1;
            }
            while i < self.src.len() && is_space_or_tab(self.src[i]) {
                i += 1;
            }
            return i;
        }
        match frame.first {
            u32::MAX => container.start as usize,
            first => self.out.items[first as usize].start as usize,
        }
    }

    /// Whether the line before `offset` holds nothing but `>` markers and whitespace.
    fn follows_blank_line(&self, offset: usize) -> bool {
        let before = &self.src[..offset];
        let Some(line_start) = memchr::memrchr(b'\n', before) else {
            return false;
        };
        let mut previous = &before[..line_start];
        if previous.last() == Some(&b'\r') {
            previous = &previous[..previous.len() - 1];
        }
        let from = memchr::memrchr(b'\n', previous).map_or(0, |i| i + 1);
        previous[from..]
            .iter()
            .all(|&c| matches!(c, b' ' | b'\t' | b'>'))
    }
}
