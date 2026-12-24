use satteri_arena::{DocumentBuilder, Mdast};
use satteri_ast::mdast::MdastNodeType;

use super::{Ctx, Inlines, K, Mark, NONE};
use crate::Options;
use crate::attributes::{Attributes, block_len};

impl Inlines {
    pub(crate) fn configure(&mut self, options: Options) {
        self.inline_attributes = options & (Options::ENABLE_ATTRIBUTES | Options::ENABLE_MDX)
            == Options::ENABLE_ATTRIBUTES;
        self.simd_min = if options.intersects(Options::ENABLE_MDX | Options::ENABLE_BRACE_SPANS) {
            super::BRACE_SIMD_MIN
        } else {
            super::SIMD_MIN
        };
        self.cjk_friendly = options.contains(Options::ENABLE_CJK_FRIENDLY_EMPHASIS);
        self.keep_final_break = false;
        self.kept.clear();
        self.deferred = None;
    }

    /// Puts the `{...}` blocks written right after an inline element on it; returns where the text resumes.
    #[cold]
    #[inline(never)]
    pub(super) fn read_attributes(
        &mut self,
        ctx: &Ctx<'_>,
        b: &mut DocumentBuilder<'_, Mdast>,
        next: u32,
        content_end: u32,
        text_from: u32,
    ) -> (u32, u32) {
        let Some(node) = b.last_sibling_id() else {
            return (text_from, next);
        };
        let node_type = b.arena_ref().get_node(node).node_type;
        let eligible = [
            MdastNodeType::Emphasis,
            MdastNodeType::Strong,
            MdastNodeType::Delete,
            MdastNodeType::InlineCode,
            MdastNodeType::Link,
            MdastNodeType::LinkReference,
            MdastNodeType::Image,
            MdastNodeType::ImageReference,
        ];
        if !eligible.iter().any(|&t| t as u8 == node_type) {
            return (text_from, next);
        }
        let text = ctx.text;
        let mut limit = content_end;
        let mut cur = next;
        while cur != NONE {
            let m = &self.marks[cur as usize];
            if m.pos >= limit {
                break;
            }
            if !read_as_written(text, m) {
                limit = m.pos;
                break;
            }
            cur = m.next;
        }
        // A mark that runs past the blocks read ends them where it starts.
        let (pos, merged) = loop {
            let mut pos = text_from as usize;
            let mut merged: Option<Attributes<'_>> = None;
            while let Some(len) = block_len(&text.as_bytes()[pos..limit as usize])
                && let Some(attributes) = Attributes::parse(&text[pos + 1..pos + len - 1])
            {
                match &mut merged {
                    Some(m) => m.merge(attributes),
                    None => merged = Some(attributes),
                }
                pos += len;
            }
            if merged.is_none() {
                break (pos, merged);
            }
            match self.mark_crossing(next, pos as u32) {
                Some(at) if at < limit => limit = at.max(text_from),
                _ => break (pos, merged),
            }
        };
        // Reading through the end of the text takes the block deferred there off its paragraph.
        if pos == text.len() && merged.is_some() {
            self.deferred = None;
        }
        let Some(attributes) = merged else {
            return (text_from, next);
        };
        b.arena_mut().set_node_data(node, attributes.encode());
        let mut cur = next;
        while cur != NONE && self.marks[cur as usize].pos < pos as u32 {
            cur = self.marks[cur as usize].next;
        }
        (pos as u32, cur)
    }

    /// The start of the first mark from `cur` that emits something, begins before `at` and ends after it.
    fn mark_crossing(&self, mut cur: u32, at: u32) -> Option<u32> {
        while cur != NONE {
            let m = &self.marks[cur as usize];
            if m.pos >= at {
                return None;
            }
            if m.end > at && !matches!(m.kind, K::Text | K::Delim | K::Bracket) {
                return Some(m.pos);
            }
            cur = m.next;
        }
        None
    }

    /// Smart punctuation and directives inside a block deferred to the end of the text are its own text.
    #[cold]
    #[inline(never)]
    pub(super) fn keep_deferred_block_as_written(&mut self, ctx: &Ctx<'_>, content_end: u32) {
        let Some(open) = self.deferred else { return };
        let Some(cut) = self.logical_offset(ctx, open, content_end) else {
            return;
        };
        if self.mark_crossing(self.head, cut).is_some() {
            return;
        }
        let mut inside = Vec::new();
        let mut cur = self.head;
        while cur != NONE {
            let m = &self.marks[cur as usize];
            if m.pos >= cut {
                if !read_as_written(ctx.text, m) {
                    return;
                }
                inside.push(cur);
            }
            cur = m.next;
        }
        for i in inside {
            self.marks[i as usize].kind = K::Text;
        }
    }

    /// A deferred block no element took goes on its paragraph if it is still plain text, which the text then ends before.
    #[cold]
    #[inline(never)]
    pub(super) fn settle_deferred(
        &mut self,
        ctx: &Ctx<'_>,
        text_from: u32,
        content_end: u32,
    ) -> u32 {
        let Some(open) = self.deferred.take() else {
            return content_end;
        };
        let Some(mut cut) = self.logical_offset(ctx, open, content_end) else {
            return content_end;
        };
        if text_from > cut {
            return content_end;
        }
        self.kept.push(open);
        let text = ctx.text.as_bytes();
        while cut > text_from && matches!(text[cut as usize - 1], b' ' | b'\t') {
            cut -= 1;
        }
        cut
    }

    /// `None` for an offset outside this text, as a block left by a parse that never reached it is.
    fn logical_offset(&self, ctx: &Ctx<'_>, source: u32, len: u32) -> Option<u32> {
        let logical = if ctx.segmented {
            let i = self
                .segs
                .partition_point(|s| s.source <= source)
                .saturating_sub(1);
            let seg = self.segs.get(i)?;
            seg.logical + source.checked_sub(seg.source)?
        } else {
            source.checked_sub(ctx.base)?
        };
        (logical <= len).then_some(logical)
    }
}

/// Marks a `{...}` block can hold: smart punctuation and directives read as the characters written.
fn read_as_written(text: &str, m: &Mark) -> bool {
    match m.kind {
        // A block the block parser accepted wins over the brace span it would otherwise be.
        K::Text | K::Delim | K::Bracket | K::Directive | K::BraceSpan => true,
        K::Entity => text.as_bytes()[m.pos as usize] != b'&',
        _ => false,
    }
}
