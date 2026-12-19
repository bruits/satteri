use satteri_arena::{DocumentBuilder, Mdast, NodePosition};
use satteri_ast::mdast::MdastNodeType;

use super::scan::is_space_or_tab;
use super::{Ctx, Inlines, K, Mark};
use crate::Options;
use crate::defs::Definitions;
use crate::directive::{encode, parse, parse_remembering};

impl Inlines {
    /// The label is scanned as its own scope, so its brackets and delimiters never pair with outer ones.
    #[inline(never)]
    pub(super) fn text_directive(
        &mut self,
        text: &str,
        pos: usize,
        options: Options,
        definitions: &Definitions,
    ) -> Option<usize> {
        let bytes = text.as_bytes();
        // An escaped colon is text, so a directive may start right after it.
        let escapes = bytes[..pos.saturating_sub(1)]
            .iter()
            .rev()
            .take_while(|&&b| b == b'\\')
            .count();
        if pos > 0 && bytes[pos - 1] == b':' && escapes % 2 == 0 {
            return None;
        }
        let parts = parse_remembering(bytes, pos + 1, Some(&mut self.attribute_failures))?;
        if parts.end == parts.name_end && bytes.get(parts.end) == Some(&b':') {
            return None;
        }
        let (start, mut end) = parts.label.unwrap_or((parts.end, parts.end));
        while end > start && is_space_or_tab(bytes[end - 1]) {
            end -= 1;
        }
        let mut m = Mark::new(K::Directive, pos, parts.end);
        m.data = start as u32;
        m.count = end as u32;
        let ix = self.push(m);
        if start < end {
            let brackets = std::mem::take(&mut self.brackets);
            let wikis = std::mem::take(&mut self.wikis);
            // The label's text ends early, so what fails in it may not fail in the whole text.
            let attribute_failures = std::mem::take(&mut self.attribute_failures);
            #[cfg(feature = "mdx")]
            let scans = std::mem::take(&mut self.mdx.scans);
            let saved = (
                self.scope_links_closed,
                std::mem::take(&mut self.code_runs),
                std::mem::take(&mut self.math_runs),
                self.paren_title_failed,
                self.atext_run,
                self.email_failed_at,
                self.guard,
                self.first_marker,
                self.first_marker_wrapped,
                self.source_continues,
            );
            self.floor = start as u32;
            self.source_continues = true;
            self.scan(&text[..end], start, options, definitions);
            (
                self.scope_links_closed,
                self.code_runs,
                self.math_runs,
                self.paren_title_failed,
                self.atext_run,
                self.email_failed_at,
                self.guard,
                self.first_marker,
                self.first_marker_wrapped,
                self.source_continues,
            ) = saved;
            self.brackets = brackets;
            self.wikis = wikis;
            self.attribute_failures = attribute_failures;
            #[cfg(feature = "mdx")]
            {
                self.mdx.scans = scans;
            }
            self.wrap(ix);
        }
        self.floor = parts.end as u32;
        Some(parts.end)
    }

    #[inline(never)]
    pub(super) fn emit_text_directive(
        &self,
        ctx: &Ctx<'_>,
        b: &mut DocumentBuilder<'_, Mdast>,
        m: &Mark,
        pos: NodePosition,
    ) -> Option<(u32, u32, u32)> {
        let name_start = m.pos as usize + 1;
        let parts = parse(&ctx.text.as_bytes()[..m.end as usize], name_start)?;
        let data = encode(
            ctx.text,
            (name_start, parts.name_end),
            parts.attributes,
            b,
            |b, a, e| ctx.str_ref(&self.segs, b, a as u32, e as u32),
        );
        let node_type = MdastNodeType::TextDirective as u8;
        if m.data >= m.count {
            b.add_leaf_with_position(node_type, pos, &data);
            return None;
        }
        b.open_node_with_position(node_type, pos, &data);
        Some((m.child, m.data, m.count))
    }
}
