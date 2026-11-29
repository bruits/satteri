//! Attribute blocks with smart punctuation and text directives enabled (issue #391).
//! A `{...}` block is read from the source, so the quotes smart punctuation would
//! curl and the `:name` text directives would match inside it are its own text.

use satteri_arena::{Arena, Mdast};
use satteri_ast::mdast::MdastNodeType;
use satteri_ast::mdast::codec::{decode_directive_attr, decode_directive_attr_count};
use satteri_pulldown_cmark::Options;

fn options() -> Options {
    Options::ENABLE_ATTRIBUTES | Options::ENABLE_SMART_PUNCTUATION | Options::ENABLE_DIRECTIVE
}

fn html(input: &str) -> String {
    let (arena, _) = satteri_pulldown_cmark::parse(input, options());
    satteri_ast::mdast_to_html(&arena)
}

/// The attributes of the only text directive in the only paragraph.
fn directive_attrs(input: &str) -> Vec<(String, String)> {
    let (arena, _): (Arena<Mdast>, _) = satteri_pulldown_cmark::parse(input, options());
    let paragraph = arena.get_children(0)[0];
    let directive = arena
        .get_children(paragraph)
        .iter()
        .copied()
        .find(|&id| arena.get_node(id).node_type == MdastNodeType::TextDirective as u8)
        .expect("expected a text directive");
    let data = arena.get_type_data(directive);
    (0..decode_directive_attr_count(data))
        .map(|i| {
            let (k, v) = decode_directive_attr(data, i);
            (arena.get_str(k).to_string(), arena.get_str(v).to_string())
        })
        .collect()
}

#[test]
fn image_block_keeps_quotes_and_colons() {
    assert_eq!(
        html(r#"![x](a.png){style="float:left; margin:0 1rem"}"#),
        "<p><img src=\"a.png\" alt=\"x\" style=\"float:left; margin:0 1rem\"></p>\n"
    );
}

#[test]
fn image_block_with_a_label_like_directive() {
    assert_eq!(
        html(r#"![x](a.png){style="shape-outside:url(a.svg)" title='a:b[c]'}"#),
        "<p><img src=\"a.png\" alt=\"x\" style=\"shape-outside:url(a.svg)\" title=\"a:b[c]\"></p>\n"
    );
}

#[test]
fn own_line_block_after_image_with_inline_block() {
    assert_eq!(
        html("![x](a.png){style=\"float:left\"}\n{.nobg}"),
        "<p class=\"nobg\"><img src=\"a.png\" alt=\"x\" style=\"float:left\"></p>\n"
    );
}

#[test]
fn own_line_block_with_quotes_and_colons() {
    assert_eq!(
        html("![x](a.png)\n{style=\"float:right; margin:4rem 0\"}"),
        "<p style=\"float:right; margin:4rem 0\"><img src=\"a.png\" alt=\"x\"></p>\n"
    );
}

#[test]
fn paragraph_end_block_keeps_quotes_and_colons() {
    assert_eq!(
        html(r#"It's "quoted" text.{style="color:#004600; margin:0"}"#),
        "<p style=\"color:#004600; margin:0\">It’s “quoted” text.</p>\n"
    );
}

#[test]
fn strong_block_keeps_quotes_and_colons() {
    assert_eq!(
        html(r#"> **Subject**{style="text-decoration:underline"}"#),
        "<blockquote>\n<p><strong style=\"text-decoration:underline\">Subject</strong></p>\n</blockquote>\n"
    );
}

#[test]
fn heading_block_keeps_quotes_and_colons() {
    assert_eq!(
        html(r#"# Title {style="color:red"}"#),
        "<h1 style=\"color:red\">Title</h1>\n"
    );
}

#[test]
fn dashes_and_ellipses_in_a_block_stay_as_written() {
    assert_eq!(
        html(r#"Text...{title="a -- b..."}"#),
        "<p title=\"a -- b...\">Text…</p>\n"
    );
}

#[test]
fn directive_keeps_its_own_attribute_block() {
    let input = r#"Text :abbr[HTML]{title="a:b"}"#;
    assert_eq!(
        directive_attrs(input),
        vec![("title".to_string(), "a:b".to_string())]
    );
    assert_eq!(html(input), "<p>Text </p>\n");
}

#[test]
fn directive_before_a_block_stays_a_directive() {
    let input = r#"Text :abbr[HTML] more {title="a:b"}"#;
    assert_eq!(directive_attrs(input), vec![]);
    assert_eq!(html(input), "<p title=\"a:b\">Text  more</p>\n");
}
