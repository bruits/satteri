use std::borrow::Cow;

use oxc_allocator::Allocator;

use super::js::validate_expression_body;
use super::scan::{
    char_len_utf8, is_jsx_name_continue, is_jsx_name_start, is_mdx_unicode_whitespace,
    scan_mdx_expression_end,
};
use crate::inline::scan::scan_entity;

pub(crate) struct JsxTag<'a> {
    pub(crate) name: Cow<'a, str>,
    pub(crate) attrs: Vec<JsxAttr<'a>>,
    pub(crate) closing: bool,
    pub(crate) self_closing: bool,
}

pub(crate) enum JsxAttr<'a> {
    Boolean(&'a str),
    Literal(&'a str, Cow<'a, str>),
    /// The range is the raw value's byte range within the tag, so errors resolve to the source.
    Expression(&'a str, Cow<'a, str>, usize, usize),
    /// The range covers the value, leading `...` included.
    Spread(&'a str, usize, usize),
}

pub(crate) fn dedent_expression_continuation(
    s: &str,
    container_content_col: usize,
) -> Cow<'_, str> {
    if !s.contains('\n') && !s.contains('\r') {
        return Cow::Borrowed(s);
    }
    const INDENT: usize = 2;
    const TAB_SIZE: usize = 4;
    let base_col = if container_content_col == 0 {
        1
    } else {
        container_content_col
    };
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < bytes.len() && bytes[i] != b'\n' && bytes[i] != b'\r' {
        i += 1;
    }
    out.push_str(&s[..i]);
    while i < bytes.len() {
        let line_end_start = i;
        if bytes[i] == b'\r' {
            i += 1;
            if i < bytes.len() && bytes[i] == b'\n' {
                i += 1;
            }
        } else if bytes[i] == b'\n' {
            i += 1;
        } else {
            break;
        }
        out.push_str(&s[line_end_start..i]);
        let mut stripped = 0usize;
        let mut column = base_col - 1;
        while i < bytes.len() && stripped < INDENT {
            let b = bytes[i];
            if b == b' ' {
                stripped += 1;
                column += 1;
                i += 1;
            } else if b == b'\t' {
                let next_col = (column / TAB_SIZE + 1) * TAB_SIZE;
                let tab_width = next_col - column;
                let to_strip = (INDENT - stripped).min(tab_width);
                stripped += to_strip;
                for _ in 0..(tab_width - to_strip) {
                    out.push(PHANTOM_SPACE);
                }
                column = next_col;
                i += 1;
            } else {
                break;
            }
        }
        let rest_start = i;
        while i < bytes.len() && bytes[i] != b'\n' && bytes[i] != b'\r' {
            i += 1;
        }
        out.push_str(&s[rest_start..i]);
    }
    Cow::Owned(out)
}

/// A dedent column with no source byte behind it, kept distinct from a space so template literals stay exact.
pub(crate) const PHANTOM_SPACE: char = '\u{F002}';

fn strip_expression_indent(
    s: &str,
    container_content_col: usize,
    extra_strip_cols: usize,
) -> String {
    const INDENT_SIZE: usize = 2;
    const TAB_WIDTH: usize = 4;
    let base_col = if container_content_col == 0 {
        1
    } else {
        container_content_col
    };
    let strip_cols = INDENT_SIZE + extra_strip_cols;
    let mut result = String::with_capacity(s.len());
    let mut at_line_start = false;
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i];
        if c == b'\n' {
            result.push('\n');
            i += 1;
            at_line_start = true;
            continue;
        }
        if c == b'\r' {
            result.push('\r');
            i += 1;
            if i < bytes.len() && bytes[i] == b'\n' {
                result.push('\n');
                i += 1;
            }
            at_line_start = true;
            continue;
        }
        if !at_line_start {
            let ch_len = char_len_utf8(c);
            result.push_str(&s[i..i + ch_len]);
            i += ch_len;
            continue;
        }
        let mut cols_consumed = 0usize;
        let mut col = base_col;
        while i < bytes.len() && cols_consumed < strip_cols {
            match bytes[i] {
                b' ' => {
                    cols_consumed += 1;
                    col += 1;
                    i += 1;
                }
                b'\t' => {
                    let tab_cols = TAB_WIDTH - ((col - 1) % TAB_WIDTH);
                    let want = strip_cols - cols_consumed;
                    if want >= tab_cols {
                        cols_consumed += tab_cols;
                        col += tab_cols;
                        i += 1;
                    } else {
                        let keep_cols = tab_cols - want;
                        for _ in 0..keep_cols {
                            result.push(PHANTOM_SPACE);
                        }
                        i += 1;
                        break;
                    }
                }
                _ => break,
            }
        }
        at_line_start = false;
    }
    result
}

fn strip_attr_continuation_indent(s: &str) -> Cow<'_, str> {
    if !s.contains('\n') && !s.contains('\r') {
        return Cow::Borrowed(s);
    }
    let mut result = String::with_capacity(s.len());
    let mut at_line_start = false;
    for c in s.chars() {
        if c == '\n' || c == '\r' {
            result.push(c);
            at_line_start = true;
        } else if at_line_start && (c == ' ' || c == '\t') {
            continue;
        } else {
            at_line_start = false;
            result.push(c);
        }
    }
    Cow::Owned(result)
}

pub(crate) fn parse_jsx_tag<'a>(
    raw: &'a str,
    container_content_col: usize,
    extra_strip_cols: usize,
) -> JsxTag<'a> {
    let s = raw.trim();
    if let Some(rest) = s.strip_prefix("</") {
        return JsxTag {
            name: extract_tag_name(rest.trim_start()),
            attrs: Vec::new(),
            closing: true,
            self_closing: false,
        };
    }
    let bytes = s.as_bytes();
    let self_closing = bytes.last() == Some(&b'>') && {
        let mut j = bytes.len() - 1;
        while j > 0 && matches!(bytes[j - 1], b' ' | b'\t' | b'\n' | b'\r') {
            j -= 1;
        }
        j > 0 && bytes[j - 1] == b'/'
    };
    JsxTag {
        name: extract_tag_name(&s[1..]),
        attrs: parse_jsx_attrs(s, container_content_col, extra_strip_cols),
        closing: false,
        self_closing,
    }
}

fn extract_tag_name(s: &str) -> Cow<'_, str> {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() && is_jsx_name_continue(bytes, i) {
        i += char_len_utf8(bytes[i]);
    }
    let primary_end = i;

    let mut j = primary_end;
    let mut saw_namespace = false;
    let mut owned: Option<String> = None;
    loop {
        let save = j;
        while j < bytes.len() && is_mdx_unicode_whitespace(bytes, j) {
            j += char_len_utf8(bytes[j]);
        }
        if j >= bytes.len() {
            return Cow::Borrowed(&s[..primary_end]);
        }
        let sep = bytes[j];
        let is_member = sep == b'.';
        let is_namespace = sep == b':';
        if !is_member && !is_namespace {
            return owned.map_or_else(|| Cow::Borrowed(&s[..primary_end]), Cow::Owned);
        }
        if is_namespace && saw_namespace {
            return owned.map_or_else(|| Cow::Borrowed(&s[..primary_end]), Cow::Owned);
        }
        if is_namespace {
            saw_namespace = true;
        }
        j += 1;
        let after_sep = j;
        while j < bytes.len() && is_mdx_unicode_whitespace(bytes, j) {
            j += char_len_utf8(bytes[j]);
        }
        if j >= bytes.len() || !is_jsx_name_start(bytes, j) {
            let _ = save;
            return owned.map_or_else(|| Cow::Borrowed(&s[..primary_end]), Cow::Owned);
        }
        let name_chunk_start = j;
        j += char_len_utf8(bytes[j]);
        while j < bytes.len() && is_jsx_name_continue(bytes, j) {
            j += char_len_utf8(bytes[j]);
        }
        let acc = owned.get_or_insert_with(|| s[..primary_end].into());
        acc.push(sep as char);
        let _ = after_sep;
        acc.push_str(&s[name_chunk_start..j]);
    }
}

fn extract_opening_tag(text: &str) -> &str {
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    while i < len {
        match bytes[i] {
            b'\'' | b'"' => {
                let quote = bytes[i];
                i += 1;
                while i < len && bytes[i] != quote {
                    i += 1;
                }
                if i < len {
                    i += 1;
                }
            }
            b'{' => {
                i += scan_mdx_expression_end(&bytes[i..], false).unwrap_or(1);
            }
            b'>' => return &text[..=i],
            _ => i += 1,
        }
    }
    text
}

fn parse_jsx_attrs<'a>(
    text: &'a str,
    container_content_col: usize,
    extra_strip_cols: usize,
) -> Vec<JsxAttr<'a>> {
    let tag = extract_opening_tag(text);
    let bytes = tag.as_bytes();
    let len = bytes.len();

    let mut attrs = Vec::new();
    let mut i = 1;

    if i < len && bytes[i] == b'/' {
        i += 1;
    }

    while i < len && bytes[i].is_ascii_whitespace() {
        i += 1;
    }

    let mut saw_namespace = false;
    loop {
        while i < len && is_jsx_name_continue(bytes, i) {
            i += char_len_utf8(bytes[i]);
        }
        let save = i;
        while i < len && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= len {
            i = save;
            break;
        }
        match bytes[i] {
            b':' if !saw_namespace => {
                saw_namespace = true;
                i += 1;
            }
            b'.' if !saw_namespace => {
                i += 1;
            }
            _ => {
                i = save;
                break;
            }
        }
        while i < len && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= len || !is_jsx_name_start(bytes, i) {
            break;
        }
        i += char_len_utf8(bytes[i]);
    }

    loop {
        while i < len && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= len {
            break;
        }
        if bytes[i] == b'>' || (bytes[i] == b'/' && i + 1 < len && bytes[i + 1] == b'>') {
            break;
        }

        if bytes[i] == b'{' {
            let end = i + scan_mdx_expression_end(&bytes[i..], false).unwrap_or(len - i);
            let start = i + 1;
            let raw_value = &tag[start..end.saturating_sub(1)];
            let lead_ws = raw_value.len() - raw_value.trim_start().len();
            let value = raw_value.trim();
            let val_start = start + lead_ws;
            i = end;
            attrs.push(JsxAttr::Spread(value, val_start, val_start + value.len()));
            continue;
        }

        let name_start = i;
        while i < len {
            if bytes[i] == b':' {
                i += 1;
            } else if is_jsx_name_continue(bytes, i) {
                i += char_len_utf8(bytes[i]);
            } else {
                break;
            }
        }
        if i == name_start {
            i += 1;
            continue;
        }
        let name = &tag[name_start..i];

        while i < len && bytes[i].is_ascii_whitespace() {
            i += 1;
        }

        if i < len && bytes[i] == b'=' {
            i += 1;
            while i < len && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i >= len {
                attrs.push(JsxAttr::Boolean(name));
                continue;
            }
            if bytes[i] == b'"' || bytes[i] == b'\'' {
                let q = bytes[i];
                i += 1;
                let val_start = i;
                while i < len && bytes[i] != q {
                    i += 1;
                }
                let raw_value = &tag[val_start..i];
                if i < len {
                    i += 1;
                }
                let value = strip_attr_continuation_indent(raw_value);
                let decoded = match value {
                    Cow::Borrowed(v) => decode_entities(v),
                    Cow::Owned(v) => Cow::Owned(decode_entities(&v).into_owned()),
                };
                attrs.push(JsxAttr::Literal(name, decoded));
            } else if bytes[i] == b'{' {
                let end = i + scan_mdx_expression_end(&bytes[i..], false).unwrap_or(len - i);
                let val_start = i + 1;
                let val_end = end.saturating_sub(1);
                i = end;
                let value = &tag[val_start..val_end];
                let normalized = if value.contains('\n') || value.contains('\r') {
                    Cow::Owned(strip_expression_indent(
                        value,
                        container_content_col,
                        extra_strip_cols,
                    ))
                } else {
                    Cow::Borrowed(value)
                };
                attrs.push(JsxAttr::Expression(name, normalized, val_start, val_end));
            } else {
                attrs.push(JsxAttr::Boolean(name));
            }
        } else {
            attrs.push(JsxAttr::Boolean(name));
        }
    }

    attrs
}

pub(crate) fn validate_jsx_expressions(
    tag: &str,
    attrs: &[JsxAttr<'_>],
    resolve: impl Fn(usize) -> usize,
    allocator: &mut Allocator,
    mdx_errors: &mut Vec<(usize, String)>,
) {
    for attr in attrs {
        let (body, body_offset) = match attr {
            JsxAttr::Expression(_, _, start, end) => (&tag[*start..*end], *start),
            JsxAttr::Spread(_, start, end) => match tag[*start..*end].strip_prefix("...") {
                Some(operand) => (operand, *end - operand.len()),
                None => continue,
            },
            _ => continue,
        };
        if let Some((err_offset, detail)) = validate_expression_body(body, allocator) {
            mdx_errors.push((
                resolve(body_offset + err_offset),
                format!("Could not parse expression with oxc: {detail}"),
            ));
        }
    }
}

fn decode_entities(s: &str) -> Cow<'_, str> {
    let bytes = s.as_bytes();
    let Some(first) = memchr::memchr(b'&', bytes) else {
        return Cow::Borrowed(s);
    };
    let mut out = String::with_capacity(s.len());
    let mut copied = 0;
    let mut at = first;
    loop {
        match scan_entity(&bytes[at..]) {
            Some((len, value)) => {
                out.push_str(&s[copied..at]);
                value.push_to(&mut out);
                copied = at + len;
                at = copied;
            }
            None => at += 1,
        }
        match memchr::memchr(b'&', &bytes[at.min(bytes.len())..]) {
            Some(i) => at += i,
            None => break,
        }
    }
    if copied == 0 {
        return Cow::Borrowed(s);
    }
    out.push_str(&s[copied..]);
    Cow::Owned(out)
}
