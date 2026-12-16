use std::borrow::Cow;

use super::entities::get_entity;
pub(crate) use super::punct::{is_ascii_punctuation, is_punctuation};

pub(crate) const LINK_MAX_NESTED_PARENS: usize = 32;

/// memchr's dispatch costs more than a short scalar scan, and inline inputs are mostly short.
#[inline]
pub(crate) fn find1(bytes: &[u8], a: u8) -> Option<usize> {
    if bytes.len() < 32 {
        bytes.iter().position(|&b| b == a)
    } else {
        memchr::memchr(a, bytes)
    }
}

#[inline]
pub(crate) fn find2(bytes: &[u8], a: u8, b: u8) -> Option<usize> {
    if bytes.len() < 32 {
        bytes.iter().position(|&c| c == a || c == b)
    } else {
        memchr::memchr2(a, b, bytes)
    }
}

pub(crate) fn is_space_or_tab(c: u8) -> bool {
    c == b' ' || c == b'\t'
}

pub(crate) fn is_space_tab_or_eol(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\r' | b'\n')
}

pub(crate) fn scan_while(data: &[u8], f: impl Fn(u8) -> bool) -> usize {
    data.iter().take_while(|&&c| f(c)).count()
}

#[expect(
    clippy::match_same_arms,
    reason = "`\\n`, the common line ending, is tested first"
)]
pub(crate) fn scan_eol(bytes: &[u8]) -> Option<usize> {
    match *bytes {
        [] => Some(0),
        [b'\n', ..] => Some(1),
        [b'\r', b'\n', ..] => Some(2),
        [b'\r', ..] => Some(1),
        _ => None,
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Decoded {
    Named(&'static str),
    Char(char),
}

impl Decoded {
    pub(crate) fn push_to(self, out: &mut String) {
        match self {
            Decoded::Named(s) => out.push_str(s),
            Decoded::Char(c) => out.push(c),
        }
    }
}

fn char_from_codepoint(code: u64) -> char {
    let invalid = code == 0
        || code < 9
        || code == 11
        || (14..=31).contains(&code)
        || (127..=159).contains(&code)
        || (0xD800..=0xDFFF).contains(&code)
        || (0xFDD0..=0xFDEF).contains(&code)
        || (code & 0xFFFF) == 0xFFFE
        || (code & 0xFFFF) == 0xFFFF
        || code > 0x10_FFFF;
    if invalid {
        return '\u{FFFD}';
    }
    char::from_u32(code as u32).unwrap_or('\u{FFFD}')
}

pub(crate) fn scan_entity(bytes: &[u8]) -> Option<(usize, Decoded)> {
    let mut end = 1;
    if bytes.get(end) == Some(&b'#') {
        end += 1;
        let hex = bytes.get(end).is_some_and(|b| b | 0x20 == b'x');
        if hex {
            end += 1;
        }
        let digits_start = end;
        let limit = if hex { 6 } else { 7 };
        let mut code: u64 = 0;
        while end < bytes.len() && end - digits_start < limit {
            let b = bytes[end];
            let digit = if b.is_ascii_digit() {
                b - b'0'
            } else if hex && (b | 0x20).is_ascii_lowercase() && (b | 0x20) <= b'f' {
                (b | 0x20) - b'a' + 10
            } else {
                break;
            };
            code = code * if hex { 16 } else { 10 } + u64::from(digit);
            end += 1;
        }
        if end == digits_start || bytes.get(end) != Some(&b';') {
            return None;
        }
        return Some((end + 1, Decoded::Char(char_from_codepoint(code))));
    }
    end += scan_while(&bytes[end..], |c| c.is_ascii_alphanumeric());
    if bytes.get(end) == Some(&b';')
        && let Some(value) = get_entity(&bytes[1..end])
    {
        return Some((end + 1, Decoded::Named(value)));
    }
    None
}

pub(crate) fn decode_entities(s: &str) -> Cow<'_, str> {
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

pub(crate) fn unescape(input: &str) -> Cow<'_, str> {
    let bytes = input.as_bytes();
    let Some(first) = find2(bytes, b'\\', b'&') else {
        return Cow::Borrowed(input);
    };
    let mut result = String::new();
    let mut mark = 0;
    let mut i = first;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' if bytes.get(i + 1).is_some_and(|&c| is_ascii_punctuation(c)) => {
                result.push_str(&input[mark..i]);
                mark = i + 1;
                i += 2;
            }
            b'&' => match scan_entity(&bytes[i..]) {
                Some((n, value)) => {
                    result.push_str(&input[mark..i]);
                    value.push_to(&mut result);
                    i += n;
                    mark = i;
                }
                None => i += 1,
            },
            _ => i += 1,
        }
        match find2(&bytes[i.min(bytes.len())..], b'\\', b'&') {
            Some(rel) => i += rel,
            None => break,
        }
    }
    if mark == 0 && result.is_empty() {
        return Cow::Borrowed(input);
    }
    result.push_str(&input[mark..]);
    Cow::Owned(result)
}

pub(crate) fn unescape_backslashes(s: &str) -> Cow<'_, str> {
    let bytes = s.as_bytes();
    if !bytes.contains(&b'\\') {
        return Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len());
    let mut last = 0;
    let mut i = 0;
    let mut changed = false;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() && is_ascii_punctuation(bytes[i + 1]) {
            out.push_str(&s[last..i]);
            out.push(bytes[i + 1] as char);
            i += 2;
            last = i;
            changed = true;
        } else {
            i += 1;
        }
    }
    if !changed {
        return Cow::Borrowed(s);
    }
    out.push_str(&s[last..]);
    Cow::Owned(out)
}

/// Case-folds like remark's `toLowerCase().toUpperCase().toLowerCase()`, so `ẞ` matches `SS`.
pub(crate) fn normalize_identifier(s: &str) -> Cow<'_, str> {
    if s.is_ascii() {
        let bytes = s.as_bytes();
        let mut needs_work = false;
        let mut last_was_space = true;
        for &b in bytes {
            if matches!(b, b'\t' | b'\n' | b'\r') || b.is_ascii_uppercase() {
                needs_work = true;
                break;
            }
            if b == b' ' {
                if last_was_space {
                    needs_work = true;
                    break;
                }
                last_was_space = true;
            } else {
                last_was_space = false;
            }
        }
        if !needs_work && last_was_space && !bytes.is_empty() {
            needs_work = true;
        }
        if !needs_work {
            return Cow::Borrowed(s);
        }
        let mut out = String::with_capacity(s.len());
        let mut last_was_ws = false;
        for &b in bytes {
            if matches!(b, b' ' | b'\t' | b'\n' | b'\r') {
                if !last_was_ws && !out.is_empty() {
                    out.push(' ');
                    last_was_ws = true;
                }
            } else {
                out.push(b.to_ascii_lowercase() as char);
                last_was_ws = false;
            }
        }
        if out.ends_with(' ') {
            out.pop();
        }
        return Cow::Owned(out);
    }
    let mut collapsed = String::with_capacity(s.len());
    let mut last_was_ws = false;
    for ch in s.chars() {
        if matches!(ch, ' ' | '\t' | '\n' | '\r') {
            if !last_was_ws {
                collapsed.push(' ');
                last_was_ws = true;
            }
        } else {
            collapsed.push(ch);
            last_was_ws = false;
        }
    }
    Cow::Owned(
        collapsed
            .trim()
            .to_lowercase()
            .to_uppercase()
            .to_lowercase(),
    )
}

pub(crate) fn scan_link_label_rest(text: &str, allow_eol: bool) -> Option<(usize, Cow<'_, str>)> {
    const WS: &[char] = &[' ', '\r', '\n', '\t'];
    let bytes = text.as_bytes();
    let mut ix = 0;
    let mut only_white_space = true;
    let mut codepoints = 0;
    let mut label = String::new();
    let mut mark = 0;
    loop {
        if codepoints >= 1000 {
            return None;
        }
        match *bytes.get(ix)? {
            b'[' => return None,
            b']' => break,
            b'\\' if is_ascii_punctuation(*bytes.get(ix + 1)?) => {
                ix += 2;
                codepoints += 2;
                only_white_space = false;
            }
            b if is_space_tab_or_eol(b) => {
                let mut whitespaces = 0;
                let mut linebreaks = 0;
                let whitespace_start = ix;
                while ix < bytes.len() && is_space_tab_or_eol(bytes[ix]) {
                    if let Some(eol_bytes) = scan_eol(&bytes[ix..]) {
                        linebreaks += 1;
                        if linebreaks > 1 || !allow_eol {
                            return None;
                        }
                        ix += eol_bytes;
                        whitespaces += 2;
                    } else {
                        whitespaces += if bytes[ix] == b' ' { 1 } else { 2 };
                        ix += 1;
                    }
                }
                if whitespaces > 1 {
                    label.push_str(&text[mark..whitespace_start]);
                    label.push(' ');
                    mark = ix;
                    codepoints += ix - whitespace_start;
                } else {
                    codepoints += 1;
                }
            }
            b => {
                only_white_space = false;
                ix += 1;
                if b & 0x80 != 0 {
                    codepoints += 1;
                } else {
                    while ix < bytes.len()
                        && bytes[ix] < 0x80
                        && !matches!(
                            bytes[ix],
                            b'[' | b']' | b'\\' | b' ' | b'\t' | b'\r' | b'\n'
                        )
                    {
                        ix += 1;
                    }
                }
            }
        }
    }
    if only_white_space {
        return None;
    }
    let cow = if mark == 0 {
        Cow::Borrowed(text[..ix].trim_matches(WS))
    } else {
        label.push_str(&text[mark..ix]);
        let trimmed = label.trim_matches(WS);
        if trimmed.len() == label.len() {
            Cow::Owned(label)
        } else {
            Cow::Owned(trimmed.to_string())
        }
    };
    Some((ix + 1, cow))
}

pub(crate) fn scan_link_dest(data: &str, start: usize, max_nest: usize) -> Option<(usize, &str)> {
    let bytes = &data.as_bytes()[start..];
    if bytes.first() == Some(&b'<') {
        let mut i = 1;
        while i < bytes.len() {
            match bytes[i] {
                b'\n' | b'\r' | b'<' => return None,
                b'>' => return Some((i + 1, &data[start + 1..start + i])),
                b'\\' if i + 1 < bytes.len() && is_ascii_punctuation(bytes[i + 1]) => {
                    i += 1;
                }
                _ => {}
            }
            i += 1;
        }
        return None;
    }
    let mut nest = 0;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            0x0..=0x20 => break,
            b'(' => {
                if nest > max_nest {
                    return None;
                }
                nest += 1;
            }
            b')' => {
                if nest == 0 {
                    break;
                }
                nest -= 1;
            }
            b'\\' if i + 1 < bytes.len() && is_ascii_punctuation(bytes[i + 1]) => {
                i += 1;
            }
            _ => {}
        }
        i += 1;
    }
    if nest != 0 {
        return None;
    }
    Some((i, &data[start..start + i]))
}

fn scan_uri(bytes: &[u8], start: usize) -> Option<usize> {
    let b = &bytes[start..];
    if b.is_empty() || !b[0].is_ascii_alphabetic() {
        return None;
    }
    let mut i = 1;
    while i < b.len() {
        let c = b[i];
        i += 1;
        match c {
            c if c.is_ascii_alphanumeric() => {}
            b'.' | b'-' | b'+' => {}
            b':' => break,
            _ => return None,
        }
    }
    if !(3..=33).contains(&i) {
        return None;
    }
    while i < b.len() {
        match b[i] {
            b'>' => return Some(start + i),
            b'\0'..=b' ' | b'<' => return None,
            _ => {}
        }
        i += 1;
    }
    None
}

fn scan_email(bytes: &[u8], start: usize) -> Option<usize> {
    let b = &bytes[start..];
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        i += 1;
        match c {
            c if c.is_ascii_alphanumeric() => {}
            b'.' | b'#' | b'$' | b'%' | b'&' | b'\'' | b'*' | b'+' | b'/' | b'=' | b'?' | b'^'
            | b'_' | b'`' | b'{' | b'|' | b'}' | b'~' | b'-' => {}
            b'@' if i > 1 => break,
            _ => return None,
        }
    }
    loop {
        let label_start = i;
        let mut fresh = true;
        while i < b.len() {
            match b[i] {
                c if c.is_ascii_alphanumeric() => {}
                b'-' if fresh => return None,
                b'-' => {}
                _ => break,
            }
            fresh = false;
            i += 1;
        }
        if i == label_start || i - label_start > 63 || b[i - 1] == b'-' {
            return None;
        }
        if b.get(i) != Some(&b'.') {
            break;
        }
        i += 1;
    }
    if b.get(i) != Some(&b'>') {
        return None;
    }
    Some(start + i)
}

pub(crate) fn scan_autolink(bytes: &[u8], start: usize) -> Option<(usize, bool)> {
    scan_uri(bytes, start)
        .map(|end| (end, false))
        .or_else(|| scan_email(bytes, start).map(|end| (end, true)))
}

/// How far unterminated constructs were scanned, so retries in one leaf stay linear.
#[derive(Default, Clone, Copy)]
pub(crate) struct HtmlGuard {
    comment: usize,
    processing: usize,
    declaration: usize,
    cdata: usize,
}

fn scan_attribute_name(data: &[u8]) -> Option<usize> {
    let (&c, tail) = data.split_first()?;
    if c.is_ascii_alphabetic() || c == b'_' || c == b':' {
        Some(
            1 + scan_while(tail, |c| {
                c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b':' | b'-')
            }),
        )
    } else {
        None
    }
}

fn scan_ws_eol(data: &[u8], mut i: usize) -> usize {
    while i < data.len() && is_space_tab_or_eol(data[i]) {
        i += 1;
    }
    i
}

fn is_unquoted_attr_char(c: u8) -> bool {
    !matches!(
        c,
        b'\'' | b'"' | b' ' | b'\t' | b'=' | b'>' | b'<' | b'`' | b'/' | b'\n' | b'\r'
    )
}

fn scan_attribute_value(data: &[u8], mut i: usize) -> Option<usize> {
    match *data.get(i)? {
        q @ (b'"' | b'\'') => {
            i += 1;
            let close = memchr::memchr(q, &data[i..])?;
            Some(i + close + 1)
        }
        b' ' | b'=' | b'>' | b'<' | b'`' | b'\n' | b'\r' => None,
        _ => {
            i += scan_while(&data[i..], is_unquoted_attr_char);
            while data.get(i) == Some(&b'=') {
                match data.get(i + 1).copied() {
                    Some(q @ (b'"' | b'\'')) => {
                        i += 2;
                        match memchr::memchr(q, &data[i..]) {
                            Some(close) => i += close + 1,
                            None => i = data.len(),
                        }
                    }
                    Some(c) if !matches!(c, b' ' | b'=' | b'>' | b'<' | b'`' | b'\n' | b'\r') => {
                        i += 1;
                        i += scan_while(&data[i..], is_unquoted_attr_char);
                    }
                    _ => break,
                }
            }
            Some(i)
        }
    }
}

fn scan_attribute(data: &[u8], mut ix: usize) -> Option<usize> {
    ix += scan_attribute_name(&data[ix..])?;
    let after_name = ix;
    ix = scan_ws_eol(data, ix);
    if data.get(ix) == Some(&b'=') {
        ix = scan_ws_eol(data, ix + 1);
        scan_attribute_value(data, ix)
    } else {
        Some(after_name)
    }
}

fn scan_html_tag(data: &[u8]) -> Option<usize> {
    let close = usize::from(data.get(1) == Some(&b'/'));
    let l = scan_while(&data[1 + close..], |c| c.is_ascii_alphabetic());
    if l == 0 {
        return None;
    }
    let mut i = 1 + close + l;
    i += scan_while(&data[i..], |c| c == b'-' || c.is_ascii_alphanumeric());
    if close == 0 {
        loop {
            let old_i = i;
            loop {
                i += scan_while(&data[i..], is_space_or_tab);
                match scan_eol(&data[i..]) {
                    Some(0) => return None,
                    Some(n) => i += n,
                    None => break,
                }
            }
            if let Some(b'/' | b'>') = data.get(i) {
                break;
            }
            if old_i == i {
                return None;
            }
            i = scan_attribute(data, i)?;
        }
    }
    i += scan_while(&data[i..], is_space_or_tab);
    if close == 0 && data.get(i) == Some(&b'/') {
        i += 1;
    }
    if data.get(i) != Some(&b'>') {
        return None;
    }
    Some(i + 1)
}

pub(crate) fn scan_inline_html(bytes: &[u8], ix: usize, guard: &mut HtmlGuard) -> Option<usize> {
    let mut i = ix + 1;
    match *bytes.get(i)? {
        b'!' => {
            i += 1;
            let c = *bytes.get(i)?;
            i += 1;
            match c {
                b'-' if i > guard.comment => {
                    if *bytes.get(i)? != b'-' {
                        return None;
                    }
                    i -= 1;
                    while let Some(x) = memchr::memchr(b'-', &bytes[i..]) {
                        i += x + 1;
                        guard.comment = i;
                        if bytes.get(i) == Some(&b'-') && bytes.get(i + 1) == Some(&b'>') {
                            return Some(i + 2);
                        }
                    }
                    None
                }
                b'[' if bytes[i..].starts_with(b"CDATA[") && i > guard.cdata => {
                    i += 6;
                    loop {
                        let Some(x) = memchr::memchr(b']', &bytes[i..]) else {
                            guard.cdata = bytes.len();
                            return None;
                        };
                        i += x;
                        guard.cdata = i;
                        let run = scan_while(&bytes[i..], |c| c == b']');
                        if run >= 2 && bytes.get(i + run) == Some(&b'>') {
                            return Some(i + run + 1);
                        }
                        i += run.max(1);
                    }
                }
                c if c.is_ascii_alphabetic() && i > guard.declaration => {
                    if let Some(x) = memchr::memchr(b'>', &bytes[i..]) {
                        Some(i + x + 1)
                    } else {
                        guard.declaration = bytes.len();
                        None
                    }
                }
                _ => None,
            }
        }
        b'?' => {
            i += 1;
            if i <= guard.processing {
                return None;
            }
            while let Some(off) = memchr::memchr(b'?', &bytes[i..]) {
                i += off + 1;
                if bytes.get(i) == Some(&b'>') {
                    return Some(i + 1);
                }
            }
            guard.processing = i;
            None
        }
        _ => scan_html_tag(&bytes[ix..]).map(|n| ix + n),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Side {
    Edge,
    Space,
    Punct,
    Marker,
    Other,
}

const fn ascii_sides(strikethrough: bool) -> [Side; 128] {
    let mut table = [Side::Other; 128];
    let mut b = 0;
    while b < 128 {
        let c = b as u8;
        table[b] = if matches!(c, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c) {
            Side::Space
        } else if c == b'~' && strikethrough {
            // Only a marker another construct registers loosens a `*` run; `*` and `_` are punctuation.
            Side::Marker
        } else if c.is_ascii_punctuation() {
            Side::Punct
        } else {
            Side::Other
        };
        b += 1;
    }
    table
}

static SIDES: [Side; 128] = ascii_sides(false);
static SIDES_STRIKE: [Side; 128] = ascii_sides(true);

fn side_of(c: char, strikethrough: bool) -> Side {
    if c.is_ascii() {
        let table = if strikethrough { &SIDES_STRIKE } else { &SIDES };
        table[c as usize]
    } else if c.is_whitespace() {
        Side::Space
    } else if is_punctuation(c) {
        Side::Punct
    } else {
        Side::Other
    }
}

// Both side helpers stay inlined: outlined for a second caller, they slow the delimiter scan by 3%.
#[inline(always)]
pub(crate) fn side_before(text: &str, pos: usize, strikethrough: bool) -> Side {
    let Some(&b) = pos.checked_sub(1).and_then(|i| text.as_bytes().get(i)) else {
        return Side::Edge;
    };
    if b < 0x80 {
        let table = if strikethrough { &SIDES_STRIKE } else { &SIDES };
        return table[b as usize];
    }
    text[..pos]
        .chars()
        .next_back()
        .map_or(Side::Edge, |c| side_of(c, strikethrough))
}

#[inline(always)]
pub(crate) fn side_at(text: &str, pos: usize, strikethrough: bool) -> Side {
    let Some(&b) = text.as_bytes().get(pos) else {
        return Side::Edge;
    };
    if b < 0x80 {
        let table = if strikethrough { &SIDES_STRIKE } else { &SIDES };
        return table[b as usize];
    }
    text[pos..]
        .chars()
        .next()
        .map_or(Side::Edge, |c| side_of(c, strikethrough))
}

pub(crate) const OPEN: u8 = 1;
pub(crate) const CLOSE: u8 = 2;

const fn flanks(prev: Side, next: Side, star: bool, symmetric: bool) -> u8 {
    let can_open = match next {
        Side::Edge | Side::Space => false,
        _ if matches!(prev, Side::Edge) => true,
        Side::Marker if star => true,
        Side::Other if symmetric => true,
        _ => matches!(prev, Side::Space | Side::Punct | Side::Marker),
    };
    let can_close = match prev {
        Side::Edge | Side::Space => false,
        _ if matches!(next, Side::Edge) => true,
        Side::Marker if star => true,
        Side::Other if symmetric => true,
        _ => matches!(next, Side::Space | Side::Punct | Side::Marker),
    };
    (if can_open { OPEN } else { 0 }) | (if can_close { CLOSE } else { 0 })
}

/// Indexed by `*`, asymmetric (`_` or a lone `~` without strikethrough), then other `~` runs.
static FLANKS: [[[u8; 5]; 5]; 3] = {
    const SIDES: [Side; 5] = [
        Side::Edge,
        Side::Space,
        Side::Punct,
        Side::Marker,
        Side::Other,
    ];
    let mut table = [[[0; 5]; 5]; 3];
    let mut p = 0;
    while p < 5 {
        let mut n = 0;
        while n < 5 {
            table[0][p][n] = flanks(SIDES[p], SIDES[n], true, true);
            table[1][p][n] = flanks(SIDES[p], SIDES[n], false, false);
            table[2][p][n] = flanks(SIDES[p], SIDES[n], false, true);
            n += 1;
        }
        p += 1;
    }
    table
};

/// The flanking of a `~~` run, which `^` and subscript `~` openers share.
#[inline]
pub(crate) fn classify_symmetric_run(prev: Side, next: Side) -> u8 {
    FLANKS[2][prev as usize][next as usize]
}

#[inline]
pub(crate) fn classify_delimiter_run(
    prev: Side,
    next: Side,
    delim: u8,
    run_len: usize,
    strikethrough: bool,
) -> u8 {
    let kind = match delim {
        b'*' => 0,
        b'~' if run_len > 1 || strikethrough => 2,
        _ => 1,
    };
    FLANKS[kind][prev as usize][next as usize]
}
