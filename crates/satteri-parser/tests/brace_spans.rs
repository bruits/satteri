use satteri_ast::mdast::{MdastNodeType, decode_string_ref_data};
use satteri_parser::{Options, parse};

const BRACES: Options = Options::ENABLE_BRACE_SPANS
    .union(Options::ENABLE_GFM)
    .union(Options::ENABLE_TABLES)
    .union(Options::ENABLE_MATH);

/// The values of the brace spans in `input`, in document order.
fn spans_with(input: &str, options: Options) -> Vec<String> {
    let (arena, _) = parse(input, options);
    (0..arena.len() as u32)
        .filter(|&id| arena.get_node(id).node_type == MdastNodeType::BraceSpan as u8)
        .map(|id| {
            let value = decode_string_ref_data(arena.get_type_data(id));
            arena.get_str(value).to_string()
        })
        .collect()
}

fn spans(input: &str) -> Vec<String> {
    spans_with(input, BRACES)
}

fn html_with(input: &str, options: Options) -> String {
    satteri_ast::mdast_to_html(&parse(input, options).0)
}

fn html(input: &str) -> String {
    html_with(input, BRACES)
}

const NONE: [&str; 0] = [];

#[test]
fn off_by_default() {
    assert_eq!(spans_with("{*a*}", Options::empty()), NONE);
    assert_eq!(
        html_with("{*a*}", Options::empty()),
        "<p>{<em>a</em>}</p>\n"
    );
}

#[test]
fn content_is_not_parsed_as_markdown() {
    let value = "**a** [b](c) <d> &amp; `e` $f$ http://g.com h@i.com";
    assert_eq!(spans(&format!("x {{{value}}} y")), [value]);
    assert_eq!(html("{*a* <b>}"), "<p>{*a* &lt;b&gt;}</p>\n");
}

#[test]
fn braces_nest() {
    assert_eq!(spans("{a {b {c}} d} {e}"), ["a {b {c}} d", "e"]);
    assert_eq!(spans("{}"), [""]);
}

#[test]
fn unbalanced_braces_stay_text() {
    assert_eq!(spans("{a"), NONE);
    assert_eq!(spans("a}"), NONE);
    assert_eq!(spans("{ {a} and {b {c}"), ["a", "c"]);
    assert_eq!(html("{ *a*"), "<p>{ <em>a</em></p>\n");
}

#[test]
fn backslash_escaped_braces_do_not_delimit() {
    assert_eq!(spans(r"\{a}"), NONE);
    assert_eq!(spans(r"\\{a}"), ["a"]);
    assert_eq!(spans(r"{a\}b}"), [r"a\}b"]);
    assert_eq!(spans(r"{a\{b}"), [r"a\{b"]);
    assert_eq!(spans(r"{a\}"), NONE);
    assert_eq!(spans(r"{a\\}"), [r"a\\"]);
}

#[test]
fn whichever_construct_starts_first_wins() {
    assert_eq!(spans("`{a}`"), NONE);
    assert_eq!(spans("`{` a}"), NONE);
    assert_eq!(spans("{a `}` b}"), ["a `"]);
    assert_eq!(spans("$ {a} $"), NONE);
    assert_eq!(spans("<span title=\"{a}\">"), NONE);
    assert_eq!(spans("<http://a.com/{b}>"), NONE);
    assert_eq!(spans("http://a.com/{b}"), NONE);
}

#[test]
fn spans_sit_inside_other_inline_elements() {
    assert_eq!(html("**{*}**"), "<p><strong>{*}</strong></p>\n");
    assert_eq!(html("*{a*}"), "<p>*{a*}</p>\n");
    assert_eq!(spans("[{a]b}](/u)"), ["a]b"]);
    assert_eq!(spans("{[a](/u)}"), ["[a](/u)"]);
    assert_eq!(spans("[a](/{b})"), NONE);
    assert_eq!(
        html("![{a} b](/u)"),
        "<p><img src=\"/u\" alt=\"a b\"></p>\n"
    );
}

#[test]
fn spans_cross_lines_but_not_blocks() {
    assert_eq!(spans("{a\nb}"), ["a\nb"]);
    assert_eq!(spans("> {a\n> b}"), ["a\nb"]);
    assert_eq!(spans("- {a\n  b}"), ["a\nb"]);
    assert_eq!(spans("{a\n\nb}"), NONE);
    assert_eq!(spans("{a\n- b}"), NONE);
    assert_eq!(spans("{a\n# b}"), NONE);
}

#[test]
fn headings() {
    assert_eq!(spans("# {a} b"), ["a"]);
    assert_eq!(spans("{a}\n==="), ["a"]);
    assert_eq!(spans("## T {#id}"), ["#id"]);
}

#[test]
fn table_cells_end_at_a_pipe_unless_escaped() {
    let table = "| a | b |\n|-|-|\n| {x\\|y} | {x|y} |";
    assert_eq!(spans(table), ["x|y"]);
    assert_eq!(spans(r"{x\|y}"), [r"x\|y"]);
}

#[test]
fn attributes_win_where_they_apply() {
    let options = BRACES | Options::ENABLE_ATTRIBUTES;
    assert_eq!(spans_with("*a*{.b} {c}", options), ["c"]);
    assert_eq!(spans_with("a {.b}", options), NONE);
    assert_eq!(spans_with("**a** b {.c}", options), NONE);
    assert_eq!(spans_with("{a} {.b}", options), ["a"]);
    assert_eq!(spans_with("# T {#id}", options), NONE);
    // Not an attribute block, so the braces are a span.
    assert_eq!(spans_with("*a*{b|c} d", options), ["b|c"]);
    assert_eq!(
        html_with("*a*{.b}", options),
        "<p><em class=\"b\">a</em></p>\n"
    );
}

#[test]
fn directive_labels_are_searched_on_their_own() {
    let options = BRACES | Options::ENABLE_TEXT_DIRECTIVE;
    assert_eq!(spans_with(":d[{a] {b}", options), ["b"]);
    assert_eq!(spans_with(":d[{a}]{title=c}", options), ["a"]);
}

#[cfg(feature = "mdx")]
#[test]
fn mdx_keeps_its_expressions() {
    let options = Options::ENABLE_MDX | Options::ENABLE_BRACE_SPANS;
    let (arena, errors) = parse("a {b}", options);
    assert!(errors.is_empty());
    assert!(
        (0..arena.len() as u32)
            .any(|id| { arena.get_node(id).node_type == MdastNodeType::MdxTextExpression as u8 })
    );
}

#[test]
fn many_unclosed_braces_stay_linear() {
    // Searching to the end from each `{` would take minutes at this size.
    let n = 500_000;
    assert_eq!(spans(&"{ ".repeat(n)), NONE);
    assert_eq!(spans(&format!("{}{}", "{".repeat(n), "a}")), ["a"]);
}
