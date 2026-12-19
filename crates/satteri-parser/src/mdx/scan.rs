use rustc_hash::FxHashMap;

const MAX_MDX_NESTING: u32 = 32;

/// Outcomes of scans over one text, keyed by the bytes left after their start since every slice ends with the text.
#[derive(Default)]
pub(crate) struct Scans(Option<Box<Known>>);

/// Only a failed scan makes callers retry, so a text pays for this once one fails.
#[derive(Default)]
struct Known {
    outcomes: FxHashMap<u64, u32>,
    open_braces: Vec<u32>,
    template_braces: Vec<u32>,
    children_points: Vec<u32>,
    comment: Option<CommentScan>,
    shapes: FxHashMap<u64, u32>,
}

#[derive(Clone, Copy)]
enum Scan {
    Element,
    Children,
    /// Numbered by the line check the scan ran under, 0 for none.
    Expression(u32),
    InlineExpression(u32),
    /// Where a brace inside a template literal closes depends only on where it is, not on the count before it.
    TemplateBrace,
    InlineTemplateBrace,
}

/// The line check of the containers a scan runs in, with their shape: checks of equal shapes treat every line alike.
#[derive(Clone, Copy)]
pub(crate) struct Containers<'a> {
    pub(crate) check: ContainerLineCheck<'a>,
    pub(crate) shape: &'a dyn Fn(&mut Vec<u32>),
}

const MAX_CHECK: u32 = (1 << 23) - 1;

/// A block comment body scanned from `from` stopped at `stop`, so one starting anywhere between stops there too.
#[derive(Clone, Copy)]
struct CommentScan {
    from: u32,
    stop: u32,
    inline: bool,
    end: Option<u32>,
}

const FAILED: u32 = u32::MAX;

fn ended(outcome: u32) -> Option<usize> {
    (outcome != FAILED).then_some(outcome as usize)
}

fn key(scan: Scan, rest: usize, depth: u32) -> u64 {
    let (kind, check) = match scan {
        Scan::Element => (0, 0),
        Scan::Children => (1, 0),
        Scan::Expression(check) => (2, check),
        Scan::InlineExpression(check) => (3, check),
        Scan::TemplateBrace => (4, 0),
        Scan::InlineTemplateBrace => (5, 0),
    };
    (u64::from(check) << 41) | ((rest as u64) << 9) | (u64::from(depth) << 3) | kind
}

impl Known {
    fn number_check(
        &mut self,
        shape: &dyn Fn(&mut Vec<u32>),
        lazy_mode: bool,
        allow_lazy_body: bool,
    ) -> Option<u32> {
        let mut codes = Vec::new();
        shape(&mut codes);
        let mut id = 1;
        for code in codes {
            let next = u32::try_from(self.shapes.len() + 2).ok()?;
            id = *self
                .shapes
                .entry((u64::from(id) << 32) | u64::from(code))
                .or_insert(next);
        }
        let check = id.checked_mul(4)? | (u32::from(lazy_mode) << 1) | u32::from(allow_lazy_body);
        (check <= MAX_CHECK).then_some(check)
    }
}

impl Scans {
    #[inline]
    pub(crate) fn clear(&mut self) {
        if self.0.is_some() {
            self.drop_known();
        }
    }

    #[cold]
    #[inline(never)]
    fn drop_known(&mut self) {
        self.0 = None;
    }

    fn active(&self) -> bool {
        self.0.is_some()
    }

    fn known(&mut self) -> &mut Known {
        self.0.get_or_insert_with(Box::default)
    }

    /// The recorded outcome of a scan, `FAILED` when it failed.
    fn get(&self, scan: Scan, rest: usize, depth: u32) -> Option<u32> {
        self.0
            .as_ref()?
            .outcomes
            .get(&key(scan, rest, depth))
            .copied()
    }

    fn record(&mut self, scan: Scan, rest: usize, depth: u32, outcome: Option<usize>) {
        if outcome.is_some() && !self.active() {
            return;
        }
        self.known().outcomes.insert(
            key(scan, rest, depth),
            outcome.map_or(FAILED, |len| len as u32),
        );
    }
}

pub(crate) fn is_mdx_unicode_whitespace(s: &[u8], ix: usize) -> bool {
    let b = s[ix];
    if b.is_ascii_whitespace() {
        return true;
    }
    if b < 0x80 {
        return false;
    }
    let len = char_len_utf8(b);
    let end = ix + len;
    if end > s.len() {
        return false;
    }
    let Ok(text) = std::str::from_utf8(&s[ix..end]) else {
        return false;
    };
    let c = text.chars().next().unwrap();
    matches!(
        c,
        '\u{00A0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200A}' | '\u{202F}' | '\u{205F}' | '\u{3000}' | '\u{FEFF}'
    )
}

#[expect(
    clippy::match_same_arms,
    reason = "ASCII, the common case, is tested first"
)]
pub(crate) fn char_len_utf8(b: u8) -> usize {
    match b {
        0x00..=0x7F => 1,
        0xC0..=0xDF => 2,
        0xE0..=0xEF => 3,
        0xF0..=0xFF => 4,
        _ => 1,
    }
}

fn decode_utf8_char(s: &[u8], ix: usize) -> Option<char> {
    let end = (ix + char_len_utf8(s[ix])).min(s.len());
    std::str::from_utf8(&s[ix..end]).ok()?.chars().next()
}

pub(crate) fn is_jsx_name_start(s: &[u8], ix: usize) -> bool {
    let b = s[ix];
    if b < 0x80 {
        return b.is_ascii_alphabetic() || b == b'_' || b == b'$';
    }
    decode_utf8_char(s, ix).is_some_and(unicode_id_start::is_id_start)
}

pub(crate) fn is_jsx_name_continue(s: &[u8], ix: usize) -> bool {
    let b = s[ix];
    if b < 0x80 {
        return b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'$');
    }
    decode_utf8_char(s, ix).is_some_and(unicode_id_start::is_id_continue)
}

const REGEX_KEYWORDS: &[&[u8]] = &[
    b"await",
    b"case",
    b"delete",
    b"in",
    b"instanceof",
    b"new",
    b"of",
    b"return",
    b"throw",
    b"typeof",
    b"void",
    b"yield",
];

fn slash_is_regex(bytes: &[u8], pos: usize) -> bool {
    let mut i = pos;
    while i > 0 {
        i -= 1;
        match bytes[i] {
            b' ' | b'\t' | b'\n' | b'\r' => {}
            b')' | b']' | b'"' | b'\'' | b'`' => return false,
            b'+' if i > 0 && bytes[i - 1] == b'+' => return false,
            b'-' if i > 0 && bytes[i - 1] == b'-' => return false,
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'_' | b'$' => {
                let end = i + 1;
                while i > 0
                    && (bytes[i - 1].is_ascii_alphanumeric()
                        || bytes[i - 1] == b'_'
                        || bytes[i - 1] == b'$')
                {
                    i -= 1;
                }
                let word = &bytes[i..end];
                let is_keyword_boundary = i == 0
                    || (!bytes[i - 1].is_ascii_alphanumeric()
                        && bytes[i - 1] != b'_'
                        && bytes[i - 1] != b'$');
                if is_keyword_boundary && REGEX_KEYWORDS.contains(&word) {
                    return true;
                }
                return false;
            }
            _ => return true,
        }
    }
    true
}

fn scan_regex(bytes: &[u8], start: usize) -> usize {
    let mut ix = start + 1;
    while ix < bytes.len() {
        match bytes[ix] {
            b'/' => {
                ix += 1;
                while ix < bytes.len() && bytes[ix].is_ascii_alphanumeric() {
                    ix += 1;
                }
                return ix;
            }
            b'\\' => ix += 2,
            b'[' => {
                ix += 1;
                while ix < bytes.len() && bytes[ix] != b']' {
                    if bytes[ix] == b'\\' {
                        ix += 1;
                    }
                    ix += 1;
                }
                if ix < bytes.len() {
                    ix += 1;
                }
            }
            b'\n' | b'\r' => return ix,
            _ => ix += 1,
        }
    }
    ix
}

fn slash_is_regex_after(bytes: &[u8], ix: usize, prev_was_value: bool) -> bool {
    let prev_is_ident_char = {
        let mut j = ix;
        while j > 0 && matches!(bytes[j - 1], b' ' | b'\t') {
            j -= 1;
        }
        j > 0
            && (bytes[j - 1].is_ascii_alphanumeric()
                || bytes[j - 1] == b'_'
                || bytes[j - 1] == b'$')
    };
    let force_division = prev_was_value && !prev_is_ident_char;
    !force_division && slash_is_regex(bytes, ix)
}

fn skip_string(bytes: &[u8], start: usize) -> usize {
    let quote = bytes[start];
    let len = bytes.len();
    let mut ix = start + 1;
    while ix < len && bytes[ix] != quote && bytes[ix] != b'\n' && bytes[ix] != b'\r' {
        if bytes[ix] == b'\\' {
            ix += 1;
            if bytes.get(ix) == Some(&b'\r') && bytes.get(ix + 1) == Some(&b'\n') {
                ix += 1;
            }
        }
        ix += 1;
    }
    if ix < len && bytes[ix] == quote {
        ix += 1;
    }
    ix
}

pub(crate) fn line_comment_end(bytes: &[u8], start: usize) -> usize {
    memchr::memchr2(b'\n', b'\r', &bytes[start..]).map_or(bytes.len(), |i| start + i)
}

fn is_blank_line_next(bytes: &[u8], ix: usize) -> bool {
    let mut j = ix + 1;
    if bytes[ix] == b'\r' && j < bytes.len() && bytes[j] == b'\n' {
        j += 1;
    }
    let mut k = j;
    while k < bytes.len() && (bytes[k] == b' ' || bytes[k] == b'\t') {
        k += 1;
    }
    k >= bytes.len() || bytes[k] == b'\n' || bytes[k] == b'\r'
}

pub(crate) type ContainerLineCheck<'a> = &'a dyn Fn(&[u8]) -> Option<usize>;

#[derive(Copy, Clone, Eq, PartialEq)]
enum LineMode {
    Strict,
    Lazy,
}

fn check_container_after_newline(
    bytes: &[u8],
    ix: &mut usize,
    container_check: &Option<ContainerLineCheck<'_>>,
) -> Option<()> {
    if let Some(check) = container_check
        && *ix < bytes.len()
    {
        if let Some(skip) = check(&bytes[*ix..]) {
            *ix += skip;
        } else {
            return None;
        }
    }
    Some(())
}

fn check_container_after_newline_lazy(
    bytes: &[u8],
    ix: &mut usize,
    container_check: &Option<ContainerLineCheck<'_>>,
) -> LineMode {
    if let Some(check) = container_check
        && *ix < bytes.len()
    {
        if let Some(skip) = check(&bytes[*ix..]) {
            *ix += skip;
            return LineMode::Strict;
        }
        return LineMode::Lazy;
    }
    LineMode::Strict
}

pub(crate) fn scan_mdx_expression_end(bytes: &[u8], inline: bool) -> Option<usize> {
    scan_mdx_expression_end_inner(bytes, inline, None, false, true, 0, &mut Scans::default())
}

#[inline]
fn scan_mdx_expression_end_inner(
    bytes: &[u8],
    inline: bool,
    containers: Option<Containers<'_>>,
    lazy_mode: bool,
    allow_lazy_body: bool,
    nesting_depth: u32,
    scans: &mut Scans,
) -> Option<usize> {
    if nesting_depth > MAX_MDX_NESTING {
        return None;
    }
    if bytes.is_empty() || bytes[0] != b'{' {
        return None;
    }
    if !scans.active() {
        let check = containers.map(|containers| containers.check);
        let end = expression_end(
            bytes,
            inline,
            check,
            lazy_mode,
            allow_lazy_body,
            nesting_depth,
            None,
            scans,
        );
        if end.is_some() {
            return end;
        }
    }
    tracked_expression_end(
        bytes,
        inline,
        containers,
        lazy_mode,
        allow_lazy_body,
        nesting_depth,
        scans,
    )
}

/// Scans again noting the inner braces, which a failure fails too: each scans on exactly as this one did.
#[cold]
#[inline(never)]
fn tracked_expression_end(
    bytes: &[u8],
    inline: bool,
    containers: Option<Containers<'_>>,
    lazy_mode: bool,
    allow_lazy_body: bool,
    nesting_depth: u32,
    scans: &mut Scans,
) -> Option<usize> {
    let check = containers.map(|containers| containers.check);
    let number = match containers {
        None => Some(0),
        Some(containers) => {
            scans
                .known()
                .number_check(containers.shape, lazy_mode, allow_lazy_body)
        }
    };
    let Some(number) = number else {
        return expression_end(
            bytes,
            inline,
            check,
            lazy_mode,
            allow_lazy_body,
            nesting_depth,
            None,
            scans,
        );
    };
    let memo = if inline {
        Scan::InlineExpression(number)
    } else {
        Scan::Expression(number)
    };
    if let Some(known) = scans.get(memo, bytes.len(), nesting_depth) {
        return ended(known);
    }
    let base = scans.known().open_braces.len();
    let end = expression_end(
        bytes,
        inline,
        check,
        lazy_mode,
        allow_lazy_body,
        nesting_depth,
        Some(memo),
        scans,
    );
    let known = scans.known();
    if end.is_none() {
        for &rest in &known.open_braces[base..] {
            known
                .outcomes
                .insert(key(memo, rest as usize, nesting_depth), FAILED);
        }
    }
    known.open_braces.truncate(base);
    scans.record(memo, bytes.len(), nesting_depth, end);
    end
}

#[expect(
    clippy::too_many_lines,
    reason = "one byte state machine whose states share the scan's locals"
)]
#[expect(
    clippy::too_many_arguments,
    reason = "the scan's modes, plus where it records what it finds"
)]
fn expression_end(
    bytes: &[u8],
    inline: bool,
    container_check: Option<ContainerLineCheck<'_>>,
    lazy_mode: bool,
    allow_lazy_body: bool,
    nesting_depth: u32,
    memo: Option<Scan>,
    scans: &mut Scans,
) -> Option<usize> {
    let mut ix = 1;
    let mut depth: usize = 1;
    let mut current_line_lazy = false;
    let mut prev_was_value = false;
    macro_rules! mark_value {
        () => {
            prev_was_value = true;
        };
    }
    macro_rules! mark_op {
        () => {
            prev_was_value = false;
        };
    }

    macro_rules! reject_if_lazy {
        () => {
            if lazy_mode && !allow_lazy_body && current_line_lazy {
                return None;
            }
        };
    }

    while ix < bytes.len() && depth > 0 {
        match bytes[ix] {
            b'\n' => {
                if inline && is_blank_line_next(bytes, ix) {
                    return None;
                }
                ix += 1;
                if lazy_mode {
                    current_line_lazy =
                        check_container_after_newline_lazy(bytes, &mut ix, &container_check)
                            == LineMode::Lazy;
                } else {
                    check_container_after_newline(bytes, &mut ix, &container_check)?;
                }
            }
            b'\r' => {
                if inline && is_blank_line_next(bytes, ix) {
                    return None;
                }
                ix += 1;
                if ix < bytes.len() && bytes[ix] == b'\n' {
                    ix += 1;
                }
                if lazy_mode {
                    current_line_lazy =
                        check_container_after_newline_lazy(bytes, &mut ix, &container_check)
                            == LineMode::Lazy;
                } else {
                    check_container_after_newline(bytes, &mut ix, &container_check)?;
                }
            }
            b' ' | b'\t' => {
                ix += 1;
            }
            b'{' => {
                reject_if_lazy!();
                if let Some(memo) = memo {
                    let rest = bytes.len() - ix;
                    match scans.get(memo, rest, nesting_depth) {
                        Some(FAILED) => return None,
                        Some(len) => {
                            ix += len as usize;
                            mark_value!();
                            continue;
                        }
                        None => scans.known().open_braces.push(rest as u32),
                    }
                }
                depth += 1;
                ix += 1;
                mark_op!();
            }
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    reject_if_lazy!();
                    return Some(ix + 1);
                }
                reject_if_lazy!();
                if let Some(memo) = memo
                    && let Some(rest) = scans.known().open_braces.pop()
                {
                    let len = rest as usize - (bytes.len() - ix - 1);
                    scans.record(memo, rest as usize, nesting_depth, Some(len));
                }
                ix += 1;
                mark_value!();
            }
            b'"' | b'\'' => {
                reject_if_lazy!();
                if bytes[ix] == b'\''
                    && ix > 0
                    && (bytes[ix - 1].is_ascii_alphanumeric() || bytes[ix - 1] == b'_')
                {
                    ix += 1;
                    continue;
                }
                ix = skip_string(bytes, ix);
                mark_value!();
            }
            b'`' => {
                reject_if_lazy!();
                ix = template_end(bytes, ix + 1, inline, memo.is_some(), scans)?;
                mark_value!();
            }
            b'/' if ix + 1 < bytes.len() && bytes[ix + 1] == b'/' => {
                reject_if_lazy!();
                ix = line_comment_end(bytes, ix + 2);
            }
            b'/' if ix + 1 < bytes.len() && bytes[ix + 1] == b'*' => {
                reject_if_lazy!();
                ix = comment_end(bytes, ix + 2, inline, scans)?;
            }
            b'/' if slash_is_regex_after(bytes, ix, prev_was_value) => {
                reject_if_lazy!();
                ix = scan_regex(bytes, ix);
                mark_value!();
            }
            b'<' if ix + 1 < bytes.len()
                && (bytes[ix + 1].is_ascii_alphabetic()
                    || bytes[ix + 1] == b'_'
                    || bytes[ix + 1] == b'$'
                    || bytes[ix + 1] == b'/'
                    || bytes[ix + 1] == b'>') =>
            {
                reject_if_lazy!();
                if let Some(end) = scan_mdx_jsx_element_end(&bytes[ix..], nesting_depth + 1, scans)
                {
                    ix += end;
                    mark_value!();
                } else {
                    ix += 1;
                    mark_op!();
                }
            }
            b'a'..=b'z' | b'A'..=b'Z' | b'_' | b'$' | b'0'..=b'9' | b')' | b']' => {
                reject_if_lazy!();
                ix += 1;
                mark_value!();
            }
            _ => {
                reject_if_lazy!();
                ix += 1;
                mark_op!();
            }
        }
    }
    None
}

/// Where the template literal whose body starts at `from` ends, `None` when the expression it is in cannot end.
fn template_end(
    bytes: &[u8],
    from: usize,
    inline: bool,
    track: bool,
    scans: &mut Scans,
) -> Option<usize> {
    let memo = if inline {
        Scan::InlineTemplateBrace
    } else {
        Scan::TemplateBrace
    };
    let base = if track {
        scans.known().template_braces.len()
    } else {
        0
    };
    let mut ix = from;
    let mut template_depth: usize = 0;
    let end = loop {
        if ix >= bytes.len() {
            break None;
        }
        let opens = match bytes[ix] {
            b'`' if template_depth == 0 => break Some(ix + 1),
            b'\\' => {
                ix += 2;
                continue;
            }
            b'$' if bytes.get(ix + 1) == Some(&b'{') => {
                ix += 1;
                true
            }
            b'{' => template_depth > 0,
            b'}' if template_depth > 0 => {
                template_depth -= 1;
                if track && let Some(rest) = scans.known().template_braces.pop() {
                    let len = rest as usize - (bytes.len() - ix - 1);
                    scans.record(memo, rest as usize, 0, Some(len));
                }
                false
            }
            b'\n' | b'\r' if inline && is_blank_line_next(bytes, ix) => break None,
            _ => false,
        };
        if opens {
            if track {
                let rest = bytes.len() - ix;
                match scans.get(memo, rest, 0) {
                    Some(FAILED) => break None,
                    Some(len) => {
                        ix += len as usize;
                        continue;
                    }
                    None => scans.known().template_braces.push(rest as u32),
                }
            }
            template_depth += 1;
        }
        ix += 1;
    };
    if track {
        let known = scans.known();
        if end.is_none() {
            for &rest in &known.template_braces[base..] {
                known.outcomes.insert(key(memo, rest as usize, 0), FAILED);
            }
        }
        known.template_braces.truncate(base);
    }
    end
}

/// Where a block comment whose body starts at `from` ends, or `None` at a blank line in inline text.
fn comment_end(bytes: &[u8], from: usize, inline: bool, scans: &mut Scans) -> Option<usize> {
    let len = bytes.len();
    if let Some(known) = scans.0.as_ref().and_then(|known| known.comment)
        && known.inline == inline
        && (known.stop as usize..=known.from as usize).contains(&(len - from))
    {
        return known.end.map(|rest| len - rest as usize);
    }
    let mut ix = from;
    let end = loop {
        if ix + 1 >= len {
            break Some(ix);
        }
        if bytes[ix] == b'*' && bytes[ix + 1] == b'/' {
            break Some(ix + 2);
        }
        if inline && (bytes[ix] == b'\n' || bytes[ix] == b'\r') && is_blank_line_next(bytes, ix) {
            break None;
        }
        ix += 1;
    };
    if let Some(known) = scans.0.as_mut() {
        known.comment = Some(CommentScan {
            from: (len - from) as u32,
            stop: (len - ix) as u32,
            inline,
            end: end.map(|end| (len - end) as u32),
        });
    }
    end
}

fn scan_to_line_end(bytes: &[u8], start: usize) -> usize {
    let rest = &bytes[start..];
    let len = match memchr::memchr2(b'\n', b'\r', rest) {
        Some(i) if rest[i] == b'\r' && rest.get(i + 1) == Some(&b'\n') => i + 2,
        Some(i) => i + 1,
        None => rest.len(),
    };
    start + len
}

pub(crate) fn scan_mdx_jsx_tag_end(bytes: &[u8]) -> Option<usize> {
    scan_mdx_jsx_tag_end_inner(bytes, None, 0, &mut Scans::default())
}

pub(crate) fn scan_mdx_jsx_tag_end_in(
    bytes: &[u8],
    container_check: Option<ContainerLineCheck<'_>>,
    scans: &mut Scans,
) -> Option<usize> {
    scan_mdx_jsx_tag_end_inner(bytes, container_check, 0, scans)
}

#[expect(
    clippy::too_many_lines,
    reason = "one byte state machine whose states share the scan's locals"
)]
fn scan_mdx_jsx_tag_end_inner(
    bytes: &[u8],
    container_check: Option<ContainerLineCheck<'_>>,
    nesting_depth: u32,
    scans: &mut Scans,
) -> Option<usize> {
    if nesting_depth > MAX_MDX_NESTING {
        return None;
    }
    let mut ix = 1;

    let is_closing = ix < bytes.len() && bytes[ix] == b'/';
    if is_closing {
        ix = skip_tag_whitespace(bytes, ix + 1, &container_check)?;
    }

    if ix < bytes.len() && bytes[ix] == b'>' {
        return Some(ix + 1);
    }

    if ix >= bytes.len() || !is_jsx_name_start(bytes, ix) {
        return None;
    }
    ix += char_len_utf8(bytes[ix]);

    let mut saw_namespace = false;
    let mut saw_member = false;
    loop {
        while ix < bytes.len() && is_jsx_name_continue(bytes, ix) {
            ix += char_len_utf8(bytes[ix]);
        }
        let save = ix;
        ix = skip_tag_whitespace(bytes, ix, &container_check)?;
        if ix >= bytes.len() {
            ix = save;
            break;
        }
        match bytes[ix] {
            b':' => {
                if saw_namespace || saw_member {
                    ix = save;
                    break;
                }
                saw_namespace = true;
                ix += 1;
            }
            b'.' => {
                if saw_namespace {
                    ix = save;
                    break;
                }
                saw_member = true;
                ix += 1;
            }
            _ => {
                ix = save;
                break;
            }
        }
        ix = skip_tag_whitespace(bytes, ix, &container_check)?;
        if ix >= bytes.len() || !is_jsx_name_start(bytes, ix) {
            return None;
        }
        ix += char_len_utf8(bytes[ix]);
    }

    if ix < bytes.len() {
        match bytes[ix] {
            b'>' | b'/' | b'{' => {}
            _ if is_mdx_unicode_whitespace(bytes, ix) => {}
            _ => return None,
        }
    }

    loop {
        while ix < bytes.len() {
            match bytes[ix] {
                b' ' | b'\t' => ix += 1,
                b'\n' | b'\r' => {
                    let was_cr = bytes[ix] == b'\r';
                    ix += 1;
                    if was_cr && ix < bytes.len() && bytes[ix] == b'\n' {
                        ix += 1;
                    }
                    check_container_after_newline(bytes, &mut ix, &container_check)?;
                }
                _ if is_mdx_unicode_whitespace(bytes, ix) => {
                    ix += char_len_utf8(bytes[ix]);
                }
                _ => break,
            }
        }
        if ix >= bytes.len() {
            return None;
        }
        match bytes[ix] {
            b'>' => return Some(ix + 1),
            _ if is_closing => return None,
            b'/' => {
                let mut j = ix + 1;
                while j < bytes.len() {
                    match bytes[j] {
                        b' ' | b'\t' => j += 1,
                        b'\n' | b'\r' => {
                            let was_cr = bytes[j] == b'\r';
                            j += 1;
                            if was_cr && j < bytes.len() && bytes[j] == b'\n' {
                                j += 1;
                            }
                            check_container_after_newline(bytes, &mut j, &container_check)?;
                        }
                        _ if is_mdx_unicode_whitespace(bytes, j) => {
                            j += char_len_utf8(bytes[j]);
                        }
                        _ => break,
                    }
                }
                if j < bytes.len() && bytes[j] == b'>' {
                    return Some(j + 1);
                }
                return None;
            }
            b'{' => {
                if !looks_like_spread(&bytes[ix..]) {
                    return None;
                }
                let expr_len = scan_mdx_expression_end_inner(
                    &bytes[ix..],
                    false,
                    None,
                    false,
                    true,
                    nesting_depth + 1,
                    scans,
                )?;
                ix += expr_len;
            }
            _ if is_jsx_name_start(bytes, ix) => {
                ix += char_len_utf8(bytes[ix]);
                let mut attr_saw_namespace = false;
                while ix < bytes.len() {
                    if bytes[ix] == b':' {
                        if attr_saw_namespace {
                            return None;
                        }
                        attr_saw_namespace = true;
                        ix += 1;
                        if ix >= bytes.len() || !is_jsx_name_start(bytes, ix) {
                            return None;
                        }
                        ix += char_len_utf8(bytes[ix]);
                    } else if is_jsx_name_continue(bytes, ix) {
                        ix += char_len_utf8(bytes[ix]);
                    } else {
                        break;
                    }
                }
                let mut peek = ix;
                while peek < bytes.len() {
                    match bytes[peek] {
                        b' ' | b'\t' => peek += 1,
                        b'\n' | b'\r' => {
                            let was_cr = bytes[peek] == b'\r';
                            peek += 1;
                            if was_cr && peek < bytes.len() && bytes[peek] == b'\n' {
                                peek += 1;
                            }
                            check_container_after_newline(bytes, &mut peek, &container_check)?;
                        }
                        _ if is_mdx_unicode_whitespace(bytes, peek) => {
                            peek += char_len_utf8(bytes[peek]);
                        }
                        _ => break,
                    }
                }
                if peek < bytes.len() && bytes[peek] == b'=' {
                    ix = peek + 1;
                    while ix < bytes.len() {
                        match bytes[ix] {
                            b' ' | b'\t' => ix += 1,
                            b'\n' | b'\r' => {
                                let was_cr = bytes[ix] == b'\r';
                                ix += 1;
                                if was_cr && ix < bytes.len() && bytes[ix] == b'\n' {
                                    ix += 1;
                                }
                                check_container_after_newline(bytes, &mut ix, &container_check)?;
                            }
                            _ if is_mdx_unicode_whitespace(bytes, ix) => {
                                ix += char_len_utf8(bytes[ix]);
                            }
                            _ => break,
                        }
                    }
                    if ix >= bytes.len() {
                        return None;
                    }
                    match bytes[ix] {
                        quote @ (b'"' | b'\'') => {
                            ix = quoted_value_end(bytes, ix + 1, quote, &container_check)?;
                        }
                        b'{' => {
                            let expr_len = scan_mdx_expression_end_inner(
                                &bytes[ix..],
                                false,
                                None,
                                false,
                                true,
                                nesting_depth + 1,
                                scans,
                            )?;
                            ix += expr_len;
                        }
                        _ => return None,
                    }
                }
            }
            _ => return None,
        }
    }
}

#[inline(always)]
fn skip_tag_whitespace(
    bytes: &[u8],
    mut ix: usize,
    container_check: &Option<ContainerLineCheck<'_>>,
) -> Option<usize> {
    while ix < bytes.len() && is_mdx_unicode_whitespace(bytes, ix) {
        let b = bytes[ix];
        ix += char_len_utf8(b);
        if b == b'\n' || (b == b'\r' && bytes.get(ix) != Some(&b'\n')) {
            check_container_after_newline(bytes, &mut ix, container_check)?;
        }
    }
    Some(ix)
}

#[inline(always)]
fn quoted_value_end(
    bytes: &[u8],
    mut ix: usize,
    quote: u8,
    container_check: &Option<ContainerLineCheck<'_>>,
) -> Option<usize> {
    // Most tags sit outside containers, where one compare per byte is enough.
    if container_check.is_none() {
        while ix < bytes.len() && bytes[ix] != quote {
            ix += 1;
        }
    } else {
        while ix < bytes.len() && bytes[ix] != quote {
            let b = bytes[ix];
            ix += 1;
            if b == b'\n' || (b == b'\r' && bytes.get(ix) != Some(&b'\n')) {
                check_container_after_newline(bytes, &mut ix, container_check)?;
            }
        }
    }
    (ix < bytes.len()).then_some(ix + 1)
}

fn looks_like_spread(bytes: &[u8]) -> bool {
    debug_assert_eq!(bytes.first(), Some(&b'{'));
    let mut i = 1;
    while i < bytes.len() && matches!(bytes[i], b' ' | b'\t' | b'\n' | b'\r') {
        i += 1;
    }
    i + 2 < bytes.len() && &bytes[i..i + 3] == b"..."
}

fn scan_mdx_jsx_element_end(bytes: &[u8], nesting_depth: u32, scans: &mut Scans) -> Option<usize> {
    if nesting_depth > MAX_MDX_NESTING {
        return None;
    }
    if let Some(known) = scans.get(Scan::Element, bytes.len(), nesting_depth) {
        return ended(known);
    }
    let end = element_end(bytes, nesting_depth, scans);
    scans.record(Scan::Element, bytes.len(), nesting_depth, end);
    end
}

fn element_end(bytes: &[u8], nesting_depth: u32, scans: &mut Scans) -> Option<usize> {
    let tag_end = scan_mdx_jsx_tag_end_inner(bytes, None, nesting_depth, scans)?;
    let is_closing = bytes.len() > 1 && bytes[1] == b'/';
    let is_self_closing = tag_end >= 2 && bytes[tag_end - 2] == b'/';
    if is_closing || is_self_closing {
        return Some(tag_end);
    }
    if !scans.active() {
        let end = children_end(bytes, tag_end, nesting_depth, false, scans);
        if end.is_some() {
            return end;
        }
    }
    let base = scans.known().children_points.len();
    let end = children_end(bytes, tag_end, nesting_depth, true, scans);
    // Children scanned from any of these points on at this depth end where these did.
    let after = end.map_or(FAILED, |end| (bytes.len() - end) as u32);
    let known = scans.known();
    for &rest in &known.children_points[base..] {
        known
            .outcomes
            .insert(key(Scan::Children, rest as usize, nesting_depth), after);
    }
    known.children_points.truncate(base);
    end
}

fn children_end(
    bytes: &[u8],
    mut ix: usize,
    nesting_depth: u32,
    track: bool,
    scans: &mut Scans,
) -> Option<usize> {
    while ix < bytes.len() {
        if matches!(bytes[ix], b'{' | b'<') {
            let rest = bytes.len() - ix;
            if let Some(known) = scans.get(Scan::Children, rest, nesting_depth) {
                return ended(known).map(|after| bytes.len() - after);
            }
            if track {
                scans.known().children_points.push(rest as u32);
            }
        }
        match bytes[ix] {
            b'{' => {
                let len = scan_mdx_expression_end_inner(
                    &bytes[ix..],
                    false,
                    None,
                    false,
                    true,
                    nesting_depth,
                    scans,
                )?;
                ix += len;
            }
            b'<' if ix + 1 < bytes.len() && bytes[ix + 1] == b'/' => {
                let len = scan_mdx_jsx_tag_end_inner(&bytes[ix..], None, nesting_depth, scans)?;
                return Some(ix + len);
            }
            b'<' => {
                if let Some(len) = scan_mdx_jsx_element_end(&bytes[ix..], nesting_depth + 1, scans)
                {
                    ix += len;
                } else {
                    ix += 1;
                }
            }
            _ => ix = memchr::memchr2(b'{', b'<', &bytes[ix..])? + ix,
        }
    }
    None
}

pub(crate) fn scan_mdx_esm(bytes: &[u8]) -> Option<usize> {
    let is_import = bytes.starts_with(b"import ")
        || bytes.starts_with(b"import\t")
        || bytes.starts_with(b"import{");
    let is_export = bytes.starts_with(b"export ")
        || bytes.starts_with(b"export\t")
        || bytes.starts_with(b"export{")
        || bytes.starts_with(b"export*")
        || bytes.starts_with(b"export\n")
        || bytes.starts_with(b"export\r");

    if !is_import && !is_export {
        return None;
    }

    let len = bytes.len();
    let mut ix = 0;
    let mut template_depth: Option<usize> = None;
    let mut in_block_comment = false;
    let mut prev_was_value = false;

    while ix < len {
        if in_block_comment {
            if bytes[ix] == b'*' && ix + 1 < len && bytes[ix + 1] == b'/' {
                in_block_comment = false;
                ix += 2;
            } else {
                ix += 1;
            }
            continue;
        }
        if let Some(depth) = template_depth {
            match bytes[ix] {
                b'\\' => ix += 2,
                b'`' if depth == 0 => {
                    template_depth = None;
                    prev_was_value = true;
                    ix += 1;
                }
                b'$' if ix + 1 < len && bytes[ix + 1] == b'{' => {
                    template_depth = Some(depth + 1);
                    ix += 2;
                }
                b'{' if depth > 0 => {
                    template_depth = Some(depth + 1);
                    ix += 1;
                }
                b'}' if depth > 0 => {
                    template_depth = Some(depth - 1);
                    ix += 1;
                }
                _ => ix += 1,
            }
            continue;
        }
        match bytes[ix] {
            b'`' => {
                template_depth = Some(0);
                ix += 1;
            }
            b'\'' | b'"' => {
                ix = skip_string(bytes, ix);
                prev_was_value = true;
            }
            b'/' if ix + 1 < len && bytes[ix + 1] == b'/' => {
                ix = line_comment_end(bytes, ix + 2);
            }
            b'/' if ix + 1 < len && bytes[ix + 1] == b'*' => {
                in_block_comment = true;
                ix += 2;
            }
            b'/' if slash_is_regex_after(bytes, ix, prev_was_value) => {
                ix = scan_regex(bytes, ix);
                prev_was_value = true;
            }
            b'\n' | b'\r' => {
                if bytes[ix] == b'\r' && ix + 1 < len && bytes[ix + 1] == b'\n' {
                    ix += 1;
                }
                ix += 1;
                if ix >= len {
                    break;
                }
                let mut next = ix;
                while next < len && matches!(bytes[next], b' ' | b'\t') {
                    next += 1;
                }
                if next >= len || matches!(bytes[next], b'\n' | b'\r') {
                    break;
                }
            }
            b' ' | b'\t' => ix += 1,
            b')' | b']' | b'}' | b'a'..=b'z' | b'A'..=b'Z' | b'_' | b'$' | b'0'..=b'9' => {
                prev_was_value = true;
                ix += 1;
            }
            _ => {
                prev_was_value = false;
                ix += 1;
            }
        }
    }
    // An escape or string skip at the end of the source steps past it.
    Some(ix.min(len))
}

pub(crate) fn scan_mdx_jsx_block(
    bytes: &[u8],
    container_check: Option<ContainerLineCheck<'_>>,
    scans: &mut Scans,
) -> Option<usize> {
    if bytes.len() < 2 || bytes[0] != b'<' {
        return None;
    }

    let is_closing = bytes[1] == b'/';
    let name_start = if is_closing {
        skip_tag_whitespace(bytes, 2, &container_check)?
    } else {
        1
    };

    if name_start >= bytes.len() {
        return None;
    }

    let mut pos = if bytes[name_start] == b'>' {
        name_start + 1
    } else {
        if !is_jsx_name_start(bytes, name_start) {
            return None;
        }
        scan_mdx_jsx_tag_end_inner(bytes, container_check, 0, scans)?
    };

    let mut last_was_jsx = true;
    loop {
        while pos < bytes.len() && (bytes[pos] == b' ' || bytes[pos] == b'\t') {
            pos += 1;
        }
        if pos >= bytes.len() || bytes[pos] == b'\n' || bytes[pos] == b'\r' {
            break;
        }
        if bytes[pos] == b'<'
            && let Some(end) = scan_mdx_jsx_tag_end_inner(&bytes[pos..], container_check, 0, scans)
        {
            pos += end;
            last_was_jsx = true;
            continue;
        }
        if bytes[pos] == b'{'
            && let Some(len) =
                scan_mdx_expression_end_inner(&bytes[pos..], false, None, false, true, 0, scans)
        {
            if !last_was_jsx {
                return None;
            }
            pos += len;
            last_was_jsx = false;
            continue;
        }
        return None;
    }

    Some(scan_to_line_end(bytes, pos))
}

pub(crate) fn scan_mdx_expression_block(
    bytes: &[u8],
    containers: Option<Containers<'_>>,
    scans: &mut Scans,
) -> Option<usize> {
    let mut ix = scan_mdx_expression_end_inner(bytes, false, containers, false, true, 0, scans)?;
    let container_check = containers.map(|containers| containers.check);
    let mut last_was_jsx = false;

    loop {
        while ix < bytes.len() && (bytes[ix] == b' ' || bytes[ix] == b'\t') {
            ix += 1;
        }
        if ix >= bytes.len() || bytes[ix] == b'\n' || bytes[ix] == b'\r' {
            break;
        }
        if bytes[ix] == b'<' {
            if let Some(end) = scan_mdx_jsx_tag_end_inner(&bytes[ix..], container_check, 0, scans) {
                ix += end;
                last_was_jsx = true;
                continue;
            }
            if ix + 1 < bytes.len() && bytes[ix + 1] == b'>' {
                ix += 2;
                last_was_jsx = true;
                continue;
            }
            if ix + 2 < bytes.len() && bytes[ix + 1] == b'/' && bytes[ix + 2] == b'>' {
                ix += 3;
                last_was_jsx = true;
                continue;
            }
        }
        if bytes[ix] == b'{'
            && let Some(len) =
                scan_mdx_expression_end_inner(&bytes[ix..], true, None, false, true, 0, scans)
        {
            if !last_was_jsx {
                return None;
            }
            ix += len;
            last_was_jsx = false;
            continue;
        }
        return None;
    }

    Some(scan_to_line_end(bytes, ix))
}

pub(crate) fn scan_mdx_inline_expression(
    bytes: &[u8],
    scans: &mut Scans,
) -> Option<(usize, usize, usize)> {
    let total = scan_mdx_expression_end_inner(bytes, true, None, false, true, 0, scans)?;
    Some((1, total - 1, total))
}

pub(crate) fn scan_mdx_inline_expression_in_container(
    bytes: &[u8],
    containers: Containers<'_>,
    allow_lazy_body: bool,
    scans: &mut Scans,
) -> Option<(usize, usize, usize)> {
    let total = scan_mdx_expression_end_inner(
        bytes,
        true,
        Some(containers),
        true,
        allow_lazy_body,
        0,
        scans,
    )?;
    Some((1, total - 1, total))
}

pub(crate) fn scan_mdx_inline_jsx(bytes: &[u8], scans: &mut Scans) -> Option<usize> {
    scan_mdx_inline_jsx_inner(bytes, None, scans)
}

#[expect(
    clippy::too_many_lines,
    reason = "one byte state machine whose states share the scan's locals"
)]
fn scan_mdx_inline_jsx_inner(
    bytes: &[u8],
    container_check: Option<ContainerLineCheck<'_>>,
    scans: &mut Scans,
) -> Option<usize> {
    if bytes.len() < 2 || bytes[0] != b'<' {
        return None;
    }

    let is_closing = bytes[1] == b'/';
    let mut name_start = if is_closing { 2 } else { 1 };

    if is_closing {
        while name_start < bytes.len() && is_mdx_unicode_whitespace(bytes, name_start) {
            name_start += char_len_utf8(bytes[name_start]);
        }
    }

    if name_start >= bytes.len() {
        return None;
    }

    if bytes[name_start] == b'>' {
        return Some(name_start + 1);
    }

    if !is_jsx_name_start(bytes, name_start) {
        return None;
    }

    let mut ix = name_start + char_len_utf8(bytes[name_start]);
    let mut saw_namespace = false;
    let mut saw_member = false;
    loop {
        while ix < bytes.len() && is_jsx_name_continue(bytes, ix) {
            ix += char_len_utf8(bytes[ix]);
        }
        let save = ix;
        while ix < bytes.len() && is_mdx_unicode_whitespace(bytes, ix) {
            ix += char_len_utf8(bytes[ix]);
        }
        if ix >= bytes.len() {
            ix = save;
            break;
        }
        match bytes[ix] {
            b':' => {
                if saw_namespace || saw_member {
                    ix = save;
                    break;
                }
                saw_namespace = true;
                ix += 1;
            }
            b'.' => {
                if saw_namespace {
                    ix = save;
                    break;
                }
                saw_member = true;
                ix += 1;
            }
            _ => {
                ix = save;
                break;
            }
        }
        while ix < bytes.len() && is_mdx_unicode_whitespace(bytes, ix) {
            ix += char_len_utf8(bytes[ix]);
        }
        if ix >= bytes.len() || !is_jsx_name_start(bytes, ix) {
            return None;
        }
        ix += char_len_utf8(bytes[ix]);
    }

    if ix < bytes.len() {
        match bytes[ix] {
            b'>' | b'/' | b'{' => {}
            _ if is_mdx_unicode_whitespace(bytes, ix) => {}
            _ => return None,
        }
    }

    loop {
        while ix < bytes.len() {
            match bytes[ix] {
                b' ' | b'\t' => ix += 1,
                b'\n' | b'\r' => {
                    let was_cr = bytes[ix] == b'\r';
                    ix += 1;
                    if was_cr && ix < bytes.len() && bytes[ix] == b'\n' {
                        ix += 1;
                    }
                    check_container_after_newline(bytes, &mut ix, &container_check)?;
                }
                _ if is_mdx_unicode_whitespace(bytes, ix) => {
                    ix += char_len_utf8(bytes[ix]);
                }
                _ => break,
            }
        }
        if ix >= bytes.len() {
            return None;
        }
        match bytes[ix] {
            b'>' => return Some(ix + 1),
            _ if is_closing => return None,
            b'/' => {
                let mut j = ix + 1;
                while j < bytes.len() {
                    match bytes[j] {
                        b' ' | b'\t' => j += 1,
                        b'\n' | b'\r' => {
                            let was_cr = bytes[j] == b'\r';
                            j += 1;
                            if was_cr && j < bytes.len() && bytes[j] == b'\n' {
                                j += 1;
                            }
                            check_container_after_newline(bytes, &mut j, &container_check)?;
                        }
                        _ if is_mdx_unicode_whitespace(bytes, j) => {
                            j += char_len_utf8(bytes[j]);
                        }
                        _ => break,
                    }
                }
                if j < bytes.len() && bytes[j] == b'>' {
                    return Some(j + 1);
                }
                return None;
            }
            b'{' => {
                if !looks_like_spread(&bytes[ix..]) {
                    return None;
                }
                let expr_len = scan_mdx_expression_end_inner(
                    &bytes[ix..],
                    false,
                    None,
                    false,
                    true,
                    0,
                    scans,
                )?;
                ix += expr_len;
            }
            _ if is_jsx_name_start(bytes, ix) => {
                ix += char_len_utf8(bytes[ix]);
                let mut attr_saw_namespace = false;
                while ix < bytes.len() {
                    if bytes[ix] == b':' {
                        if attr_saw_namespace {
                            return None;
                        }
                        attr_saw_namespace = true;
                        ix += 1;
                        if ix >= bytes.len() || !is_jsx_name_start(bytes, ix) {
                            return None;
                        }
                        ix += char_len_utf8(bytes[ix]);
                    } else if is_jsx_name_continue(bytes, ix) {
                        ix += char_len_utf8(bytes[ix]);
                    } else {
                        break;
                    }
                }
                let mut peek = ix;
                while peek < bytes.len() {
                    match bytes[peek] {
                        b' ' | b'\t' => peek += 1,
                        b'\n' | b'\r' => {
                            let was_cr = bytes[peek] == b'\r';
                            peek += 1;
                            if was_cr && peek < bytes.len() && bytes[peek] == b'\n' {
                                peek += 1;
                            }
                            check_container_after_newline(bytes, &mut peek, &container_check)?;
                        }
                        _ if is_mdx_unicode_whitespace(bytes, peek) => {
                            peek += char_len_utf8(bytes[peek]);
                        }
                        _ => break,
                    }
                }
                if peek < bytes.len() && bytes[peek] == b'=' {
                    ix = peek + 1;
                    while ix < bytes.len() {
                        match bytes[ix] {
                            b' ' | b'\t' => ix += 1,
                            b'\n' | b'\r' => {
                                let was_cr = bytes[ix] == b'\r';
                                ix += 1;
                                if was_cr && ix < bytes.len() && bytes[ix] == b'\n' {
                                    ix += 1;
                                }
                                check_container_after_newline(bytes, &mut ix, &container_check)?;
                            }
                            _ if is_mdx_unicode_whitespace(bytes, ix) => {
                                ix += char_len_utf8(bytes[ix]);
                            }
                            _ => break,
                        }
                    }
                    if ix >= bytes.len() {
                        return None;
                    }
                    match bytes[ix] {
                        b'"' => {
                            ix += 1;
                            while ix < bytes.len() && bytes[ix] != b'"' {
                                ix += 1;
                            }
                            if ix >= bytes.len() {
                                return None;
                            }
                            ix += 1;
                        }
                        b'\'' => {
                            ix += 1;
                            while ix < bytes.len() && bytes[ix] != b'\'' {
                                ix += 1;
                            }
                            if ix >= bytes.len() {
                                return None;
                            }
                            ix += 1;
                        }
                        b'{' => {
                            let expr_len = scan_mdx_expression_end_inner(
                                &bytes[ix..],
                                false,
                                None,
                                false,
                                true,
                                0,
                                scans,
                            )?;
                            ix += expr_len;
                        }
                        _ => return None,
                    }
                }
            }
            _ => return None,
        }
    }
}

pub(crate) fn column_at(bytes: &[u8], pos: usize) -> usize {
    let line_start = memchr::memrchr2(b'\n', b'\r', &bytes[..pos]).map_or(0, |nl| nl + 1);
    column_after(bytes, line_start, 1, pos)
}

/// The column at `pos`, counting on from column `col` at `from` on the same line.
fn column_after(bytes: &[u8], from: usize, mut col: usize, pos: usize) -> usize {
    const TAB_WIDTH: usize = 4;
    for &b in &bytes[from..pos] {
        if b == b'\t' {
            col += TAB_WIDTH - ((col - 1) % TAB_WIDTH);
        } else {
            col += 1;
        }
    }
    col
}

/// The last column found, which a later position on its line counts on from instead of from the line start.
#[derive(Default)]
pub(crate) struct Columns {
    pos: usize,
    col: usize,
}

impl Columns {
    pub(crate) fn column_at(&mut self, bytes: &[u8], pos: usize) -> usize {
        let col = if self.col > 0
            && self.pos <= pos
            && memchr::memchr2(b'\n', b'\r', &bytes[self.pos..pos]).is_none()
        {
            column_after(bytes, self.pos, self.col, pos)
        } else {
            column_at(bytes, pos)
        };
        *self = Columns { pos, col };
        col
    }
}
