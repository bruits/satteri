use satteri_arena::{DocumentBuilder, Mdast, NodePosition, StringRef};
use satteri_ast::mdast::{MathData, MdastNodeType};

use super::{CODE_SYNTH, Ctx, Inlines, K, Mark, scan};
use crate::Options;

impl Inlines {
    /// remark-math pairs a `$` run with the next run of the same length, with no flanking rule.
    #[inline(never)]
    pub(super) fn math_span(&mut self, bytes: &[u8], pos: usize, options: Options) -> usize {
        let run = scan::scan_while(&bytes[pos..], |c| c == b'$');
        let enabled = options
            & if run == 1 {
                Options::ENABLE_MATH_SINGLE_DOLLAR
            } else {
                Options::ENABLE_MATH_MULTI_DOLLAR
            };
        if enabled.is_empty() || self.math_runs.has_no_closer(run, pos) {
            return pos + run;
        }
        let mut i = pos + run;
        while let Some(off) = scan::find1(&bytes[i..], b'$') {
            let q = i + off;
            let len = scan::scan_while(&bytes[q..], |c| c == b'$');
            if len == run {
                let (mut from, mut to) = (pos + run, q);
                let inner = &bytes[from..to];
                let lead = if inner.starts_with(b"\r\n") {
                    2
                } else {
                    usize::from(matches!(inner.first(), Some(b' ' | b'\n' | b'\r')))
                };
                let trail = if inner.ends_with(b"\r\n") {
                    2
                } else {
                    usize::from(matches!(inner.last(), Some(b' ' | b'\n' | b'\r')))
                };
                if lead > 0
                    && trail > 0
                    && !inner.iter().all(|&c| matches!(c, b' ' | b'\n' | b'\r'))
                {
                    from += lead;
                    to = (to - trail).max(from);
                }
                self.literal_value(K::Math, bytes, (pos, q + run), (from, to));
                return q + run;
            }
            i = q + len;
        }
        self.math_runs.record(bytes, pos + run, b'$');
        pos + run
    }

    #[inline(never)]
    pub(super) fn emit_math(
        &self,
        ctx: &Ctx<'_>,
        b: &mut DocumentBuilder<'_, Mdast>,
        m: &Mark,
        pos: NodePosition,
    ) {
        let value = if m.flags == CODE_SYNTH {
            b.alloc_string(&self.synth[m.data as usize..m.child as usize])
        } else {
            ctx.str_ref(&self.segs, b, m.data, m.child)
        };
        let data = MathData {
            meta: StringRef::empty(),
            value,
        };
        b.add_leaf_with_position(MdastNodeType::InlineMath as u8, pos, &data.to_bytes());
    }
}
