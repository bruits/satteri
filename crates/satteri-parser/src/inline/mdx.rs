use satteri_arena::{DocumentBuilder, Mdast, NodePosition};
use satteri_ast::mdast::{ExpressionData, MdastNodeType};

use super::{Ctx, Inlines, K, Mark, Seg};
use crate::mdx::{
    column_at, parse_jsx_tag, scan_mdx_inline_expression, scan_mdx_inline_jsx,
    validate_expression_body, validate_jsx_expressions,
};

const UNCLOSED_EXPRESSION: &str =
    "Unexpected end of file in expression, expected a corresponding closing brace for `{`";
pub(crate) const BANG: &str = "Unexpected character `!` (U+0021) before name, expected a character that can start a name, such as a letter, `$`, or `_` (note: to create a comment in MDX, use `{/* text */}`)";
pub(crate) const NOT_A_TAG: &str = "Unexpected character after `<`, expected a valid JSX tag (note: to create a link in MDX, use `[text](url)`)";
/// Marks a `<` that ends the text, whose next source byte decides whether it is an error.
const AT_END: &str = "";

impl Inlines {
    #[inline(never)]
    pub(super) fn mdx_tag(&mut self, bytes: &[u8], pos: usize) -> usize {
        if let Some(len) = scan_mdx_inline_jsx(&bytes[pos..]) {
            self.mdx_opened |= bytes[pos + 1] != b'/';
            self.push(Mark::new(K::Jsx, pos, pos + len));
            return pos + len;
        }
        match bytes.get(pos + 1) {
            Some(b'!') => self.mdx_pending.push((pos as u32, BANG)),
            // `<` before whitespace is a less-than sign in prose.
            Some(b' ' | b'\t' | b'\n' | b'\r') => {}
            None => self.mdx_pending.push((pos as u32, AT_END)),
            _ => self.mdx_pending.push((pos as u32, NOT_A_TAG)),
        }
        pos + 1
    }

    #[inline(never)]
    pub(super) fn mdx_expression(&mut self, bytes: &[u8], pos: usize) -> usize {
        match scan_mdx_inline_expression(&bytes[pos..]) {
            Some((_, _, len)) => {
                self.push(Mark::new(K::Expr, pos, pos + len));
                pos + len
            }
            None => {
                self.mdx_pending.push((pos as u32, UNCLOSED_EXPRESSION));
                pos + 1
            }
        }
    }

    #[inline(never)]
    pub(super) fn mdx_flush_errors(&mut self, ctx: &Ctx<'_>) {
        for (at, message) in self.mdx_pending.drain(..) {
            let offset = ctx.offset(&self.segs, at) as usize;
            let message = if message == AT_END {
                match ctx.source.as_bytes().get(offset + 1) {
                    Some(b' ' | b'\t') => continue,
                    _ => NOT_A_TAG,
                }
            } else {
                message
            };
            self.mdx.errors.push((offset, message.to_string()));
        }
    }

    #[inline(never)]
    pub(super) fn mdx_emit_tag<'a>(
        &mut self,
        ctx: &Ctx<'_>,
        b: &mut DocumentBuilder<'a, Mdast>,
        m: &Mark,
        at: NodePosition,
    ) {
        let raw = &ctx.text[m.pos as usize..m.end as usize];
        let col = column_at(ctx.source.as_bytes(), at.start_offset as usize);
        let tag = parse_jsx_tag(raw, col, 0);
        let segs = &self.segs;
        validate_jsx_expressions(
            raw,
            &tag.attrs,
            |rel| ctx.offset(segs, m.pos + rel as u32) as usize,
            &mut self.mdx.allocator,
            &mut self.mdx.errors,
        );
        self.mdx.tag(ctx.source, b, &tag, at, false);
    }

    #[inline(never)]
    pub(super) fn mdx_emit_expression<'a>(
        &mut self,
        ctx: &Ctx<'_>,
        b: &mut DocumentBuilder<'a, Mdast>,
        m: &Mark,
        at: NodePosition,
    ) {
        let (from, to) = (m.pos + 1, m.end - 1);
        let value = match self.mdx_checked_value(ctx, m) {
            Some(v) => b.alloc_string(&v),
            None => ctx.str_ref(&self.segs, b, from, to),
        };
        b.add_leaf_with_position(
            MdastNodeType::MdxTextExpression as u8,
            at,
            &ExpressionData { value }.to_bytes(),
        );
    }

    /// A closing tag with nothing open is dropped from the text around it, which stays one node.
    /// mdx-js counts an expression's value in an image's alt text.
    #[inline(never)]
    pub(super) fn mdx_alt_expression(&mut self, ctx: &Ctx<'_>, m: &Mark, alt: &mut String) {
        match self.mdx_checked_value(ctx, m) {
            Some(value) => alt.push_str(&value),
            None => alt.push_str(&ctx.text[m.pos as usize + 1..m.end as usize - 1]),
        }
    }

    /// The expression's value when it differs from its source text, after reporting a parse error.
    fn mdx_checked_value(&mut self, ctx: &Ctx<'_>, m: &Mark) -> Option<String> {
        let (from, to) = (m.pos + 1, m.end - 1);
        let mut stops = Vec::new();
        let value = expression_value(ctx, &self.segs, from, to, &mut stops);
        let body = value
            .as_deref()
            .unwrap_or(&ctx.text[from as usize..to as usize]);
        if let Some((offset, detail)) = validate_expression_body(body, &mut self.mdx.allocator) {
            let logical = match stops.iter().rposition(|&(v, _)| v as usize <= offset) {
                Some(i) => stops[i].1 + (offset as u32 - stops[i].0),
                None => from + offset as u32,
            };
            self.mdx.errors.push((
                ctx.offset(&self.segs, logical) as usize,
                format!("Could not parse expression with oxc: {detail}"),
            ));
        }
        value
    }

    #[inline(never)]
    pub(super) fn mdx_orphan_close(&mut self, ctx: &Ctx<'_>, m: &Mark) -> bool {
        if self.mdx.has_open() || ctx.text.as_bytes().get(m.pos as usize + 1) != Some(&b'/') {
            return false;
        }
        let raw = &ctx.text[m.pos as usize..m.end as usize];
        let tag = parse_jsx_tag(raw, 1, 0);
        let start = ctx.offset(&self.segs, m.pos);
        self.mdx.orphan_close(start as usize, &tag.name);
        true
    }

    #[inline(always)]
    pub(super) fn mdx_drain<'a>(&mut self, ctx: &Ctx<'_>, b: &mut DocumentBuilder<'a, Mdast>) {
        if self.mdx.has_open() {
            self.mdx.drain(ctx.source, b);
        }
    }
}

/// micromark drops up to two columns of indent from each continuation line of an expression.
fn expression_value(
    ctx: &Ctx<'_>,
    segs: &[Seg],
    from: u32,
    to: u32,
    stops: &mut Vec<(u32, u32)>,
) -> Option<String> {
    let text = &ctx.text[from as usize..to as usize];
    let bytes = text.as_bytes();
    let first = memchr::memchr2(b'\n', b'\r', bytes)?;
    let source = ctx.source.as_bytes();
    let mut out = String::with_capacity(text.len());
    out.push_str(&text[..first]);
    let mut i = first;
    while i < bytes.len() {
        let eol = if bytes[i] == b'\r' && bytes.get(i + 1) == Some(&b'\n') {
            2
        } else {
            1
        };
        out.push_str(&text[i..i + eol]);
        i += eol;
        let line = from + i as u32;
        let mut real = i;
        let seg = if ctx.segmented {
            segs.partition_point(|s| s.logical <= line)
                .saturating_sub(1)
        } else {
            0
        };
        if ctx.segmented
            && segs[seg].virtual_spaces
            && segs[seg].logical == line
            && let Some(next) = segs.get(seg + 1)
        {
            let pad = (next.logical - line) as usize;
            out.push_str(&text[i..(i + pad).min(bytes.len())]);
            real = (i + pad).min(bytes.len());
        }
        let mut column = column_at(source, ctx.offset(segs, from + real as u32) as usize) - 1;
        let mut stripped = 0;
        i = real;
        while i < bytes.len() && stripped < 2 {
            match bytes[i] {
                b' ' => {
                    stripped += 1;
                    column += 1;
                }
                b'\t' => {
                    let width = 4 - column % 4;
                    let strip = (2 - stripped).min(width);
                    stripped += strip;
                    out.extend(std::iter::repeat_n(' ', width - strip));
                    column += width;
                }
                _ => break,
            }
            i += 1;
        }
        stops.push((out.len() as u32, from + i as u32));
        let end = memchr::memchr2(b'\n', b'\r', &bytes[i..]).map_or(bytes.len(), |e| i + e);
        out.push_str(&text[i..end]);
        i = end;
    }
    Some(out)
}
