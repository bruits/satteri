use super::{Kind, LeafKind, Parser, is_space_or_tab, skip_spaces};

pub(super) const ALERT_BODY: u8 = 16;

const ALERT_TYPES: [&[u8]; 5] = [b"note", b"tip", b"important", b"warning", b"caution"];

impl<const MDX: bool> Parser<'_, '_, MDX> {
    #[inline(never)]
    pub(super) fn open_alert(&mut self, depth: &mut usize) -> bool {
        let at = self.offset + usize::from(self.partial_tab);
        if !is_alert_tag(&self.src[at.min(self.line_end)..self.line_end]) {
            return false;
        }
        // The tag acts as the first line of a paragraph, so the next line may continue it lazily.
        self.add_leaf(depth, LeafKind::Paragraph, Kind::Paragraph, self.line_end);
        self.leaf_block_mut().flags |= ALERT_BODY;
        self.set_blank_flags(*depth, false);
        true
    }

    #[cold]
    #[inline(never)]
    pub(super) fn settle_alert_body(&mut self, record: usize) -> bool {
        let b = self.out.items[record];
        if b.line_count > 0 {
            let first = self.out.lines[b.first_line as usize];
            let b = &mut self.out.items[record];
            b.start = skip_spaces(self.src, first.start).min(first.end);
            b.flags &= !ALERT_BODY;
            return false;
        }
        self.out.items.truncate(record);
        let depth = self.open.len();
        let parent = self.container_mut(depth);
        parent.has_child = false;
        parent.last_child = u32::MAX;
        true
    }
}

#[inline(always)]
fn is_alert_tag(rest: &[u8]) -> bool {
    let Some(name) = rest.strip_prefix(b"[!") else {
        return false;
    };
    ALERT_TYPES.iter().any(|t| {
        name.len() > t.len()
            && name[..t.len()].eq_ignore_ascii_case(t)
            && name[t.len()] == b']'
            && name[t.len() + 1..].iter().all(|&c| is_space_or_tab(c))
    })
}
