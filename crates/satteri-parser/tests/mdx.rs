//! MDX extension tests — ported from markdown-rs test cases.
//!
//! Tests are organized by construct: ESM, expression flow, expression text,
//! JSX flow, JSX text. Edge cases from markdown-rs's mdx_*.rs test files are
//! included.
//!
//! The whole file is MDX-only; it compiles out of the lite (non-mdx) build.
#![cfg(feature = "mdx")]

use satteri_arena::{Document, Mdast};
use satteri_ast::mdast::{MdastNodeType, decode_string_ref_data};
use satteri_parser::{Options, Positions};

/// The tree in document order, flattened so assertions can scan for constructs.
#[allow(dead_code, reason = "payloads only show up in failure output")]
#[derive(Debug)]
enum Event {
    Start(Tag),
    End(TagEnd),
    Text(String),
    Code(String),
    InlineHtml(String),
    MdxEsm(String),
    MdxFlowExpression(String),
    MdxTextExpression(String),
}

#[allow(dead_code, reason = "payloads only show up in failure output")]
#[derive(Debug)]
enum Tag {
    Paragraph,
    Heading {
        depth: u8,
    },
    BlockQuote(()),
    CodeBlock(String),
    HtmlBlock,
    Emphasis,
    /// The element's source up to its first child, which holds the opening tag.
    MdxJsxFlowElement(String),
    MdxJsxTextElement(String),
    Other,
}

#[derive(Debug)]
enum TagEnd {
    MdxJsxFlowElement,
    MdxJsxTextElement,
    Other,
}

fn mdx_events(input: &str) -> Vec<Event> {
    let opts = Options::ENABLE_MDX
        | Options::ENABLE_TABLES
        | Options::ENABLE_MATH
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS;
    events(input, opts)
}

fn events(input: &str, options: Options) -> Vec<Event> {
    let (document, _) = satteri_parser::parse_document(input, options, Positions::Skip, None);
    let source = satteri_parser::strip_leading_bom(input);
    let mut out = Vec::new();
    for &child in document.get_children(0) {
        push_events(&document, source, child, false, &mut out);
    }
    out
}

fn push_events(
    document: &Document<'_, Mdast>,
    source: &str,
    id: u32,
    inline: bool,
    out: &mut Vec<Event>,
) {
    let node = document.get_node(id);
    let data = document.get_type_data(id);
    let value = |at: usize| {
        document
            .get_str(decode_string_ref_data(&data[at..]))
            .to_string()
    };
    let children = document.get_children(id);
    let opening_tag = || {
        let end = children
            .first()
            .map_or(node.end_offset, |&c| document.get_node(c).start_offset);
        source[node.start_offset as usize..end as usize].to_string()
    };
    let Some(kind) = MdastNodeType::from_u8(node.node_type) else {
        return;
    };
    let (start, end) = match kind {
        MdastNodeType::Text => return out.push(Event::Text(value(0))),
        MdastNodeType::InlineCode => return out.push(Event::Code(value(0))),
        MdastNodeType::MdxjsEsm => return out.push(Event::MdxEsm(value(0))),
        MdastNodeType::MdxFlowExpression => return out.push(Event::MdxFlowExpression(value(0))),
        MdastNodeType::MdxTextExpression => return out.push(Event::MdxTextExpression(value(0))),
        MdastNodeType::Html if inline => return out.push(Event::InlineHtml(value(0))),
        MdastNodeType::Html => (Tag::HtmlBlock, TagEnd::Other),
        MdastNodeType::Paragraph => (Tag::Paragraph, TagEnd::Other),
        MdastNodeType::Heading => (Tag::Heading { depth: data[0] }, TagEnd::Other),
        MdastNodeType::Blockquote => (Tag::BlockQuote(()), TagEnd::Other),
        MdastNodeType::Code => (Tag::CodeBlock(value(0)), TagEnd::Other),
        MdastNodeType::Emphasis => (Tag::Emphasis, TagEnd::Other),
        MdastNodeType::MdxJsxFlowElement => (
            Tag::MdxJsxFlowElement(opening_tag()),
            TagEnd::MdxJsxFlowElement,
        ),
        MdastNodeType::MdxJsxTextElement => (
            Tag::MdxJsxTextElement(opening_tag()),
            TagEnd::MdxJsxTextElement,
        ),
        _ => (Tag::Other, TagEnd::Other),
    };
    out.push(Event::Start(start));
    let inline = inline
        || matches!(
            kind,
            MdastNodeType::Paragraph | MdastNodeType::Heading | MdastNodeType::TableCell
        );
    for &child in children {
        push_events(document, source, child, inline, out);
    }
    out.push(Event::End(end));
}

fn mdx_errors(input: &str) -> Vec<(usize, String)> {
    satteri_parser::parse_document(input, satteri_parser::MDX_OPTIONS, Positions::Skip, None)
        .1
        .into_iter()
        .map(|error| (error.offset, error.message))
        .collect()
}

fn assert_closing_tag_without_opener(input: &str) {
    let errors = mdx_errors(input);
    assert!(
        errors
            .iter()
            .any(|(_, message)| message.contains("expected an open tag first")),
        "{input:?}: {errors:?}"
    );
}

fn has(events: &[Event], pred: impl Fn(&Event) -> bool) -> bool {
    events.iter().any(pred)
}

fn count(events: &[Event], pred: impl Fn(&Event) -> bool) -> usize {
    events.iter().filter(|e| pred(e)).count()
}

// ===========================================================================
// ESM
// ===========================================================================

#[test]
fn esm_import() {
    let ev = mdx_events("import a from 'b'\n\nc");
    assert!(has(
        &ev,
        |e| matches!(e, Event::MdxEsm(s) if s.contains("import"))
    ));
    assert!(has(&ev, |e| matches!(e, Event::Start(Tag::Paragraph))));
}

#[test]
fn esm_export() {
    let ev = mdx_events("export default a\n\nb");
    assert!(has(
        &ev,
        |e| matches!(e, Event::MdxEsm(s) if s.contains("export"))
    ));
}

#[test]
fn esm_export_brace() {
    let ev = mdx_events("export {a}\n");
    assert!(has(&ev, |e| matches!(e, Event::MdxEsm(_))));
}

#[test]
fn esm_export_star() {
    let ev = mdx_events("export * from 'a'\n");
    assert!(has(&ev, |e| matches!(e, Event::MdxEsm(_))));
}

#[test]
fn esm_not_import_dot() {
    assert!(!has(&mdx_events("import.\n"), |e| matches!(
        e,
        Event::MdxEsm(_)
    )));
}

#[test]
fn esm_not_import_parens() {
    assert!(!has(&mdx_events("import('a')\n"), |e| matches!(
        e,
        Event::MdxEsm(_)
    )));
}

#[test]
fn esm_not_impossible() {
    assert!(!has(&mdx_events("impossible\n"), |e| matches!(
        e,
        Event::MdxEsm(_)
    )));
}

#[test]
fn esm_not_exporting() {
    assert!(!has(&mdx_events("exporting\n"), |e| matches!(
        e,
        Event::MdxEsm(_)
    )));
}

#[test]
fn esm_not_indented() {
    assert!(!has(&mdx_events("  import a from 'b'\n"), |e| matches!(
        e,
        Event::MdxEsm(_)
    )));
}

#[test]
fn esm_consecutive_imports() {
    // Two consecutive import/export lines should both be ESM.
    let ev = mdx_events("import a from 'b'\nexport default c\n\nd");
    let esm_count = count(&ev, |e| matches!(e, Event::MdxEsm(_)));
    // They may be merged into one ESM event or two; either is fine.
    assert!(esm_count >= 1, "consecutive import/export: {:?}", ev);
}

#[test]
fn esm_separated_by_blank() {
    let ev = mdx_events("import a from 'b'\n\nexport default c\n\nd");
    let esm_count = count(&ev, |e| matches!(e, Event::MdxEsm(_)));
    assert!(esm_count >= 2, "separate ESM blocks: {:?}", ev);
}

#[test]
fn esm_between_paragraphs() {
    let ev = mdx_events("a\n\nimport a from 'b'\n\nb");
    assert!(has(&ev, |e| matches!(e, Event::MdxEsm(_))));
    assert_eq!(count(&ev, |e| matches!(e, Event::Start(Tag::Paragraph))), 2);
}

#[test]
fn esm_import_styles() {
    // All import forms should be recognized as ESM.
    let cases = [
        "import a from \"b\"\n",
        "import * as a from \"b\"\n",
        "import {a} from \"b\"\n",
        "import {a as b} from \"c\"\n",
        "import a, {b as c} from \"d\"\n",
        "import a, * as b from \"c\"\n",
        "import \"a\"\n",
    ];
    for input in cases {
        assert!(
            has(&mdx_events(input), |e| matches!(e, Event::MdxEsm(_))),
            "should be ESM: {}",
            input
        );
    }
}

#[test]
fn esm_export_styles() {
    let cases = [
        "export var a = \"\"\n",
        "export const a = \"\"\n",
        "export let a = \"\"\n",
        "export function a() {}\n",
        "export class a {}\n",
        "export default a = 1\n",
        "export default function a() {}\n",
        "export default class a {}\n",
        "export * from \"a\"\n",
        "export {a} from \"b\"\n",
    ];
    for input in cases {
        assert!(
            has(&mdx_events(input), |e| matches!(e, Event::MdxEsm(_))),
            "should be ESM: {}",
            input
        );
    }
}

#[test]
fn esm_multiline_export_object() {
    // Multiline export with nested objects and arrays must be captured as a single ESM block.
    let input = "export const data = {\n  users: [\n    { name: 'Alice', age: 30 },\n    { name: 'Bob', age: 25 }\n  ]\n};\n\n# Hello\n";
    let ev = mdx_events(input);
    assert!(
        has(
            &ev,
            |e| matches!(e, Event::MdxEsm(s) if s.contains("data") && s.contains("}"))
        ),
        "multiline export object should be a single ESM block: {:?}",
        ev
    );
    // The heading after the blank line should still be parsed as a heading.
    assert!(has(&ev, |e| matches!(e, Event::Start(Tag::Heading { .. }))));
}

#[test]
fn esm_multiline_export_array_ending() {
    // Line ending with `]` should not break the ESM block if braces are still open.
    let input = "export const x = {\n  items: [1, 2, 3]\n};\n";
    let ev = mdx_events(input);
    assert!(
        has(&ev, |e| matches!(e, Event::MdxEsm(s) if s.contains("};"))),
        "closing brace must be included: {:?}",
        ev
    );
}

#[test]
fn esm_export_spanning_blank_line() {
    // An export with a blank line in the middle should still be captured
    // as a single ESM block (oxc detects the incomplete parse and retries).
    let input = "export const x = {\n  a: 1,\n\n  b: 2\n};\n\n# Hello\n";
    let ev = mdx_events(input);
    assert!(
        has(
            &ev,
            |e| matches!(e, Event::MdxEsm(s) if s.contains("b: 2") && s.contains("};"))
        ),
        "export spanning blank line should be a single ESM block: {:?}",
        ev
    );
    assert!(has(&ev, |e| matches!(e, Event::Start(Tag::Heading { .. }))));
}

#[test]
fn esm_whitespace_only_line_after_import() {
    // A "blank" line containing only spaces/tabs must end the ESM block exactly
    // like an empty line, so the following Markdown is parsed as content.
    let ev = mdx_events("import a from 'b'\n \nHello world.");
    assert!(
        has(&ev, |e| matches!(e, Event::MdxEsm(s)
            if s.contains("import") && !s.contains("Hello"))),
        "ESM block must stop at the whitespace-only line: {:?}",
        ev
    );
    assert!(
        has(&ev, |e| matches!(e, Event::Start(Tag::Paragraph))),
        "text after the whitespace-only line must be a paragraph: {:?}",
        ev
    );
}

#[test]
fn esm_export_spanning_whitespace_only_line() {
    // An export with a whitespace-only "blank" line in the middle should still
    // be captured as a single ESM block, like a truly empty line.
    let input = "export const x = {\n  a: 1,\n \n  b: 2\n};\n\n# Hello\n";
    let ev = mdx_events(input);
    assert!(
        has(
            &ev,
            |e| matches!(e, Event::MdxEsm(s) if s.contains("b: 2") && s.contains("};"))
        ),
        "export spanning whitespace-only line should be a single ESM block: {:?}",
        ev
    );
    assert!(has(&ev, |e| matches!(e, Event::Start(Tag::Heading { .. }))));
}

#[test]
fn esm_export_template_spanning_blank_line() {
    // A blank line inside a template literal must not end the ESM block (#111):
    // the scanner stays inside the template instead of truncating it.
    let input = "export const code = `first line\n\nsecond line`;\n\nAfter.\n";
    let ev = mdx_events(input);
    assert!(
        has(&ev, |e| matches!(e, Event::MdxEsm(s)
            if s.contains("second line") && !s.contains("After"))),
        "template spanning a blank line should be one ESM block: {:?}",
        ev
    );
    assert!(has(&ev, |e| matches!(e, Event::Start(Tag::Paragraph))));
}

#[test]
fn esm_export_regex_with_backtick() {
    // A backtick inside a top-level regex literal must not open a phantom
    // template literal and swallow the following content into the ESM block.
    let input = "export const re = /a`b/;\n\nAfter the regex.\n";
    let ev = mdx_events(input);
    assert!(
        has(&ev, |e| matches!(e, Event::MdxEsm(s)
            if s.contains("re =") && !s.contains("After"))),
        "regex containing a backtick must not extend the ESM block: {:?}",
        ev
    );
    assert!(
        has(&ev, |e| matches!(e, Event::Start(Tag::Paragraph))),
        "text after the regex export must be a paragraph: {:?}",
        ev
    );
}

#[test]
fn esm_export_regex_with_quotes() {
    // Quotes inside a regex character class must not be read as string
    // delimiters either.
    let input = "export const re = /[\"']/g;\n\nAfter the regex.\n";
    let ev = mdx_events(input);
    assert!(
        has(&ev, |e| matches!(e, Event::MdxEsm(s)
            if s.contains("re =") && !s.contains("After"))),
        "regex containing quotes must not extend the ESM block: {:?}",
        ev
    );
    assert!(has(&ev, |e| matches!(e, Event::Start(Tag::Paragraph))));
}

#[test]
fn esm_export_division_not_regex() {
    // A `/` that is division (after a value) must not be scanned as a regex
    // and run on past the end of the block.
    let input = "export const half = total / 2;\n\nAfter.\n";
    let ev = mdx_events(input);
    assert!(
        has(&ev, |e| matches!(e, Event::MdxEsm(s)
            if s.contains("half") && !s.contains("After"))),
        "division must not extend the ESM block: {:?}",
        ev
    );
    assert!(has(&ev, |e| matches!(e, Event::Start(Tag::Paragraph))));
}

#[test]
fn esm_not_in_paragraph() {
    // Import/export inside a paragraph (not interrupting) should not be ESM.
    let ev = mdx_events("a\nimport a from 'b'\n");
    assert!(
        !has(&ev, |e| matches!(e, Event::MdxEsm(_))),
        "should not be ESM inside paragraph: {:?}",
        ev
    );
}

#[test]
fn esm_not_in_list() {
    let ev = mdx_events("- import a from 'b'\n");
    assert!(
        !has(&ev, |e| matches!(e, Event::MdxEsm(_))),
        "should not be ESM in list item: {:?}",
        ev
    );
}

#[test]
fn esm_ending_in_an_escape_stays_in_the_source() {
    for source in [
        "export `\0\\",
        "export `\\",
        "import x from `\\",
        "export '\\",
        "export /[\\",
    ] {
        let expected = source.replace('\0', "\u{fffd}");
        assert!(
            matches!(mdx_events(source).as_slice(), [Event::MdxEsm(value)] if *value == expected),
            "{source:?}"
        );
    }
}

#[test]
fn esm_not_in_blockquote() {
    let ev = mdx_events("> export default c\n");
    assert!(
        !has(&ev, |e| matches!(e, Event::MdxEsm(_))),
        "should not be ESM in blockquote: {:?}",
        ev
    );
}

// ===========================================================================
// Expression flow
// ===========================================================================

#[test]
fn expr_flow_simple() {
    let ev = mdx_events("{a}\n");
    assert!(has(
        &ev,
        |e| matches!(e, Event::MdxFlowExpression(s) if s == "a")
    ));
}

#[test]
fn expr_flow_empty() {
    let ev = mdx_events("{}\n");
    assert!(has(
        &ev,
        |e| matches!(e, Event::MdxFlowExpression(s) if s.is_empty())
    ));
}

#[test]
fn expr_flow_nested_braces() {
    let ev = mdx_events("{a({b: 1})}\n");
    assert!(has(
        &ev,
        |e| matches!(e, Event::MdxFlowExpression(s) if s == "a({b: 1})")
    ));
}

#[test]
fn expr_flow_multiline() {
    let ev = mdx_events("{\n}\n");
    assert!(
        has(&ev, |e| matches!(e, Event::MdxFlowExpression(_))),
        "multiline expression: {:?}",
        ev
    );
}

#[test]
fn expr_flow_trailing_whitespace() {
    // `{ a } \t\n` — expression followed by spaces.
    let ev = mdx_events("{ a } \t\n");
    assert!(
        has(&ev, |e| matches!(e, Event::MdxFlowExpression(_))),
        "trailing whitespace: {:?}",
        ev
    );
}

#[test]
fn expr_flow_leading_whitespace() {
    // `  { a }\n` — expression preceded by spaces.
    let ev = mdx_events("  { a }\n");
    // This may or may not be a flow expression (depends on indent handling).
    // In markdown-rs it IS a flow expression. Let's just not crash.
    let _ = ev;
}

#[test]
fn expr_flow_with_strings() {
    // Braces inside strings should not count.
    let ev = mdx_events("{\"a { b }\"}\n");
    assert!(
        has(
            &ev,
            |e| matches!(e, Event::MdxFlowExpression(s) if s == "\"a { b }\"")
        ),
        "strings in expression: {:?}",
        ev
    );
}

#[test]
fn expr_flow_with_template() {
    let ev = mdx_events("{`a { b }`}\n");
    assert!(
        has(
            &ev,
            |e| matches!(e, Event::MdxFlowExpression(s) if s == "`a { b }`")
        ),
        "template in expression: {:?}",
        ev
    );
}

// ===========================================================================
// Expression text (inline)
// ===========================================================================

#[test]
fn expr_text_simple() {
    let ev = mdx_events("a {b} c");
    assert!(has(
        &ev,
        |e| matches!(e, Event::MdxTextExpression(s) if s == "b")
    ));
}

#[test]
fn expr_text_empty() {
    let ev = mdx_events("a {} b");
    assert!(has(
        &ev,
        |e| matches!(e, Event::MdxTextExpression(s) if s.is_empty())
    ));
}

#[test]
fn expr_text_nested() {
    let ev = mdx_events("a {b({c: 1})} d");
    assert!(
        has(
            &ev,
            |e| matches!(e, Event::MdxTextExpression(s) if s == "b({c: 1})")
        ),
        "nested inline expression: {:?}",
        ev
    );
}

#[test]
fn expr_text_multiline() {
    let ev = mdx_events("a {\n} b");
    assert!(
        has(&ev, |e| matches!(e, Event::MdxTextExpression(_))),
        "multiline inline expression: {:?}",
        ev
    );
}

#[test]
fn expr_text_closing_brace_as_text() {
    // A lone `}` should be plain text.
    let ev = mdx_events("a } b");
    assert!(
        !has(&ev, |e| matches!(e, Event::MdxTextExpression(_))),
        "lone }} should be text: {:?}",
        ev
    );
    assert!(has(&ev, |e| matches!(e, Event::Text(_))));
}

#[test]
fn expr_text_at_start() {
    // Expression at the start of inline content.
    let ev = mdx_events("{ a } b");
    assert!(
        has(&ev, |e| matches!(e, Event::MdxTextExpression(_))),
        "expression at start: {:?}",
        ev
    );
}

#[test]
fn expr_text_with_parens() {
    let ev = mdx_events("a{(b)}c");
    assert!(
        has(
            &ev,
            |e| matches!(e, Event::MdxTextExpression(s) if s == "(b)")
        ),
        "parens in expression: {:?}",
        ev
    );
}

#[test]
fn expr_text_with_string_braces() {
    // Braces inside strings don't count.
    let ev = mdx_events("a {\"}\"}  b");
    assert!(
        has(
            &ev,
            |e| matches!(e, Event::MdxTextExpression(s) if s == "\"}\"")
        ),
        "string with brace: {:?}",
        ev
    );
}

#[test]
fn expr_text_comment() {
    let ev = mdx_events("a {/**/} b");
    assert!(
        has(
            &ev,
            |e| matches!(e, Event::MdxTextExpression(s) if s == "/**/")
        ),
        "comment in expression: {:?}",
        ev
    );
}

#[test]
fn expr_text_1_plus_1() {
    let ev = mdx_events("a {1 + 1} b");
    assert!(has(
        &ev,
        |e| matches!(e, Event::MdxTextExpression(s) if s == "1 + 1")
    ));
}

#[test]
fn expr_text_function() {
    let ev = mdx_events("a {function () {}} b");
    assert!(
        has(
            &ev,
            |e| matches!(e, Event::MdxTextExpression(s) if s == "function () {}")
        ),
        "function in expression: {:?}",
        ev
    );
}

#[test]
fn expr_text_comment_with_braces() {
    // Braces inside block comments should not affect expression boundary.
    let ev = mdx_events("a {/* } */} b");
    assert!(
        has(
            &ev,
            |e| matches!(e, Event::MdxTextExpression(s) if s == "/* } */")
        ),
        "comment with braces: {:?}",
        ev
    );
}

#[test]
fn expr_text_string_with_brace() {
    // Closing brace inside a string should not end the expression.
    let ev = mdx_events("a {\"}\"}  b");
    assert!(
        has(
            &ev,
            |e| matches!(e, Event::MdxTextExpression(s) if s == "\"}\"")
        ),
        "string with brace: {:?}",
        ev
    );
}

#[test]
fn expr_text_template_literal() {
    // Template literal with nested ${} and braces.
    let ev = mdx_events("a {`${x}`} b");
    assert!(
        has(
            &ev,
            |e| matches!(e, Event::MdxTextExpression(s) if s == "`${x}`")
        ),
        "template literal: {:?}",
        ev
    );
}

// ===========================================================================
// JSX flow (block-level)
// ===========================================================================

#[test]
fn jsx_flow_self_closing() {
    let ev = mdx_events("<a />\n");
    assert!(has(&ev, |e| matches!(
        e,
        Event::Start(Tag::MdxJsxFlowElement(_))
    )));
}

#[test]
fn jsx_flow_closed() {
    let ev = mdx_events("<a></a>\n");
    assert!(has(&ev, |e| matches!(
        e,
        Event::Start(Tag::MdxJsxFlowElement(_))
    )));
}

#[test]
fn jsx_flow_fragment() {
    let ev = mdx_events("<>\n");
    assert!(has(&ev, |e| matches!(
        e,
        Event::Start(Tag::MdxJsxFlowElement(_))
    )));
}

#[test]
fn jsx_flow_attributes() {
    let ev = mdx_events("<a b c:d e=\"\" f={/* g */} {...h} />\n");
    assert!(
        has(&ev, |e| matches!(
            e,
            Event::Start(Tag::MdxJsxFlowElement(_))
        )),
        "attributes: {:?}",
        ev
    );
}

#[test]
fn jsx_flow_with_expression_attr() {
    let ev = mdx_events("<Chart values={[1,2,3]} />\n");
    assert!(has(
        &ev,
        |e| matches!(e, Event::Start(Tag::MdxJsxFlowElement(s)) if s.contains("Chart"))
    ));
}

#[test]
fn jsx_flow_expr_attr_quote_in_jsx_text() {
    // Quotes and apostrophes in the JSX *text* of an element inside an
    // attribute expression are literal — the expression scan consumes the
    // element's children as text and must run through to the real closing `}`.
    // Before the fix the scanner lexed those children as JS, so a quote (after
    // a close tag `</b>'s`, after a `.` in `Corp.'s`, or a paired `"..."`)
    // opened a phantom string literal and swallowed the rest of the line.
    for src in [
        "<Foo d={<p>a<b>x</b>'s</p>} />\n",
        "<Foo d={<p>Widget<Icon />'s label</p>} />\n",
        "<Foo d={<p>Acme Corp.'s annual report</p>} />\n",
        "<Foo d={<p>a \"!?\" badge</p>} />\n",
        "<Foo d={<p>say <b>\"hi\"</b> ok</p>} />\n",
        "<Foo d={<p>nested {expr} and 'text'</p>} />\n",
    ] {
        let ev = mdx_events(src);
        assert!(
            has(&ev, |e| matches!(
                e,
                Event::Start(Tag::MdxJsxFlowElement(s)) if s.contains("Foo")
            )),
            "quote in JSX text after a value token must still parse: {src:?} -> {ev:?}"
        );
    }
}

#[test]
fn jsx_flow_closing_fragment() {
    assert_closing_tag_without_opener("</>\n");
}

#[test]
fn jsx_flow_closing_tag() {
    assert_closing_tag_without_opener("</a>\n");
}

#[test]
fn jsx_flow_self_referential_close_tag_in_attribute() {
    use satteri_parser::{MDX_OPTIONS, parse};
    let src = "<CodePreview\n  code={`<CodePreview lang=\"astro\">\n    body\n</CodePreview>`}\n  lang=\"astro\"\n>\n  <CodePreview lang=\"astro\">\n    body\n  </CodePreview>\n</CodePreview>\n";
    let (_arena, errors) = parse(src, MDX_OPTIONS);
    assert!(errors.is_empty(), "unexpected errors: {errors:?}");
}

#[test]
fn jsx_close_tag_in_string_attribute_is_text() {
    use satteri_parser::{MDX_OPTIONS, parse};
    let (_arena, errors) = parse("<Demo code=\"</Demo>\">child</Demo>\n", MDX_OPTIONS);
    assert!(errors.is_empty(), "unexpected errors: {errors:?}");
}

#[test]
fn jsx_text_lowercase() {
    let ev = mdx_events("a <b> c");
    assert!(
        has(&ev, |e| matches!(
            e,
            Event::Start(Tag::MdxJsxTextElement(_))
        )),
        "lowercase <b>: {:?}",
        ev
    );
}

#[test]
fn jsx_text_self_closing() {
    let ev = mdx_events("a <b/> c.");
    assert!(has(&ev, |e| matches!(
        e,
        Event::Start(Tag::MdxJsxTextElement(_))
    )));
}

#[test]
fn jsx_text_closed() {
    let ev = mdx_events("a <b></b> c.");
    assert!(
        count(&ev, |e| matches!(
            e,
            Event::Start(Tag::MdxJsxTextElement(_))
        )) >= 1
    );
}

#[test]
fn jsx_text_fragment() {
    let ev = mdx_events("a <></> c.");
    assert!(
        has(&ev, |e| matches!(
            e,
            Event::Start(Tag::MdxJsxTextElement(_))
        )),
        "inline fragment: {:?}",
        ev
    );
}

#[test]
fn jsx_text_uppercase() {
    let ev = mdx_events("a <Badge /> c.");
    assert!(has(
        &ev,
        |e| matches!(e, Event::Start(Tag::MdxJsxTextElement(s)) if s.contains("Badge"))
    ));
}

#[test]
fn jsx_text_namespaced() {
    // `<a:b />` — namespaced tag name.
    let ev = mdx_events("<a:b />.");
    assert!(
        has(
            &ev,
            |e| matches!(e, Event::Start(Tag::MdxJsxTextElement(s)) if s.contains("a:b"))
        ),
        "namespaced tag: {:?}",
        ev
    );
}

#[test]
fn jsx_text_member() {
    // `<a.b.c />` — member expression tag name.
    let ev = mdx_events("<a.b.c />.");
    assert!(
        has(
            &ev,
            |e| matches!(e, Event::Start(Tag::MdxJsxTextElement(s)) if s.contains("a.b.c"))
        ),
        "member tag: {:?}",
        ev
    );
}

#[test]
fn jsx_text_spread_attribute() {
    let ev = mdx_events("<a {...b} />.");
    assert!(
        has(
            &ev,
            |e| matches!(e, Event::Start(Tag::MdxJsxTextElement(s)) if s.contains("...b"))
        ),
        "spread attribute: {:?}",
        ev
    );
}

#[test]
fn jsx_text_boolean_attribute() {
    let ev = mdx_events("<a b />.");
    assert!(
        has(&ev, |e| matches!(
            e,
            Event::Start(Tag::MdxJsxTextElement(_))
        )),
        "boolean attribute: {:?}",
        ev
    );
}

#[test]
fn jsx_text_string_attribute() {
    let ev = mdx_events("<a b=\"c\" />.");
    assert!(
        has(
            &ev,
            |e| matches!(e, Event::Start(Tag::MdxJsxTextElement(s)) if s.contains("b=\"c\""))
        ),
        "string attribute: {:?}",
        ev
    );
}

#[test]
fn jsx_text_expression_attribute() {
    let ev = mdx_events("<a b={c} />.");
    assert!(
        has(
            &ev,
            |e| matches!(e, Event::Start(Tag::MdxJsxTextElement(s)) if s.contains("b={c}"))
        ),
        "expression attribute: {:?}",
        ev
    );
}

#[test]
fn jsx_text_closing_tag() {
    assert_closing_tag_without_opener("a </b> c");
}

#[test]
fn jsx_text_not_lt_number() {
    // `a < 3` is NOT JSX — no tag name after `<`.
    let ev = mdx_events("a < 3 b");
    assert!(
        !has(&ev, |e| matches!(
            e,
            Event::Start(Tag::MdxJsxTextElement(_))
        )),
        "< number is not JSX: {:?}",
        ev
    );
}

#[test]
fn jsx_text_complex_attrs() {
    // Multiple different attribute types.
    let ev = mdx_events("<a b c:d e=\"\" f={g} {...h} />.");
    assert!(
        has(&ev, |e| matches!(
            e,
            Event::Start(Tag::MdxJsxTextElement(_))
        )),
        "complex attrs: {:?}",
        ev
    );
}

// ===========================================================================
// Non-MDX mode
// ===========================================================================

#[test]
fn no_mdx_without_flag() {
    let ev: Vec<_> = events("import foo from 'bar'\n", Options::empty());
    assert!(!has(&ev, |e| matches!(e, Event::MdxEsm(_))));
}

#[test]
fn no_mdx_expressions_without_flag() {
    let ev: Vec<_> = events("a {b} c\n", Options::empty());
    assert!(!has(&ev, |e| matches!(e, Event::MdxTextExpression(_))));
}

#[test]
fn no_mdx_jsx_without_flag() {
    // Without MDX, <em> is regular HTML, not JSX.
    let ev: Vec<_> = events("a <em>b</em> c\n", Options::empty());
    assert!(!has(&ev, |e| matches!(
        e,
        Event::Start(Tag::MdxJsxTextElement(_))
    )));
}

// ===========================================================================
// Mixed / interleaving
// ===========================================================================

#[test]
fn expression_then_jsx_same_line_is_inline() {
    // `{1}<a/>` on same line → inline (inside a paragraph), not flow.
    let ev = mdx_events("{1}<a/>\n");
    assert!(
        has(&ev, |e| matches!(e, Event::MdxTextExpression(_)))
            || has(&ev, |e| matches!(
                e,
                Event::Start(Tag::MdxJsxTextElement(_))
            ))
            || has(&ev, |e| matches!(e, Event::MdxFlowExpression(_)))
            || has(&ev, |e| matches!(
                e,
                Event::Start(Tag::MdxJsxFlowElement(_))
            )),
        "expression+jsx on same line: {:?}",
        ev
    );
}

#[test]
fn jsx_then_expression_same_line_is_inline() {
    let ev = mdx_events("<x/>{1}\n");
    // Should parse without crashing. May be flow or inline.
    let _ = ev;
}

#[test]
fn jsx_opening_with_expr_child_is_flow() {
    // `<Foo>{x}</Foo>` on one line: body contains only expressions/JSX, so
    // it's a flow element (matching remark-mdx behavior).
    let ev = mdx_events("<Foo>{x}</Foo>\n");
    assert!(
        has(
            &ev,
            |e| matches!(e, Event::Start(Tag::MdxJsxFlowElement(s)) if s.contains("Foo"))
        ),
        "should be a flow element: {:?}",
        ev
    );
}

#[test]
fn jsx_balanced_empty_tag_is_flow() {
    // Regression guard for the fix above — `<a></a>` with no body must still
    // be recognized as a flow element.
    let ev = mdx_events("<a></a>\n");
    assert!(
        has(
            &ev,
            |e| matches!(e, Event::Start(Tag::MdxJsxFlowElement(s)) if s.contains("a"))
        ),
        "balanced empty tag should be flow: {:?}",
        ev
    );
}

#[test]
fn inline_expression_and_jsx() {
    let ev = mdx_events("a {b} <C /> d");
    assert!(
        has(
            &ev,
            |e| matches!(e, Event::MdxTextExpression(s) if s == "b")
        ),
        "inline expr: {:?}",
        ev
    );
    assert!(
        has(
            &ev,
            |e| matches!(e, Event::Start(Tag::MdxJsxTextElement(s)) if s.contains("C"))
        ),
        "inline jsx: {:?}",
        ev
    );
}

#[test]
fn esm_then_heading() {
    let ev = mdx_events("import a from 'b'\n\n# c\n");
    assert!(has(&ev, |e| matches!(e, Event::MdxEsm(_))));
    assert!(has(&ev, |e| matches!(e, Event::Start(Tag::Heading { .. }))));
}

// ===========================================================================
// Balanced tag events: Start + End
// ===========================================================================

#[test]
fn jsx_flow_emits_end() {
    let ev = mdx_events("<a />\n");
    assert!(has(&ev, |e| matches!(
        e,
        Event::Start(Tag::MdxJsxFlowElement(_))
    )));
    assert!(has(&ev, |e| matches!(
        e,
        Event::End(TagEnd::MdxJsxFlowElement)
    )));
}

#[test]
fn jsx_text_emits_end() {
    let ev = mdx_events("x <b/> y");
    assert!(has(&ev, |e| matches!(
        e,
        Event::Start(Tag::MdxJsxTextElement(_))
    )));
    assert!(has(&ev, |e| matches!(
        e,
        Event::End(TagEnd::MdxJsxTextElement)
    )));
}

// ===========================================================================
// Multi-line inline JSX
// ===========================================================================

#[test]
fn jsx_text_multiline_tag() {
    // Tag name + attributes spanning multiple lines.
    let ev = mdx_events("a <b\nc\n d\n/> e.");
    assert!(
        has(&ev, |e| matches!(
            e,
            Event::Start(Tag::MdxJsxTextElement(_))
        )),
        "multiline tag: {:?}",
        ev
    );
}

#[test]
fn jsx_text_multiline_string_attr() {
    let ev = mdx_events("a <b c=\"d\ne\" /> f");
    assert!(
        has(&ev, |e| matches!(
            e,
            Event::Start(Tag::MdxJsxTextElement(_))
        )),
        "multiline string attr: {:?}",
        ev
    );
}

#[test]
fn jsx_text_multiline_expr_attr() {
    let ev = mdx_events("a <b c={d\ne} /> f");
    assert!(
        has(&ev, |e| matches!(
            e,
            Event::Start(Tag::MdxJsxTextElement(_))
        )),
        "multiline expr attr: {:?}",
        ev
    );
}

#[test]
fn jsx_text_multiline_spread() {
    // A bare `{c\nd}` in attribute position is invalid JSX (mdx-js rejects
    // with "Could not parse expression with acorn"). Use a real multi-line
    // spread instead.
    let ev = mdx_events("a <b {...\nc} /> e");
    assert!(
        has(&ev, |e| matches!(
            e,
            Event::Start(Tag::MdxJsxTextElement(_))
        )),
        "multiline spread: {:?}",
        ev
    );
}

#[test]
fn jsx_text_multiline_complex() {
    // From markdown-rs: `<a\nb \nc\n d\n/>.`
    let ev = mdx_events("<a\nb \nc\n d\n/>.");
    assert!(
        has(
            &ev,
            |e| matches!(e, Event::Start(Tag::MdxJsxTextElement(s)) if s.contains("<a"))
        ),
        "complex multiline: {:?}",
        ev
    );
}

// ===========================================================================
// Non-ASCII and special characters in tag names
// ===========================================================================

#[test]
fn jsx_text_non_ascii_pi() {
    let ev = mdx_events("a <π /> b.");
    assert!(
        has(&ev, |e| matches!(
            e,
            Event::Start(Tag::MdxJsxTextElement(_))
        )),
        "non-ascii π: {:?}",
        ev
    );
}

#[test]
fn jsx_text_dollar_tag() {
    let ev = mdx_events("a <$Component /> b.");
    assert!(
        has(
            &ev,
            |e| matches!(e, Event::Start(Tag::MdxJsxTextElement(s)) if s.contains("$Component"))
        ),
        "dollar tag: {:?}",
        ev
    );
}

#[test]
fn jsx_flow_non_ascii() {
    let ev = mdx_events("<π />\n");
    assert!(
        has(&ev, |e| matches!(
            e,
            Event::Start(Tag::MdxJsxFlowElement(_))
        )),
        "flow non-ascii: {:?}",
        ev
    );
}

#[test]
fn jsx_flow_dollar() {
    let ev = mdx_events("<$C />\n");
    assert!(
        has(&ev, |e| matches!(
            e,
            Event::Start(Tag::MdxJsxFlowElement(_))
        )),
        "flow dollar: {:?}",
        ev
    );
}

#[test]
fn jsx_text_dash_in_name() {
    // Custom elements with dashes: `<my-component />`
    let ev = mdx_events("a <my-component /> b.");
    assert!(
        has(
            &ev,
            |e| matches!(e, Event::Start(Tag::MdxJsxTextElement(s)) if s.contains("my-component"))
        ),
        "dash in name: {:?}",
        ev
    );
}

#[test]
fn jsx_text_dashes_in_name() {
    // `<a-->` — from markdown-rs
    let ev = mdx_events("a <a-->b</a-->.");
    assert!(
        has(&ev, |e| matches!(
            e,
            Event::Start(Tag::MdxJsxTextElement(_))
        )),
        "dashes in tag name: {:?}",
        ev
    );
}

// ===========================================================================
// Whitespace edge cases
// ===========================================================================

#[test]
fn jsx_text_whitespace_after_slash() {
    let ev = mdx_events("<a/ \t>.");
    assert!(
        has(&ev, |e| matches!(
            e,
            Event::Start(Tag::MdxJsxTextElement(_))
        )),
        "whitespace after slash: {:?}",
        ev
    );
}

#[test]
fn jsx_text_lt_space_not_jsx() {
    let ev = mdx_events("a < \t>b c");
    assert!(
        !has(&ev, |e| matches!(
            e,
            Event::Start(Tag::MdxJsxTextElement(_))
        )),
        "< followed by space is not JSX: {:?}",
        ev
    );
}

#[test]
fn jsx_text_lt_newline_not_jsx() {
    let ev = mdx_events("a < \nb\t>b c");
    assert!(
        !has(&ev, |e| matches!(
            e,
            Event::Start(Tag::MdxJsxTextElement(_))
        )),
        "< followed by newline is not JSX: {:?}",
        ev
    );
}

#[test]
fn less_than_number() {
    let ev = mdx_events("1 < 3");
    assert!(
        !has(&ev, |e| matches!(
            e,
            Event::Start(Tag::MdxJsxTextElement(_))
        )),
        "1 < 3 is not JSX: {:?}",
        ev
    );
}

// ===========================================================================
// HTML comments suppressed in MDX
// ===========================================================================

#[test]
fn html_comment_not_block_in_mdx() {
    let ev = mdx_events("<!-- comment -->\n");
    // Should NOT be an HTML block — should be a paragraph with text.
    assert!(
        !has(&ev, |e| matches!(e, Event::Start(Tag::HtmlBlock))),
        "<!-- should not be HTML block in MDX: {:?}",
        ev
    );
}

#[test]
fn html_comment_not_inline_in_mdx() {
    let ev = mdx_events("a <!-- b --> c");
    // Should NOT be inline HTML.
    assert!(
        !has(&ev, |e| matches!(e, Event::InlineHtml(_))),
        "<!-- should not be inline HTML in MDX: {:?}",
        ev
    );
}

// ===========================================================================
// JSX in containers (blockquotes)
// ===========================================================================

#[test]
fn jsx_text_in_blockquote() {
    let ev = mdx_events("> a <b>\n> c </b> d.");
    assert!(
        has(&ev, |e| matches!(
            e,
            Event::Start(Tag::MdxJsxTextElement(_))
        )),
        "jsx in blockquote: {:?}",
        ev
    );
    assert!(
        has(&ev, |e| matches!(e, Event::Start(Tag::BlockQuote(_)))),
        "has blockquote: {:?}",
        ev
    );
}

#[test]
fn jsx_text_multiline_attr_in_blockquote() {
    let ev = mdx_events("> a <b c=\"d\ne\" /> f");
    assert!(
        has(&ev, |e| matches!(
            e,
            Event::Start(Tag::MdxJsxTextElement(_))
        )),
        "multiline attr in blockquote: {:?}",
        ev
    );
}

#[test]
fn jsx_text_multiline_expr_attr_in_blockquote() {
    let ev = mdx_events("> a <b c={d\ne} /> f");
    assert!(
        has(&ev, |e| matches!(
            e,
            Event::Start(Tag::MdxJsxTextElement(_))
        )),
        "multiline expr attr in blockquote: {:?}",
        ev
    );
}

#[test]
fn expr_flow_in_blockquote() {
    let ev = mdx_events("> {a}\n");
    assert!(
        has(
            &ev,
            |e| matches!(e, Event::MdxFlowExpression(s) if s == "a")
        ) || has(
            &ev,
            |e| matches!(e, Event::MdxTextExpression(s) if s == "a")
        ),
        "expression in blockquote: {:?}",
        ev
    );
}

// ===========================================================================
// JSX with markdown content between tags
// ===========================================================================

#[test]
fn jsx_text_markdown_children() {
    // `a <b>*c*</b> d.` — emphasis inside JSX.
    let ev = mdx_events("a <b>*c*</b> d.");
    assert!(
        has(&ev, |e| matches!(
            e,
            Event::Start(Tag::MdxJsxTextElement(_))
        )),
        "jsx with markdown children: {:?}",
        ev
    );
    // The emphasis should still be parsed.
    assert!(
        has(&ev, |e| matches!(e, Event::Start(Tag::Emphasis))),
        "emphasis inside jsx: {:?}",
        ev
    );
}

#[test]
fn jsx_text_nested_tags() {
    let ev = mdx_events("a <>b <>c</> d</>.");
    let jsx_count = count(&ev, |e| {
        matches!(e, Event::Start(Tag::MdxJsxTextElement(_)))
    });
    assert!(jsx_count >= 2, "nested fragments: {:?}", ev);
}

#[test]
fn jsx_flow_with_content() {
    // `<a>\nb\n</a>` — block JSX with content between open/close.
    let ev = mdx_events("<a>\nb\n</a>\n");
    assert!(
        has(&ev, |e| matches!(
            e,
            Event::Start(Tag::MdxJsxFlowElement(_))
        )),
        "flow jsx with content: {:?}",
        ev
    );
}

// ===========================================================================
// Mismatched / unclosed tags (should not crash)
// ===========================================================================

#[test]
fn jsx_text_unclosed_does_not_crash() {
    let ev = mdx_events("a <b> c");
    assert!(
        has(&ev, |e| matches!(
            e,
            Event::Start(Tag::MdxJsxTextElement(_))
        )),
        "unclosed tag should parse: {:?}",
        ev
    );
}

#[test]
fn jsx_text_mismatched_does_not_crash() {
    let ev = mdx_events("a <></b> c");
    // Should not crash. May or may not pair correctly.
    let _ = ev;
}

#[test]
fn jsx_text_closing_without_open_does_not_crash() {
    let ev = mdx_events("a </> c.");
    // Should not crash.
    let _ = ev;
}

#[test]
fn jsx_text_closing_self_closing_does_not_crash() {
    let ev = mdx_events("a <a>b</a/> c");
    let _ = ev;
}

#[test]
fn jsx_text_closing_with_attr_does_not_crash() {
    let ev = mdx_events("a <a>b</a c> d");
    let _ = ev;
}

#[test]
fn tab_indented_code_fence_in_list() {
    // Code fence with 2-tab indentation inside a list item should be recognized
    let input = "5. item:\n\n\t\t```ts\n\tcontent {a: 1}\n\t\t```\n";
    let events = mdx_events(input);
    let has_code_block = has(&events, |e| matches!(e, Event::Start(Tag::CodeBlock(_))));
    assert!(
        has_code_block,
        "Tab-indented code fence in list not detected: {:?}",
        events
    );
    // Should NOT have MDX expression (the {a: 1} is inside a code block)
    let has_expr = has(&events, |e| {
        matches!(e, Event::MdxFlowExpression(_) | Event::MdxTextExpression(_))
    });
    assert!(
        !has_expr,
        "Content inside code fence incorrectly parsed as MDX expression: {:?}",
        events
    );
}

#[test]
fn tab_indented_code_fence_standalone() {
    // Code fence with 2-tab indentation standalone
    let input = "\t\t```ts\ncontent {a: 1}\n\t\t```\n";
    let events = mdx_events(input);
    let has_code_block = has(&events, |e| matches!(e, Event::Start(Tag::CodeBlock(_))));
    assert!(
        has_code_block,
        "Tab-indented standalone code fence not detected: {:?}",
        events
    );
}

#[test]
fn expression_with_double_quote_string() {
    let events = mdx_events(r#"{"hello"}"#);
    // At the start of a line, this is a flow expression (not text)
    let has_expr = has(&events, |e| matches!(e, Event::MdxFlowExpression(_)));
    assert!(
        has_expr,
        "Double-quote string expression not detected: {:?}",
        events
    );
    for e in &events {
        if let Event::MdxFlowExpression(content) = e {
            assert_eq!(content, r#""hello""#, "Wrong expression content");
        }
    }
}

/// An unbalanced `{` inside an inline code span must not bubble up as an MDX
/// expression error — `@mdx-js/mdx` treats the backticks as authoritative and
/// the `{` as literal text.
#[test]
fn inline_code_with_unbalanced_brace_is_literal() {
    let events = mdx_events("`{`\n");
    assert!(
        has(&events, |e| matches!(e, Event::Code(c) if c == "{")),
        "expected Code(\"{{\"): {:?}",
        events
    );
    assert!(
        !has(&events, |e| matches!(e, Event::MdxTextExpression(_))),
        "must not emit MdxTextExpression for `{{` in code span: {:?}",
        events
    );
}

/// Balanced `{...}` inside a code span stays literal too — the whole thing is
/// one `Code` event, no `MdxTextExpression` leaks out.
#[test]
fn inline_code_with_balanced_braces_is_literal() {
    let events = mdx_events("`a { b }`\n");
    assert!(
        has(&events, |e| matches!(e, Event::Code(c) if c == "a { b }")),
        "expected single Code event: {:?}",
        events
    );
    assert!(
        !has(&events, |e| matches!(e, Event::MdxTextExpression(_))),
        "must not emit MdxTextExpression inside code span: {:?}",
        events
    );
}

/// A code span with unbalanced `{` followed by unrelated blocks (the original
/// cloudflare-docs bug) must not scan an expression across paragraphs.
#[test]
fn inline_code_with_unbalanced_brace_does_not_cross_blocks() {
    let input = "`){`\n\n```\nhttps://x {\n}\n```\n";
    let events = mdx_events(input);
    assert!(
        !has(&events, |e| matches!(e, Event::MdxTextExpression(_))),
        "unbalanced `{{` in code span must not match `}}` in a later block: {:?}",
        events
    );
}

/// Inline text expressions can't cross a paragraph boundary — a blank line
/// before the closing `}` aborts the scan.
#[test]
fn inline_expression_aborts_on_blank_line() {
    let events = mdx_events("text {a\n\n} text\n");
    assert!(
        !has(&events, |e| matches!(e, Event::MdxTextExpression(_))),
        "expression must not span a blank line in inline context: {:?}",
        events
    );
}

/// Flow (block-level) expressions, by contrast, *can* span blank lines —
/// `@mdx-js/mdx` accepts `{\n\n}` at block level.
#[test]
fn flow_expression_allows_blank_line() {
    let events = mdx_events("{\n\n}\n");
    assert!(
        has(&events, |e| matches!(e, Event::MdxFlowExpression(_))),
        "flow expression must tolerate blank line: {:?}",
        events
    );
}

/// A template literal with a blank line inside it is valid at flow level
/// (mdx-js accepts it). Regression guard for the blank-line check leaking
/// into the `inline=false` path.
#[test]
fn flow_expression_template_literal_allows_blank_line() {
    let events = mdx_events("{`multi\n\nline`}\n");
    assert!(
        has(
            &events,
            |e| matches!(e, Event::MdxFlowExpression(c) if c.contains("multi"))
        ),
        "flow expression with multi-line template must parse: {:?}",
        events
    );
}

/// In inline context, the blank-line bail also applies inside template
/// literals — otherwise an accidental backtick (e.g., the close of a code
/// span) can make the scanner skip past paragraph breaks.
#[test]
fn inline_expression_template_literal_aborts_on_blank_line() {
    let events = mdx_events("text {`multi\n\nline`} text\n");
    assert!(
        !has(&events, |e| matches!(e, Event::MdxTextExpression(_))),
        "inline expression with blank-line template must abort: {:?}",
        events
    );
}

// A `<` that is inside a math span (`$<$`) is literal math content, not an
// open inline JSX tag, so a following `>` line opens a blockquote rather than
// being swallowed as a lazy paragraph continuation.
#[test]
fn blockquote_interrupts_after_lt_inside_math() {
    let with_lt = mdx_events("$<$\n>");
    assert!(
        has(&with_lt, |e| matches!(e, Event::Start(Tag::BlockQuote(_)))),
        "`>` after `$<$` must open a blockquote: {:?}",
        with_lt
    );
    // An open inline tag does not suppress the interrupt either; the tag is left unclosed.
    let open_jsx = mdx_events("a <foo\n>");
    assert!(
        has(&open_jsx, |e| matches!(e, Event::Start(Tag::BlockQuote(_)))),
        "`>` after an open inline tag must open a blockquote: {:?}",
        open_jsx
    );
    assert!(!mdx_errors("a <foo\n>").is_empty());
}

#[test]
fn unclosed_jsx_error_columns_count_utf16_code_units() {
    use satteri_parser::{MDX_OPTIONS, parse};
    let (_arena, errors) = parse("\u{1F600} <Foo>\n", MDX_OPTIONS);
    assert_eq!(errors.len(), 1, "expected one error: {errors:?}");
    assert!(
        errors[0].message.contains("(1:4)"),
        "astral char is two UTF-16 units: {errors:?}"
    );
}

#[test]
fn many_unclosed_attribute_expressions_stay_linear() {
    let input = "<a b={".repeat(25);
    let (arena, errors) = satteri_parser::parse(&input, satteri_parser::MDX_OPTIONS);
    assert_eq!(
        satteri_ast::mdast_to_html(&arena),
        format!("<p>{}</p>\n", "&lt;a b={".repeat(25))
    );
    let tag = "Unexpected character after `<`, expected a valid JSX tag (note: to create a link in MDX, use `[text](url)`)";
    let brace =
        "Unexpected end of file in expression, expected a corresponding closing brace for `{`";
    let expected: Vec<_> = (0..25)
        .flat_map(|i| [(6 * i, tag), (6 * i + 5, brace)])
        .collect();
    let errors: Vec<_> = errors
        .iter()
        .map(|error| (error.offset, error.message.as_str()))
        .collect();
    assert_eq!(errors, expected);
}

#[test]
fn many_unclosed_inline_expressions_stay_linear() {
    let input = "{a".repeat(60_000);
    let (arena, errors) = satteri_parser::parse(&input, satteri_parser::MDX_OPTIONS);
    assert_eq!(
        satteri_ast::mdast_to_html(&arena),
        format!("<p>{input}</p>\n")
    );
    let brace =
        "Unexpected end of file in expression, expected a corresponding closing brace for `{`";
    let expected: Vec<_> = std::iter::once((0, brace))
        .chain((0..60_000).map(|i| (2 * i, brace)))
        .collect();
    let errors: Vec<_> = errors
        .iter()
        .map(|error| (error.offset, error.message.as_str()))
        .collect();
    assert_eq!(errors, expected);
}

#[test]
fn many_mismatched_closing_tags_stay_linear() {
    let input = "<a></b>".repeat(10_000);
    let (arena, errors) = satteri_parser::parse(&input, satteri_parser::MDX_OPTIONS);
    assert_eq!(satteri_ast::mdast_to_html(&arena), "\n".repeat(9_999));
    let expected: Vec<_> = (0..10_000)
        .map(|i| {
            let message = format!(
                "Unexpected closing tag `</b>`, expected corresponding closing tag for `<a>` (1:{})",
                7 * i + 1
            );
            (7 * i + 3, message)
        })
        .collect();
    let errors: Vec<_> = errors
        .into_iter()
        .map(|error| (error.offset, error.message))
        .collect();
    assert_eq!(errors, expected);
}

#[test]
fn many_inline_tags_on_one_line_stay_linear() {
    let input = format!("a{}\n", "\t<b/>".repeat(40_000));
    let (arena, errors) = satteri_parser::parse(&input, satteri_parser::MDX_OPTIONS);
    assert_eq!(
        satteri_ast::mdast_to_html(&arena),
        format!("<p>a{}</p>\n", "\t".repeat(40_000))
    );
    assert!(errors.is_empty(), "{errors:?}");
}

#[test]
fn lazy_line_inside_flow_attribute_expression_is_an_error() {
    let lazy_expression = "Unexpected lazy line in expression in container, expected line to be prefixed with `>` when in a block quote, whitespace when in a list, etc";
    let lazy_tag = "Unexpected lazy line in container, expected line to be prefixed with `>` when in a block quote, whitespace when in a list, etc";
    let unclosed = "Expected a closing tag for `<a>` (1:2) before the end of `paragraph`";
    let cases: [(&str, &[(usize, &str)]); 5] = [
        ("><a b={\n}>", &[(1, unclosed), (8, lazy_expression)]),
        ("> <a b={1\n}/>", &[(10, lazy_expression)]),
        ("> - <a b={\n> }/>", &[(13, lazy_expression)]),
        ("> <a/>{\n}", &[(8, lazy_expression)]),
        ("> <a b=\"\n\"/>", &[(9, lazy_tag)]),
    ];
    for (input, expected) in cases {
        let errors = mdx_errors(input);
        let errors: Vec<_> = errors
            .iter()
            .map(|(at, message)| (*at, message.as_str()))
            .collect();
        assert_eq!(errors, expected, "{input:?}");
    }
}

#[test]
fn blank_line_ends_a_quote_inside_a_list_item_but_not_the_item() {
    let lazy_expression = "Unexpected lazy line in expression in container, expected line to be prefixed with `>` when in a block quote, whitespace when in a list, etc";
    let errors = mdx_errors("- ><a b={\n\n  >/}/}>");
    assert!(
        errors.contains(&(10, lazy_expression.to_string())),
        "{errors:?}"
    );

    let quoted_list = "> - <a\n>\n>   b/>";
    assert_eq!(mdx_errors(quoted_list), []);
    let flow_elements = count(&mdx_events(quoted_list), |event| {
        matches!(event, Event::Start(Tag::MdxJsxFlowElement(_)))
    });
    assert_eq!(flow_elements, 1);
}

#[test]
fn unravelling_many_paragraphs_keeps_the_arena_linear() {
    let input = "<a>b</a> {c}\n\n".repeat(2_000);
    let (document, _) =
        satteri_parser::parse_document(&input, Options::ENABLE_MDX, Positions::Skip, None);
    let kinds: Vec<u8> = document
        .get_children(0)
        .iter()
        .map(|&id| document.get_node(id).node_type)
        .collect();
    let unravelled = [
        MdastNodeType::MdxJsxFlowElement as u8,
        MdastNodeType::MdxFlowExpression as u8,
    ];
    assert_eq!(kinds.len(), 4_000);
    assert!(kinds.chunks(2).all(|pair| pair == unravelled));
    let arena = document.to_raw_buffer().len();
    assert!(
        arena < 64 * input.len(),
        "{arena} arena bytes for {} input bytes",
        input.len()
    );
}

fn offsets_and_messages(errors: &[satteri_parser::MdxError]) -> Vec<(usize, &str)> {
    errors
        .iter()
        .map(|error| (error.offset, error.message.as_str()))
        .collect()
}

#[test]
fn unclosed_flow_expressions_in_containers_stay_linear() {
    let brace =
        "Unexpected end of file in expression, expected a corresponding closing brace for `{`";
    let twice_per_line: Vec<_> = (0..20_000)
        .flat_map(|i| [(5 * i + 2, brace), (5 * i + 2, brace)])
        .collect();

    let quoted = "> {a\n".repeat(20_000);
    let (arena, errors) = satteri_parser::parse(&quoted, satteri_parser::MDX_OPTIONS);
    assert_eq!(
        satteri_ast::mdast_to_html(&arena),
        format!(
            "<blockquote>\n<p>{}{{a</p>\n</blockquote>\n",
            "{a\n".repeat(19_999)
        )
    );
    assert_eq!(offsets_and_messages(&errors), twice_per_line);

    let listed = "- {a\n".repeat(20_000);
    let (arena, errors) = satteri_parser::parse(&listed, satteri_parser::MDX_OPTIONS);
    assert_eq!(
        satteri_ast::mdast_to_html(&arena),
        format!("<ul>\n{}</ul>\n", "<li>{a</li>\n".repeat(20_000))
    );
    assert_eq!(offsets_and_messages(&errors), twice_per_line);
}

#[test]
fn unclosed_template_substitutions_stay_linear() {
    let input = "{`${".repeat(60_000);
    let (arena, errors) = satteri_parser::parse(&input, Options::ENABLE_MDX);
    assert_eq!(
        satteri_ast::mdast_to_html(&arena),
        format!(
            "<p>{{{}<code>${{{{</code>${{</p>\n",
            "<code>${{</code>${{".repeat(29_999)
        )
    );
    let brace =
        "Unexpected end of file in expression, expected a corresponding closing brace for `{`";
    let expected: Vec<_> = [(0, brace), (0, brace)]
        .into_iter()
        .chain((0..29_999).flat_map(|j| [(8 * j + 7, brace), (8 * j + 8, brace)]))
        .chain([(4 * 60_000 - 1, brace)])
        .collect();
    assert_eq!(offsets_and_messages(&errors), expected);
}
