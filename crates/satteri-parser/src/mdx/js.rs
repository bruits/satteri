use oxc_allocator::Allocator;
use oxc_ast::ast::{BigIntLiteral, NumericLiteral};
use oxc_ast_visit::Visit;
use oxc_parser::{ParseOptions, Parser};
use oxc_span::SourceType;

use super::scan::line_comment_end;
use super::tag::PHANTOM_SPACE;

pub(crate) enum Esm {
    Complete,
    Incomplete,
    Error,
}

pub(crate) fn try_parse_expression_body(
    value: &str,
    allocator: &mut Allocator,
) -> Option<(usize, String)> {
    let source_type = SourceType::mjs().with_jsx(true);

    let trimmed = value.trim();
    if trimmed.is_empty() {
        return None;
    }

    allocator.reset();
    // Parenthesized like acorn's `parseExpressionAt`, which rejects `{a;b}` and reads `{}/m` as division.
    let wrapped = format!("({value})");
    let source = allocator.alloc_str(&wrapped);
    let ret = Parser::new(allocator, source, source_type)
        .with_options(ParseOptions::default())
        .parse();
    if ret.errors.is_empty() {
        // Acorn rejects legacy octal literals in module code; oxc accepts them.
        let mut finder = LegacyOctalFinder::default();
        finder.visit_program(&ret.program);
        if let Some(offset) = finder.offset {
            return Some((offset.saturating_sub(1), "Invalid number".to_string()));
        }
        return None;
    }

    // `(/* c */)` fails to parse, yet a comment-only body is an empty expression.
    let bytes = value.as_bytes();
    let mut i = 0;
    let mut has_non_ws = false;
    while i < bytes.len() {
        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'/' {
            i = line_comment_end(bytes, i + 2);
        } else if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            let comment_start = i;
            i += 2;
            let mut closed = false;
            while i + 1 < bytes.len() {
                if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                    closed = true;
                    i += 2;
                    break;
                }
                i += 1;
            }
            if !closed {
                return Some((comment_start, "Unterminated block comment".to_string()));
            }
        } else {
            if !matches!(bytes[i], b' ' | b'\t' | b'\n' | b'\r') {
                has_non_ws = true;
            }
            i += 1;
        }
    }
    if !has_non_ws {
        return None;
    }

    let first = ret.errors.first()?;
    #[expect(
        clippy::redundant_closure_for_method_calls,
        reason = "the method's type lives in miette, which is not a direct dependency"
    )]
    let err_offset = first
        .labels
        .as_ref()
        .and_then(|labels| labels.first().map(|l| l.offset()))
        .map_or(value.len(), |o| o.saturating_sub(1));
    Some((err_offset, first.message.to_string()))
}

/// Like [`try_parse_expression_body`], skipping [`PHANTOM_SPACE`]s, which oxc rejects, and mapping the offset back.
pub(crate) fn validate_expression_body(
    body: &str,
    allocator: &mut Allocator,
) -> Option<(usize, String)> {
    if !body.contains(PHANTOM_SPACE) {
        return try_parse_expression_body(body, allocator);
    }
    let clean = body.replace(PHANTOM_SPACE, "");
    let (clean_offset, detail) = try_parse_expression_body(&clean, allocator)?;
    let mut cleaned = 0;
    for (idx, ch) in body.char_indices() {
        if cleaned >= clean_offset {
            return Some((idx, detail));
        }
        if ch != PHANTOM_SPACE {
            cleaned += ch.len_utf8();
        }
    }
    Some((body.len(), detail))
}

#[derive(Default)]
struct LegacyOctalFinder {
    offset: Option<usize>,
}

impl LegacyOctalFinder {
    fn check_raw(&mut self, raw: Option<&str>, span_start: u32) {
        if self.offset.is_some() {
            return;
        }
        let raw = match raw {
            Some(r) => r.as_bytes(),
            None => return,
        };
        if raw.len() >= 2 && raw[0] == b'0' && raw[1].is_ascii_digit() {
            self.offset = Some(span_start as usize);
        }
    }
}

impl<'a> Visit<'a> for LegacyOctalFinder {
    fn visit_numeric_literal(&mut self, lit: &NumericLiteral<'a>) {
        self.check_raw(lit.raw.as_deref(), lit.span.start);
    }

    fn visit_big_int_literal(&mut self, lit: &BigIntLiteral<'a>) {
        self.check_raw(lit.raw.as_deref(), lit.span.start);
    }
}

pub(crate) fn try_parse_esm(value: &str, allocator: &mut Allocator) -> Esm {
    allocator.reset();
    let source_type = SourceType::mjs().with_jsx(true);
    let source = allocator.alloc_str(value);
    let ret = Parser::new(allocator, source, source_type)
        .with_options(ParseOptions::default())
        .parse();

    if ret.errors.is_empty() {
        return Esm::Complete;
    }

    let error = &ret.errors[0];
    #[expect(
        clippy::redundant_closure_for_method_calls,
        reason = "the method's type lives in miette, which is not a direct dependency"
    )]
    let error_offset = error
        .labels
        .as_ref()
        .and_then(|labels| labels.first().map(|l| l.offset()))
        .unwrap_or(value.len());

    if error_offset >= value.len() {
        Esm::Incomplete
    } else {
        Esm::Error
    }
}
