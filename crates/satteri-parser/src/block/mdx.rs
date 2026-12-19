use super::{Kind, Leaf, LeafKind, MDX_HOLD, Parser, TAB_STOP, is_space_or_tab};
use crate::inline::mdx::{BANG, NOT_A_TAG};
use crate::mdx::{
    ContainerLineCheck, Containers, Esm, Scans, is_jsx_name_start, scan_mdx_esm,
    scan_mdx_expression_block, scan_mdx_inline_expression, scan_mdx_inline_expression_in_container,
    scan_mdx_jsx_block, scan_mdx_jsx_tag_end_in, try_parse_esm, validate_expression_body,
};

pub(crate) const ESM: u8 = b'e';
pub(crate) const FLOW: u8 = b'<';

const UNCLOSED_EXPRESSION: &str =
    "Unexpected end of file in expression, expected a corresponding closing brace for `{`";
const LAZY_TAG: &str = "Unexpected lazy line in container, expected line to be prefixed with `>` when in a block quote, whitespace when in a list, etc";
const LAZY_EXPRESSION: &str = "Unexpected lazy line in expression in container, expected line to be prefixed with `>` when in a block quote, whitespace when in a list, etc";

#[inline(never)]
pub(crate) fn esm_start(line: &[u8]) -> bool {
    let word = match line.first() {
        Some(b'i') => b"import".as_slice(),
        Some(b'e') => b"export".as_slice(),
        _ => return false,
    };
    line.starts_with(word)
        && match line.get(word.len()) {
            Some(b' ' | b'\t' | b'{') => true,
            Some(b'*' | b'\n' | b'\r') => word == b"export",
            _ => false,
        }
}

impl<const MDX: bool> Parser<'_, '_, MDX> {
    /// ESM opens only in the first column, outside any container but a list whose item closed.
    #[inline(never)]
    pub(super) fn mdx_esm(&mut self, depth: &mut usize) -> bool {
        let start = self.first_nonspace;
        if start != self.line_start
            || !esm_start(&self.src[start..])
            || self.open[..*depth].iter().any(|c| c.kind != Kind::List)
            || matches!(
                self.leaf,
                Some(Leaf {
                    kind: LeafKind::Paragraph,
                    ..
                })
            )
        {
            return false;
        }
        let Some(len) = scan_mdx_esm(&self.src[start..]) else {
            return false;
        };
        let end = self.esm_end(start, start + len);
        self.mdx_leaf(depth, ESM, start, end);
        true
    }

    /// A block that ends inside unfinished JS continues across the blank lines oxc needs to complete it.
    fn esm_end(&self, start: usize, scanned: usize) -> usize {
        let src = self.src;
        let candidate = self.text[start..scanned].trim_end();
        if candidate.is_empty() {
            return scanned;
        }
        let mut allocator = oxc_allocator::Allocator::default();
        if !matches!(try_parse_esm(candidate, &mut allocator), Esm::Incomplete) {
            return scanned;
        }
        let mut end = scanned;
        let mut pos = scanned;
        loop {
            let blank_start = pos;
            while pos < src.len() && matches!(src[pos], b'\n' | b'\r' | b' ' | b'\t') {
                pos += 1;
            }
            if pos == blank_start || pos >= src.len() {
                return end;
            }
            let chunk_start = pos;
            while pos < src.len() {
                pos = next_line(src, pos);
                if pos < src.len() && matches!(src[pos], b'\n' | b'\r') {
                    break;
                }
            }
            if pos == chunk_start {
                return end;
            }
            end = pos;
            match try_parse_esm(self.text[start..end].trim_end(), &mut allocator) {
                Esm::Incomplete => {}
                _ => return end,
            }
        }
    }

    #[inline(never)]
    pub(super) fn mdx_flow(&mut self, depth: &mut usize, c: u8) -> bool {
        let mut scans = std::mem::take(&mut self.mdx_scans);
        let flow = self.mdx_flow_with(depth, c, &mut scans);
        self.mdx_scans = scans;
        flow
    }

    #[expect(
        clippy::too_many_lines,
        reason = "the flow scans and the diagnostics of their failures share the line checks"
    )]
    fn mdx_flow_with(&mut self, depth: &mut usize, c: u8, scans: &mut Scans) -> bool {
        let start = self.first_nonspace;
        let at = *depth;
        let rest = &self.src[start..];
        let check = |rest: &[u8]| self.mdx_prefix(at, self.src.len() - rest.len());
        let shape = |shape: &mut Vec<u32>| self.mdx_shape(at, shape);
        let containers = (at > 0).then_some(Containers {
            check: &check,
            shape: &shape,
        });
        let check: Option<ContainerLineCheck<'_>> = containers.map(|containers| containers.check);
        let len = if c == b'<' {
            scan_mdx_jsx_block(rest, check, scans)
        } else {
            scan_mdx_expression_block(rest, containers, scans)
        };
        // A paragraph's lazy line keeps every container open, so the construct's next lines are lazy too.
        let lazy_context = at < self.open.len()
            && matches!(
                self.leaf,
                Some(Leaf {
                    kind: LeafKind::Paragraph,
                    ..
                })
            );
        let all = if lazy_context { self.open.len() } else { at };
        let check_all = |rest: &[u8]| self.mdx_prefix(all, self.src.len() - rest.len());
        let shape_all = |shape: &mut Vec<u32>| self.mdx_shape(all, shape);
        let all_containers = Containers {
            check: &check_all,
            shape: &shape_all,
        };
        let Some(len) = len else {
            let mut error = None;
            let mut hold = 0;
            if c == b'{' {
                // A flow expression cannot continue on a lazy line, which micromark rejects outright.
                let lazy = all > 0
                    && scan_mdx_inline_expression_in_container(rest, all_containers, false, scans)
                        .is_none();
                let inline = match containers {
                    Some(containers) => {
                        scan_mdx_inline_expression_in_container(rest, containers, true, scans)
                    }
                    None => scan_mdx_inline_expression(rest, scans),
                };
                match inline {
                    Some((_, _, len)) if !lazy => {
                        if start + len > self.line_end {
                            hold = start + len;
                        }
                        // micromark parses the body before it sees the text after `}`.
                        if at == 0 || start + len <= self.line_end {
                            self.mdx_validate(start + 1, start + len - 1);
                        }
                    }
                    _ => error = Some(UNCLOSED_EXPRESSION),
                }
            } else {
                match rest.get(1) {
                    Some(b'!') => error = Some(BANG),
                    Some(b' ' | b'\t' | b'\n' | b'\r' | b'>' | b'/') | None => {}
                    Some(_) if is_jsx_name_start(rest, 1) => {}
                    Some(_) => error = Some(NOT_A_TAG),
                }
                // Lines inside a tag that failed as flow never start containers, as in micromark.
                if let Some(tag) = scan_mdx_jsx_tag_end_in(rest, check, scans)
                    && start + tag > self.line_end
                {
                    hold = start + tag;
                    if lazy_context && let Some(line) = self.mdx_lazy_line(all, start + tag) {
                        self.out.mdx_errors.push((line, LAZY_TAG.to_string()));
                    }
                } else if all > 0 {
                    let lazy = std::cell::Cell::new(None);
                    let lenient = |rest: &[u8]| {
                        let line = self.src.len() - rest.len();
                        Some(self.mdx_prefix(all, line).unwrap_or_else(|| {
                            lazy.set(lazy.get().or(Some(line)));
                            0
                        }))
                    };
                    if scan_mdx_jsx_tag_end_in(rest, Some(&lenient), scans).is_some()
                        && let Some(line) = lazy.get()
                    {
                        error = Some(LAZY_TAG);
                        hold = line;
                    }
                }
            }
            if let Some(message) = error {
                let at = if message == LAZY_TAG { hold } else { start };
                self.out.mdx_errors.push((at, message.to_string()));
                if message == LAZY_TAG {
                    hold = 0;
                }
            }
            if hold > 0 {
                self.mdx_hold = hold;
                self.line_pending |= MDX_HOLD;
            }
            return false;
        };
        if self.mdx_lazy_expression(at, start + len) {
            return false;
        }
        if lazy_context && let Some(line) = self.mdx_lazy_line(all, start + len) {
            let message = if c == b'<' { LAZY_TAG } else { LAZY_EXPRESSION };
            self.out.mdx_errors.push((line, message.to_string()));
        }
        self.mdx_leaf(depth, FLOW, start, start + len);
        true
    }

    fn mdx_validate(&mut self, from: usize, to: usize) {
        let mut allocator = oxc_allocator::Allocator::default();
        if let Some((offset, detail)) =
            validate_expression_body(&self.text[from..to], &mut allocator)
        {
            self.out.mdx_errors.push((
                from + offset,
                format!("Could not parse expression with oxc: {detail}"),
            ));
        }
    }

    // Only expression bodies skip the scanners' container check, so a lazy line here is inside one.
    fn mdx_lazy_expression(&mut self, depth: usize, end: usize) -> bool {
        let prefixed = self.open[..depth].iter().any(|c| {
            matches!(
                c.kind,
                Kind::Blockquote | Kind::ListItem | Kind::FootnoteDefinition
            )
        });
        if !prefixed {
            return false;
        }
        let Some(line) = self.mdx_lazy_line(depth, end) else {
            return false;
        };
        let after_prefixes = (0..depth)
            .rev()
            .find_map(|kept| self.mdx_prefix(kept, line));
        self.out.mdx_errors.push((
            line + after_prefixes.unwrap_or(0),
            LAZY_EXPRESSION.to_string(),
        ));
        true
    }

    fn mdx_lazy_line(&self, depth: usize, end: usize) -> Option<usize> {
        let mut line = next_line(self.src, self.line_end);
        while line < end {
            if self.mdx_prefix(depth, line).is_none() {
                return Some(line);
            }
            line = next_line(self.src, line);
        }
        None
    }

    fn mdx_leaf(&mut self, depth: &mut usize, tag: u8, start: usize, end: usize) {
        let mut content_end = end;
        while content_end > start && matches!(self.src[content_end - 1], b'\n' | b'\r') {
            content_end -= 1;
        }
        self.add_leaf(depth, LeafKind::Mdx(content_end as u32), Kind::Mdx, start);
        let col = 1 + self
            .open
            .iter()
            .map(|c| match c.kind {
                Kind::Blockquote => 2,
                Kind::ListItem => c.content_indent,
                Kind::FootnoteDefinition => TAB_STOP,
                _ => 0,
            })
            .sum::<u32>();
        let b = self.leaf_block_mut();
        b.tag = tag;
        b.aux = col;
        self.add_leaf_line(start);
        self.set_blank_flags(*depth, false);
        if self.line_end >= content_end {
            self.close_leaf();
        }
    }

    #[inline(never)]
    pub(super) fn mdx_hold_paragraph(&mut self) {
        self.line_pending &= !MDX_HOLD;
        if let Some(leaf) = self.leaf.as_mut()
            && leaf.kind == LeafKind::Paragraph
        {
            leaf.kind = LeafKind::Mdx(self.mdx_hold as u32);
        }
    }

    /// Whether the line belonged to the leaf; a held paragraph gives back blank and later lines.
    #[inline(never)]
    pub(super) fn mdx_continue(&mut self, end: u32) -> bool {
        let Some(leaf) = self.leaf else { return false };
        let held = self.out.items[leaf.record as usize].kind == Kind::Paragraph;
        if held && (self.blank || self.line_start >= end as usize) {
            self.leaf = Some(Leaf {
                kind: LeafKind::Paragraph,
                ..leaf
            });
            return false;
        }
        self.add_leaf_line(self.offset);
        let depth = self.open.len();
        self.set_blank_flags(depth, false);
        if held {
            if self.line_end >= end as usize {
                self.leaf = Some(Leaf {
                    kind: LeafKind::Paragraph,
                    ..leaf
                });
            }
        } else if self.line_end >= end as usize {
            self.close_leaf();
        }
        true
    }

    /// What `mdx_prefix` reads of the first `depth` containers, so containers of equal shapes prefix every line alike.
    fn mdx_shape(&self, depth: usize, shape: &mut Vec<u32>) {
        shape.extend(self.open[..depth].iter().filter_map(|c| match c.kind {
            Kind::Blockquote => Some(0),
            Kind::ListItem => Some(c.content_indent + 1),
            Kind::FootnoteDefinition => Some(TAB_STOP + 1),
            _ => None,
        }));
    }

    /// `None` when the line does not continue the first `depth` containers.
    fn mdx_prefix(&self, depth: usize, line: usize) -> Option<usize> {
        let src = self.src;
        let line_end = memchr::memchr2(b'\n', b'\r', &src[line..]).map_or(src.len(), |i| line + i);
        let blank = src[line..line_end].iter().all(|&b| is_space_or_tab(b));
        let mut at = line;
        let mut col = 0u32;
        for c in &self.open[..depth] {
            match c.kind {
                Kind::Blockquote => {
                    while at < line_end && is_space_or_tab(src[at]) {
                        col = next_column(col, src[at]);
                        at += 1;
                    }
                    if at >= line_end || src[at] != b'>' {
                        return None;
                    }
                    at += 1;
                    col += 1;
                    match src.get(at) {
                        Some(b' ') => {
                            at += 1;
                            col += 1;
                        }
                        Some(b'\t') if at < line_end => {
                            if TAB_STOP - col % TAB_STOP == 1 {
                                at += 1;
                            }
                            col += 1;
                        }
                        _ => {}
                    }
                }
                Kind::ListItem | Kind::FootnoteDefinition => {
                    if blank {
                        return Some(line_end - line);
                    }
                    let want = if c.kind == Kind::ListItem {
                        c.content_indent
                    } else {
                        TAB_STOP
                    };
                    let target = col + want;
                    while col < target {
                        match src.get(at) {
                            Some(b' ') if at < line_end => {
                                col += 1;
                                at += 1;
                            }
                            Some(b'\t') if at < line_end => {
                                let next = next_column(col, b'\t');
                                if next > target {
                                    col = target;
                                } else {
                                    col = next;
                                    at += 1;
                                }
                            }
                            _ => return None,
                        }
                    }
                }
                _ => {}
            }
        }
        Some(at - line)
    }
}

fn next_column(col: u32, b: u8) -> u32 {
    if b == b'\t' {
        col + TAB_STOP - col % TAB_STOP
    } else {
        col + 1
    }
}

fn next_line(src: &[u8], from: usize) -> usize {
    match memchr::memchr2(b'\n', b'\r', &src[from..]) {
        Some(i) if src[from + i] == b'\r' && src.get(from + i + 1) == Some(&b'\n') => from + i + 2,
        Some(i) => from + i + 1,
        None => src.len(),
    }
}
