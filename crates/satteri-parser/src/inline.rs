use satteri_arena::{DocumentBuilder, Mdast, NodePosition, StringRef};
use satteri_ast::mdast::MdastNodeType;

use crate::Span;
use crate::defs::Definitions;

#[derive(Default)]
pub(crate) struct Inlines {
    scratch: String,
}

impl Inlines {
    /// `lines` are the leaf's content lines in order; the last line still carries its trailing whitespace.
    pub(crate) fn parse<'a>(
        &mut self,
        source: &'a str,
        _options: u32,
        _definitions: &Definitions,
        b: &mut DocumentBuilder<'a, Mdast>,
        lines: &[Span],
    ) {
        let Some(last) = lines.last() else { return };
        let bytes = source.as_bytes();
        let mut end = last.end as usize;
        while end > last.start as usize && matches!(bytes[end - 1], b' ' | b'\t') {
            end -= 1;
        }
        let start = lines[0].start as usize;
        if start >= end {
            return;
        }
        self.scratch.clear();
        let mut contiguous = true;
        for (i, line) in lines.iter().enumerate() {
            let line_end = if i + 1 == lines.len() {
                end
            } else {
                line.end as usize
            };
            self.scratch
                .push_str(&source[line.start as usize..line_end]);
            if i + 1 < lines.len() {
                let eol = if bytes[line_end] == b'\r' && bytes.get(line_end + 1) == Some(&b'\n') {
                    2
                } else {
                    1
                };
                self.scratch.push_str(&source[line_end..line_end + eol]);
                contiguous &= lines[i + 1].start as usize == line_end + eol;
            }
        }
        let value = if contiguous {
            StringRef::new(start as u32, (end - start) as u32)
        } else {
            b.alloc_string(&self.scratch)
        };
        b.add_leaf_with_position(
            MdastNodeType::Text as u8,
            NodePosition {
                start_offset: start as u32,
                end_offset: end as u32,
                ..NodePosition::default()
            },
            &value.as_bytes(),
        );
    }
}
