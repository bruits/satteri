//! Mirrors remark-gfm, which links literals both while tokenizing and in a later pass over text nodes.

use super::scan::is_punctuation;

pub(crate) fn is_js_whitespace(c: char) -> bool {
    (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}'
}

fn char_at(bytes: &[u8], i: usize) -> Option<char> {
    let b = *bytes.get(i)?;
    if b < 0x80 {
        return Some(b as char);
    }
    let width = if b >> 5 == 0b110 {
        2
    } else if b >> 4 == 0b1110 {
        3
    } else {
        4
    };
    std::str::from_utf8(bytes.get(i..i + width)?)
        .ok()?
        .chars()
        .next()
}

pub(crate) fn char_before(bytes: &[u8], i: usize) -> Option<char> {
    if i == 0 {
        return None;
    }
    let b = bytes[i - 1];
    if b < 0x80 {
        return Some(b as char);
    }
    let mut start = i - 1;
    while start > 0 && bytes[start] & 0xC0 == 0x80 {
        start -= 1;
    }
    std::str::from_utf8(&bytes[start..i])
        .ok()?
        .chars()
        .next_back()
}

pub(crate) fn is_atext(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.' | b'_')
}

fn is_line_ending_or_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r')
}

pub(crate) fn previous_www(prev: Option<char>) -> bool {
    match prev {
        None => true,
        Some(c) => matches!(
            c,
            '(' | '*' | '_' | '[' | ']' | '~' | ' ' | '\t' | '\n' | '\r'
        ),
    }
}

pub(crate) fn previous_protocol(prev: Option<char>) -> bool {
    !prev.is_some_and(|c| c.is_ascii_alphabetic())
}

pub(crate) fn previous_email(prev: Option<char>) -> bool {
    match prev {
        None => true,
        Some(c) => !(c == '/' || (c.is_ascii() && is_atext(c as u8))),
    }
}

/// Remembers where the last trail check failed, so a run of trail characters is scanned once.
#[derive(Default)]
struct TrailCheck {
    fails_before: usize,
}

impl TrailCheck {
    /// Every check starting before a failure point reads the same characters up to it, so it fails too.
    fn is_trail(&mut self, bytes: &[u8], i: usize) -> bool {
        if i < self.fails_before {
            return false;
        }
        match trail_failure(bytes, i) {
            Some(at) => {
                self.fails_before = at;
                false
            }
            None => true,
        }
    }
}

/// Where the characters from `i` stop being a trail, or `None` when they all are.
fn trail_failure(bytes: &[u8], mut i: usize) -> Option<usize> {
    loop {
        let &b = bytes.get(i)?;
        match b {
            b'!' | b'"' | b'\'' | b')' | b'*' | b',' | b'.' | b':' | b';' | b'?' | b'_' | b'~' => {
                i += 1;
            }
            b'&' => {
                i += 1;
                if !bytes.get(i).is_some_and(u8::is_ascii_alphabetic) {
                    return Some(i);
                }
                while bytes.get(i).is_some_and(u8::is_ascii_alphabetic) {
                    i += 1;
                }
                if bytes.get(i) != Some(&b';') {
                    return Some(i);
                }
                i += 1;
            }
            b']' => {
                i += 1;
                match bytes.get(i) {
                    None | Some(b'(' | b'[') => return None,
                    Some(&n) if is_line_ending_or_space(n) => return None,
                    Some(_) if char_at(bytes, i).is_some_and(is_js_whitespace) => return None,
                    _ => {}
                }
            }
            b'<' => return None,
            _ if is_line_ending_or_space(b) => return None,
            _ if b >= 0x80 => {
                return (!char_at(bytes, i).is_some_and(is_js_whitespace)).then_some(i);
            }
            _ => return Some(i),
        }
    }
}

fn domain(bytes: &[u8], mut i: usize) -> Option<usize> {
    let mut trail = TrailCheck::default();
    let mut underscore_last = false;
    let mut underscore_last_last = false;
    let mut seen = false;
    while let Some(&b) = bytes.get(i) {
        if b == b'.' || b == b'_' {
            if trail.is_trail(bytes, i) {
                break;
            }
            if b == b'_' {
                underscore_last = true;
            } else {
                underscore_last_last = underscore_last;
                underscore_last = false;
            }
            i += 1;
            continue;
        }
        if b < 0x80 {
            if is_line_ending_or_space(b) || (b != b'-' && b.is_ascii_punctuation()) {
                break;
            }
            seen = true;
            i += 1;
        } else {
            let c = char_at(bytes, i)?;
            if is_js_whitespace(c) || is_punctuation(c) {
                break;
            }
            seen = true;
            i += c.len_utf8();
        }
    }
    (seen && !underscore_last && !underscore_last_last).then_some(i)
}

fn path(bytes: &[u8], mut i: usize) -> usize {
    let mut trail = TrailCheck::default();
    let mut open = 0usize;
    let mut close = 0usize;
    while let Some(&b) = bytes.get(i) {
        match b {
            b'(' => {
                open += 1;
                i += 1;
            }
            b')' if close < open => {
                close += 1;
                i += 1;
            }
            b'!' | b'"' | b'&' | b'\'' | b')' | b'*' | b',' | b'.' | b':' | b';' | b'<' | b'?'
            | b']' | b'_' | b'~' => {
                if trail.is_trail(bytes, i) {
                    return i;
                }
                if b == b')' {
                    close += 1;
                }
                i += 1;
            }
            _ if is_line_ending_or_space(b) => return i,
            _ if b >= 0x80 => match char_at(bytes, i) {
                Some(c) if is_js_whitespace(c) => return i,
                Some(c) => i += c.len_utf8(),
                None => return i,
            },
            _ => i += 1,
        }
    }
    i
}

pub(crate) fn www_construct(
    bytes: &[u8],
    www_start: usize,
    source_continues: bool,
) -> Option<usize> {
    if bytes.len() <= www_start + 4 && !source_continues {
        return None;
    }
    let end = domain(bytes, www_start)?;
    Some(path(bytes, end))
}

pub(crate) fn protocol_construct(bytes: &[u8], after_slashes: usize) -> Option<usize> {
    let c = char_at(bytes, after_slashes)?;
    if c.is_control() || is_js_whitespace(c) || is_punctuation(c) {
        return None;
    }
    let end = domain(bytes, after_slashes)?;
    Some(path(bytes, end))
}

pub(crate) fn email_construct(bytes: &[u8], at: usize) -> Option<usize> {
    let mut i = at + 1;
    let mut data = false;
    let mut dot = false;
    while let Some(&b) = bytes.get(i) {
        if b == b'.' {
            if bytes.get(i + 1).is_some_and(u8::is_ascii_alphanumeric) {
                dot = true;
                i += 1;
                continue;
            }
            break;
        }
        if b == b'-' || b == b'_' || b.is_ascii_alphanumeric() {
            data = true;
            i += 1;
            continue;
        }
        break;
    }
    (data && dot && bytes[i - 1].is_ascii_alphabetic()).then_some(i)
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Found {
    pub start: usize,
    pub end: usize,
    pub prefix: &'static str,
}

fn fnr_previous(bytes: &[u8], i: usize, email: bool) -> bool {
    match char_before(bytes, i) {
        None => true,
        Some(c) => (is_js_whitespace(c) || is_punctuation(c)) && !(email && c == '/'),
    }
}

fn is_correct_domain(domain: &[u8]) -> bool {
    let mut parts = domain.rsplit(|&b| b == b'.');
    let last = parts.next().unwrap_or(&[]);
    let Some(penultimate) = parts.next() else {
        return false;
    };
    let ok =
        |p: &[u8]| p.is_empty() || (!p.contains(&b'_') && p.iter().any(u8::is_ascii_alphanumeric));
    ok(last) && ok(penultimate)
}

fn split_url(bytes: &[u8], start: usize, end: usize) -> usize {
    let mut trail = end;
    while trail > start
        && matches!(
            bytes[trail - 1],
            b'!' | b'"'
                | b'&'
                | b'\''
                | b')'
                | b','
                | b'.'
                | b':'
                | b';'
                | b'<'
                | b'>'
                | b'?'
                | b']'
                | b'}'
        )
    {
        trail -= 1;
    }
    if trail == end {
        return end;
    }
    let opening = bytes[start..trail].iter().filter(|&&b| b == b'(').count();
    let mut closing = bytes[start..trail].iter().filter(|&&b| b == b')').count();
    let mut url_end = trail;
    while opening > closing {
        match bytes[url_end..end].iter().position(|&b| b == b')') {
            Some(p) => {
                url_end += p + 1;
                closing += 1;
            }
            None => break,
        }
    }
    url_end
}

fn is_word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

pub(crate) fn find_url(value: &[u8], from: usize) -> Option<(Found, usize)> {
    let mut p = from;
    while p + 3 < value.len() {
        let rel = value[p..]
            .iter()
            .position(|&b| matches!(b | 0x20, b'h' | b'w'))?;
        p += rel;
        let rest = &value[p..];
        let (www, domain_start) =
            if rest.len() >= 4 && rest[..3].iter().all(|&b| b | 0x20 == b'w') && rest[3] == b'.' {
                (true, p + 3)
            } else if rest.len() >= 7 && rest[..4].eq_ignore_ascii_case(b"http") {
                if rest[4..].starts_with(b"://") {
                    (false, p + 7)
                } else if rest.len() >= 8 && rest[4] | 0x20 == b's' && rest[5..].starts_with(b"://")
                {
                    (false, p + 8)
                } else {
                    p += 1;
                    continue;
                }
            } else {
                p += 1;
                continue;
            };
        let mut domain_end = domain_start;
        while domain_end < value.len()
            && (value[domain_end] == b'-'
                || value[domain_end] == b'.'
                || is_word(value[domain_end]))
        {
            domain_end += 1;
        }
        if domain_end == domain_start {
            p += 1;
            continue;
        }
        let mut path_end = domain_end;
        while path_end < value.len() && !is_line_ending_or_space(value[path_end]) {
            path_end += 1;
        }
        let domain_check = if www { p } else { domain_start };
        if !fnr_previous(value, p, false) || !is_correct_domain(&value[domain_check..domain_end]) {
            p += 1;
            continue;
        }
        let url_end = split_url(value, domain_check, path_end);
        if url_end == domain_check {
            p += 1;
            continue;
        }
        return Some((
            Found {
                start: p,
                end: url_end,
                prefix: if www { "http://" } else { "" },
            },
            path_end,
        ));
    }
    None
}

pub(crate) fn find_email(value: &[u8], from: usize) -> Option<Found> {
    let mut last = from;
    let mut search = from;
    while let Some(rel) = memchr::memchr(b'@', &value[search..]) {
        let at = search + rel;
        search = at + 1;
        let mut run = at;
        while run > last
            && (is_word(value[run - 1]) || matches!(value[run - 1], b'-' | b'.' | b'+'))
        {
            run -= 1;
        }
        if run == at {
            continue;
        }
        let mut label_end = at + 1;
        let mut segments = 0;
        let mut ok = true;
        loop {
            let seg_start = label_end;
            while label_end < value.len() && (is_word(value[label_end]) || value[label_end] == b'-')
            {
                label_end += 1;
            }
            if label_end == seg_start {
                if segments > 0 {
                    label_end -= 1;
                } else {
                    ok = false;
                }
                break;
            }
            segments += 1;
            if value.get(label_end) == Some(&b'.')
                && value
                    .get(label_end + 1)
                    .is_some_and(|&b| is_word(b) || b == b'-')
            {
                label_end += 1;
            } else {
                break;
            }
        }
        if !ok || segments < 2 {
            continue;
        }
        let label_bad =
            matches!(value[label_end - 1], b'-' | b'_') || value[label_end - 1].is_ascii_digit();
        let mut p = run;
        while p < at {
            let boundary = p == 0
                || match char_before(value, p) {
                    Some(c) => is_js_whitespace(c) || is_punctuation(c),
                    None => true,
                };
            if boundary {
                if !label_bad && fnr_previous(value, p, true) {
                    return Some(Found {
                        start: p,
                        end: label_end,
                        prefix: "mailto:",
                    });
                }
                last = p + 1;
            }
            p += 1;
        }
    }
    None
}

pub(crate) fn may_autolink(value: &[u8]) -> bool {
    for i in memchr::memchr3_iter(b'@', b':', b'.', value) {
        match value[i] {
            b'@' => return true,
            b':' => {
                if value.get(i + 1..i + 3) == Some(b"//") {
                    return true;
                }
            }
            _ => {
                if i >= 3 && value[i - 3..i].iter().all(|&b| b | 0x20 == b'w') {
                    return true;
                }
            }
        }
    }
    false
}
