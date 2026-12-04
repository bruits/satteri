use satteri_ast::hast::mdast_arena_to_hast_arena;
use satteri_ast::mdast_to_html;
use satteri_parser::{Options, parse};

const ISSUE_MARKDOWN: &str = "This is an MDX page! You can access it using `/mdx`.

## Images with Markdown syntax

![an image](https://placehold.co/600x400)

## Fenced code

```js
const a = 2;
const b = 4;
```
";

#[test]
fn source_is_the_verbatim_input() {
    let (arena, _) = parse(ISSUE_MARKDOWN, Options::empty());
    assert_eq!(arena.source(), ISSUE_MARKDOWN);
    // Unchanged values may borrow the source rather than being duplicated.
    assert_eq!(arena.source().matches("placehold.co").count(), 1);
    assert_eq!(arena.source().matches("/mdx").count(), 1);
}

#[test]
fn decoded_values_leave_the_source_unchanged() {
    let input = "![image](/?q=a&amp;b)";
    let (arena, _) = parse(input, Options::empty());
    assert_eq!(arena.source(), input);
    assert_eq!(
        mdast_to_html(&arena),
        "<p><img src=\"/?q=a&amp;b\" alt=\"image\"></p>\n"
    );
}

#[test]
fn smart_punctuation_does_not_duplicate_into_source() {
    let input = "page d'accueil\n";
    let (arena, _) = parse(input, Options::ENABLE_SMART_QUOTES);
    assert_eq!(arena.source(), input);
}

#[test]
fn a_leading_bom_is_outside_the_source_and_the_position_space() {
    let (with_bom, _) = parse("\u{feff}# h\n\ntext\n", Options::empty());
    let (without_bom, _) = parse("# h\n\ntext\n", Options::empty());
    assert_eq!(with_bom.source(), "# h\n\ntext\n");
    for id in 0..without_bom.len() as u32 {
        let (a, b) = (with_bom.get_node(id), without_bom.get_node(id));
        assert_eq!(
            (a.start_offset, a.start_line, a.start_column, a.end_offset),
            (b.start_offset, b.start_line, b.start_column, b.end_offset),
            "node {id}"
        );
    }
}

#[test]
fn nul_parses_as_the_replacement_character() {
    let input = "a\0b [g\0](h\0)\n\n```\nc\0\n```\n";
    let replaced = input.replace('\0', "\u{fffd}");
    let (with_nul, _) = parse(input, Options::empty());
    let (with_fffd, _) = parse(&replaced, Options::empty());
    assert_eq!(with_nul.source(), replaced);
    assert_eq!(mdast_to_html(&with_nul), mdast_to_html(&with_fffd));
    for id in 0..with_fffd.len() as u32 {
        let (a, b) = (with_nul.get_node(id), with_fffd.get_node(id));
        assert_eq!(
            (a.start_line, a.start_column, a.end_line, a.end_column),
            (b.start_line, b.start_column, b.end_line, b.end_column),
            "node {id}"
        );
    }
}

#[cfg(feature = "mdx")]
#[test]
fn mdx_error_offsets_after_nul_refer_to_the_input() {
    let (_, with_nul) = parse("\0\0 {a", satteri_parser::MDX_OPTIONS);
    let (_, ascii) = parse("xx {a", satteri_parser::MDX_OPTIONS);
    assert!(!ascii.is_empty());
    assert_eq!(
        with_nul.iter().map(|e| e.offset).collect::<Vec<_>>(),
        ascii.iter().map(|e| e.offset).collect::<Vec<_>>()
    );
}

#[test]
fn mdast_to_hast_conversion_preserves_the_source_boundary() {
    let (mdast, _) = parse(ISSUE_MARKDOWN, Options::empty());
    let hast = mdast_arena_to_hast_arena(&mdast);
    // HAST reuses the MDAST pool for StringRefs; its source view must still match.
    assert_eq!(hast.source(), ISSUE_MARKDOWN);
}
