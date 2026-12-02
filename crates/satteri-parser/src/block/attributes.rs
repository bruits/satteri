use super::{EMPTY_LAST_LINE, HAS_ATTRIBUTES, HEADING_TAIL, Parser, is_space_or_tab};
use crate::attributes::{Attributes, trailing_block};
use crate::directive::parse;
use crate::{ENABLE_DIRECTIVE, Span};

#[derive(Clone, Copy)]
pub(super) struct HeadingBlock {
    pub open: usize,
    pub close: usize,
    /// Where a trailing run of text directives resumes the heading's text after the block.
    pub tail: Option<usize>,
}

impl Parser<'_, '_> {
    #[cold]
    #[inline(never)]
    pub(super) fn heading_block(&self, start: usize, end: usize) -> Option<HeadingBlock> {
        let search_end = if self.options & ENABLE_DIRECTIVE != 0 {
            self.before_directive_run(start, end)
        } else {
            end
        };
        let (open, close) = trailing_block(&self.src[start..search_end])?;
        let (open, close) = (start + open, start + close);
        Attributes::parse(&self.text[open + 1..close])?;
        let tail = self.src[close + 1..end]
            .iter()
            .any(|&c| !is_space_or_tab(c))
            .then_some(close + 1);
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

    pub(super) fn record_attributes(&mut self, record: usize, inner: Span) {
        self.out.items[record].flags |= HAS_ATTRIBUTES;
        self.out.attributes.push((record as u32, inner));
    }
}
