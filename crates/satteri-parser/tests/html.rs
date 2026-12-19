use satteri_parser::Options;

fn parse_to_html(input: &str) -> String {
    let (arena, _) = satteri_parser::parse(input, Options::empty());
    satteri_ast::mdast_to_html(&arena)
}

fn parse_to_html_ext(input: &str, opts: Options) -> String {
    let (arena, _) = satteri_parser::parse(input, opts);
    satteri_ast::mdast_to_html(&arena)
}

#[test]
fn wikilinks_and_embeds_nest_like_links_and_images() {
    let opts = Options::ENABLE_WIKILINKS;
    for (wiki, plain) in [
        ("[f![[a]]oo](/uri)", "[f![a](a)oo](/uri)"),
        ("![![[a]]foo](<url>)", "![![a](a)foo](<url>)"),
        (
            "[link ![[a]]bar][ref]\n\n[ref]: /uri",
            "[link ![a](a)bar][ref]\n\n[ref]: /uri",
        ),
        ("![foo [[a|b]]](/u)", "![foo [b](a)](/u)"),
        ("[x [[a]] y](/u)", "[x [a](a) y](/u)"),
    ] {
        assert_eq!(
            parse_to_html_ext(wiki, opts),
            parse_to_html_ext(plain, opts),
            "{wiki:?}"
        );
    }
}

#[test]
fn attribute_blocks_read_quotes_dashes_and_colons_as_written() {
    let opts =
        Options::ENABLE_ATTRIBUTES | Options::ENABLE_SMART_PUNCTUATION | Options::ENABLE_DIRECTIVE;
    for (input, expected) in [
        (
            r#"![x](a.png){style="float:left; margin:0 1rem"}"#,
            "<p><img src=\"a.png\" alt=\"x\" style=\"float:left; margin:0 1rem\"></p>\n",
        ),
        (
            "![x](a.png)\n{style=\"float:right\"}",
            "<p style=\"float:right\"><img src=\"a.png\" alt=\"x\"></p>\n",
        ),
        (
            r#"It's "quoted" text.{style="color:red; margin:0"}"#,
            "<p style=\"color:red; margin:0\">It’s “quoted” text.</p>\n",
        ),
        (
            r#"Text...{title="a -- b..."}"#,
            "<p title=\"a -- b...\">Text…</p>\n",
        ),
        (
            r#"Text :abbr[HTML] more {title="a:b"}"#,
            "<p title=\"a:b\">Text  more</p>\n",
        ),
    ] {
        assert_eq!(parse_to_html_ext(input, opts), expected, "{input:?}");
    }
}

#[test]
fn reference_expansion_is_capped_by_the_input_size() {
    let long = format!(
        "[r]: /{}\n\n{}\n",
        "a".repeat(20_000),
        "[x][r] ".repeat(2_000)
    );
    let html = parse_to_html(&long);
    assert_eq!(html.matches("<a href=").count(), 5);
    assert!(html.len() < 2 * 100_000 + long.len());

    let short = format!("[r]: /u\n\n{}\n", "[x][r] ".repeat(20_000));
    assert_eq!(parse_to_html(&short).matches("<a href=").count(), 20_000);
}

#[test]
fn ordered_list_after_indented_code_block_preserves_start_number() {
    let input = "    x\n\n2. a\n";
    let expected = "<pre><code>x\n</code></pre>\n<ol start=\"2\">\n<li>a</li>\n</ol>\n";

    assert_eq!(expected, parse_to_html(input));
}

#[test]
fn html_test_1() {
    let original = r##"Little header

<script type="text/js">
function some_func() {
console.log("teeeest");
}

function another_func() {
console.log("fooooo");
}
</script>"##;
    let expected = r##"<p>Little header</p>
<script type="text/js">
function some_func() {
console.log("teeeest");
}

function another_func() {
console.log("fooooo");
}
</script>
"##;

    assert_eq!(expected, parse_to_html(original));
}

#[test]
fn html_test_2() {
    let original = r##"Little header

<script
type="text/js">
function some_func() {
console.log("teeeest");
}

function another_func() {
console.log("fooooo");
}
</script>"##;
    let expected = r##"<p>Little header</p>
<script
type="text/js">
function some_func() {
console.log("teeeest");
}

function another_func() {
console.log("fooooo");
}
</script>
"##;

    assert_eq!(expected, parse_to_html(original));
}

#[test]
fn html_test_3() {
    let original = r##"Little header

<?
<div></div>
<p>Useless</p>
?>"##;
    let expected = r##"<p>Little header</p>
<?
<div></div>
<p>Useless</p>
?>
"##;

    assert_eq!(expected, parse_to_html(original));
}

#[test]
fn html_test_4() {
    let original = r##"Little header

<!--
<div></div>
<p>Useless</p>
-->"##;
    let expected = r##"<p>Little header</p>
<!--
<div></div>
<p>Useless</p>
-->
"##;

    assert_eq!(expected, parse_to_html(original));
}

#[test]
fn html_test_5() {
    let original = r##"Little header

<![CDATA[
<div></div>
<p>Useless</p>
]]>"##;
    let expected = r##"<p>Little header</p>
<![CDATA[
<div></div>
<p>Useless</p>
]]>
"##;

    assert_eq!(expected, parse_to_html(original));
}

#[test]
fn html_test_6() {
    let original = r##"Little header

<!X
Some things are here...
>"##;
    let expected = r##"<p>Little header</p>
<!X
Some things are here...
>
"##;

    assert_eq!(expected, parse_to_html(original));
}

#[test]
fn html_test_7() {
    let original = r##"Little header
-----------

<script>
function some_func() {
console.log("teeeest");
}

function another_func() {
console.log("fooooo");
}
</script>"##;
    let expected = r##"<h2>Little header</h2>
<script>
function some_func() {
console.log("teeeest");
}

function another_func() {
console.log("fooooo");
}
</script>
"##;

    assert_eq!(expected, parse_to_html(original));
}

#[test]
fn html_test_8() {
    let original = "A | B\n---|---\nfoo | bar";
    let expected = "<table>\n<thead>\n<tr>\n<th>A</th>\n<th>B</th>\n</tr>\n</thead>\n<tbody>\n<tr>\n<td>foo</td>\n<td>bar</td>\n</tr>\n</tbody>\n</table>\n";

    let mut opts = Options::empty();
    opts.insert(Options::ENABLE_TABLES);
    assert_eq!(expected, parse_to_html_ext(original, opts));
}

#[test]
fn html_test_9() {
    let original = "---";
    let expected = "<hr>\n";
    assert_eq!(expected, parse_to_html(original));
}

#[test]
fn html_test_10() {
    let original = "* * *";
    let expected = "<hr>\n";
    assert_eq!(expected, parse_to_html(original));
}

#[test]
fn html_test_11() {
    let original = "hi ~~no~~";
    let expected = "<p>hi ~~no~~</p>\n";
    assert_eq!(expected, parse_to_html(original));
}

#[test]
fn newline_in_code() {
    let originals = ["`\n `x", "` \n`x"];
    let expected = "<p><code>  </code>x</p>\n";

    for original in originals {
        assert_eq!(expected, parse_to_html(original));
    }
}

#[test]
fn newline_start_end_of_code() {
    let original = "`\nx\n`x";
    let expected = "<p><code>x</code>x</p>\n";
    assert_eq!(expected, parse_to_html(original));
}

#[test]
fn trim_space_and_tab_at_end_of_paragraph() {
    let original = "one\ntwo \t";
    let expected = "<p>one\ntwo</p>\n";
    assert_eq!(expected, parse_to_html(original));
}

#[test]
fn newline_within_code() {
    let originals = ["`\nx \ny\n`x", "`x \ny`x", "`x\n y`x"];
    let expected = "<p><code>x  y</code>x</p>\n";

    for original in originals {
        assert_eq!(expected, parse_to_html(original));
    }
}

#[test]
fn trim_space_tab_nl_at_end_of_paragraph() {
    let original = "one\ntwo \t\n";
    let expected = "<p>one\ntwo</p>\n";
    assert_eq!(expected, parse_to_html(original));
}

#[test]
fn trim_space_nl_at_end_of_paragraph() {
    let original = "one\ntwo \n";
    let expected = "<p>one\ntwo</p>\n";
    assert_eq!(expected, parse_to_html(original));
}

#[test]
fn trim_space_before_soft_break() {
    let original = "one \ntwo";
    let expected = "<p>one\ntwo</p>\n";
    assert_eq!(expected, parse_to_html(original));
}

#[test]
fn issue_819() {
    let original = [
        "# \\",
        "# \\\n",
        "# \\\n\n",
        "# \\\r\n",
        "# \\\r\n\r\n",
        "# \\\n\r\n",
        "# \\\r\n\n",
    ];
    let expected = "<h1>\\</h1>";

    for orig in original {
        let s = parse_to_html(orig);
        assert_eq!(expected, s.trim_end_matches('\n'));
    }

    for orig in original {
        let mut opts = Options::empty();
        opts.insert(Options::ENABLE_HEADING_ATTRIBUTES);
        let s = parse_to_html_ext(orig, opts);
        assert_eq!(expected, s.trim_end_matches('\n'));
    }
}

fn parse_to_html_with_heading_attrs(input: &str) -> String {
    let mut opts = Options::empty();
    opts.insert(Options::ENABLE_HEADING_ATTRIBUTES);
    parse_to_html_ext(input, opts)
}

#[test]
fn heading_attributes_emit_id_and_class() {
    let original = "## Heading {#explicit .custom}";
    let expected = "<h2 id=\"explicit\" class=\"custom\">Heading</h2>\n";
    assert_eq!(expected, parse_to_html_with_heading_attrs(original));
}

#[test]
fn heading_attributes_emit_multiple_classes() {
    let original = "# Title {.a .b}";
    let expected = "<h1 class=\"a b\">Title</h1>\n";
    assert_eq!(expected, parse_to_html_with_heading_attrs(original));
}

#[test]
fn heading_attributes_emit_custom_attributes() {
    let original = "### Note {#n data-key=value flag}";
    let expected = "<h3 id=\"n\" data-key=\"value\" flag=\"\">Note</h3>\n";
    assert_eq!(expected, parse_to_html_with_heading_attrs(original));
}

#[test]
fn heading_attributes_merge_shorthand_and_explicit() {
    let original = "## Heading {.c1 #x class=c2 id=y}";
    let expected = "<h2 class=\"c1 c2\" id=\"y\">Heading</h2>\n";
    assert_eq!(expected, parse_to_html_with_heading_attrs(original));
}

#[test]
fn heading_attributes_quoted_values_keep_spaces() {
    let original = "## Heading {data-x=\"quoted value\" title='also spaced'}";
    let expected = "<h2 data-x=\"quoted value\" title=\"also spaced\">Heading</h2>\n";
    assert_eq!(expected, parse_to_html_with_heading_attrs(original));
}

#[test]
fn heading_attributes_disabled_keeps_literal_text() {
    let original = "## Heading {#explicit .custom}";
    let expected = "<h2>Heading {#explicit .custom}</h2>\n";
    assert_eq!(expected, parse_to_html(original));
}

#[test]
fn tilde_never_opens_emphasis_without_strikethrough() {
    assert_eq!("<p>a*~*</p>\n", parse_to_html("a*~*"));
    assert_eq!("<p>a*~x~*</p>\n", parse_to_html("a*~x~*"));
    assert_eq!("<p>a**~**</p>\n", parse_to_html("a**~**"));
}

#[test]
fn tilde_opens_emphasis_with_strikethrough() {
    assert_eq!(
        "<p>a<em>~</em></p>\n",
        parse_to_html_ext("a*~*", Options::ENABLE_STRIKETHROUGH)
    );
    assert_eq!(
        "<p>a<em><del>x</del></em></p>\n",
        parse_to_html_ext("a*~x~*", Options::ENABLE_STRIKETHROUGH)
    );
    assert_eq!(
        "<p>a<em><del>x</del></em></p>\n",
        parse_to_html_ext("a*~~x~~*", Options::ENABLE_STRIKETHROUGH)
    );
}

#[test]
fn subscript_and_superscript_leave_an_intraword_star_run_closed() {
    assert_eq!(
        "<p>a*<sub>x</sub>*</p>\n",
        parse_to_html_ext("a*~x~*", Options::ENABLE_SUBSCRIPT)
    );
    assert_eq!(
        "<p>a*<sup>x</sup>*</p>\n",
        parse_to_html_ext("a*^x^*", Options::ENABLE_SUPERSCRIPT)
    );
    assert_eq!(
        "<p><em><sub>x</sub></em></p>\n",
        parse_to_html_ext("*~x~*", Options::ENABLE_SUBSCRIPT)
    );
    assert_eq!(
        "<p><em><sup>x</sup></em></p>\n",
        parse_to_html_ext("*^x^*", Options::ENABLE_SUPERSCRIPT)
    );
    assert_eq!(
        "<p>H<sub>2</sub>O</p>\n",
        parse_to_html_ext("H~2~O", Options::ENABLE_SUBSCRIPT)
    );
}

#[test]
fn an_inert_tilde_run_does_not_open_emphasis_under_subscript() {
    assert_eq!(
        "<p>a*~~x~~*</p>\n",
        parse_to_html_ext("a*~~x~~*", Options::ENABLE_SUBSCRIPT)
    );
    assert_eq!(
        "<p>a~~x~~b</p>\n",
        parse_to_html_ext("a~~x~~b", Options::ENABLE_SUBSCRIPT)
    );
}

#[test]
fn links_after_many_unclosed_brackets_stay_linear() {
    let n = 50_000;
    assert_eq!(
        format!(
            "<p>{}{}</p>\n",
            "[".repeat(n),
            "<a href=\"b\">a</a>".repeat(n)
        ),
        parse_to_html(&format!("{}{}", "[".repeat(n), "[a](b)".repeat(n)))
    );
    assert_eq!(
        format!("<p>{}</p>\n", "![<a href=\"\"></a>".repeat(n)),
        parse_to_html(&"![[]()".repeat(n))
    );
}

#[test]
fn wikilinks_after_many_unclosed_brackets_stay_linear() {
    let n = 50_000;
    assert_eq!(
        format!(
            "<p>{}{}</p>\n",
            "[".repeat(n),
            "<a href=\"a\">b</a>".repeat(n)
        ),
        parse_to_html_ext(
            &format!("{}{}", "[".repeat(n), "[[a|b]]".repeat(n)),
            Options::ENABLE_WIKILINKS
        )
    );
}

#[test]
fn underscore_closers_over_asterisk_openers_stay_linear() {
    let run = "*a_ ".repeat(40_000);
    assert_eq!(format!("<p>{}</p>\n", run.trim_end()), parse_to_html(&run));
}

#[test]
fn tilde_and_caret_closers_of_another_run_length_stay_linear() {
    let n = 30_000;
    for (c, options) in [
        ('~', Options::ENABLE_STRIKETHROUGH),
        ('~', Options::ENABLE_SUBSCRIPT),
        ('^', Options::ENABLE_SUPERSCRIPT),
    ] {
        let input = format!("{c}a ").repeat(n) + &format!("a{c}{c} ").repeat(n);
        assert_eq!(
            format!("<p>{}</p>\n", input.trim_end()),
            parse_to_html_ext(&input, options)
        );
    }
}

#[test]
fn backtick_runs_of_distinct_lengths_stay_linear() {
    let input: String = (1..1100).map(|n| format!("e{}", "`".repeat(n))).collect();
    assert_eq!(format!("<p>{input}</p>\n"), parse_to_html(&input));
}

#[test]
fn dollar_runs_of_distinct_lengths_stay_linear() {
    let input: String = (1..1100).map(|n| format!("e{}", "$".repeat(n))).collect();
    assert_eq!(
        format!("<p>{input}</p>\n"),
        parse_to_html_ext(&input, Options::ENABLE_MATH)
    );
}

#[test]
fn many_unclosed_parenthesized_titles_stay_linear() {
    let unclosed = "[a](x (".repeat(4000);
    assert_eq!(
        format!("<p>{unclosed}</p>\n<p><a href=\"y\" title=\"t\">b</a></p>\n"),
        parse_to_html(&format!("{unclosed}\n\n[b](y (t))\n"))
    );
}

#[test]
fn many_consecutive_reference_definitions_stay_linear() {
    let definitions = "[a]: u\n".repeat(100_000);
    assert_eq!(
        "<p><a href=\"u\">a</a></p>\n",
        parse_to_html(&format!("{definitions}[a]\n"))
    );
}

#[test]
fn list_markers_nested_on_one_line_stay_linear() {
    let depth = 40_000;
    let expected = format!(
        "{}<ul>\n<li>a</li>\n</ul>\n{}",
        "<ul>\n<li>\n".repeat(depth - 1),
        "</li>\n</ul>\n".repeat(depth - 1)
    );
    for marker in ["- ", "-\t"] {
        assert_eq!(
            expected,
            parse_to_html(&format!("{}a", marker.repeat(depth))),
            "{marker:?}"
        );
    }
}

#[test]
fn long_attribute_chains_stay_linear() {
    let blocks = 10_000;
    assert_eq!(
        format!("<p class=\"a\">a{}</p>\n", "{.a}".repeat(blocks - 1)),
        parse_to_html_ext(
            &format!("a{}", "{.a}".repeat(blocks)),
            Options::ENABLE_ATTRIBUTES
        )
    );
}

#[test]
fn attribute_blocks_with_many_keys_stay_linear() {
    let keys = 30_000;
    let names: String = (0..keys).map(|i| format!(" k{i}")).collect();
    let properties: String = (1..keys).map(|i| format!(",\"k{i}\":\"\"")).collect();
    let data = |input: &str, depth: usize| {
        let (arena, _) = satteri_parser::parse(input, Options::ENABLE_ATTRIBUTES);
        let mut node = 0;
        for _ in 0..depth {
            node = arena.get_children(node)[0];
        }
        String::from_utf8(arena.get_node_data(node).unwrap().to_vec()).unwrap()
    };
    assert_eq!(
        format!(
            "{{\"hProperties\":{{\"id\":\"y\",\"className\":[\"c\",\"d\"],\"k0\":\"v\"{properties}}}}}"
        ),
        data(&format!("a {{#x .c{names} k0=v #y .d}}"), 1)
    );
    let blocks: String = (0..keys).map(|i| format!("{{k{i}}}")).collect();
    assert_eq!(
        format!("{{\"hProperties\":{{\"k0\":\"v\"{properties}}}}}"),
        data(&format!("*a*{blocks}{{k0=v}}"), 2)
    );
}

#[test]
fn wikilinks_never_cross_the_links_and_images_around_or_inside_them() {
    let opts = Options::ENABLE_WIKILINKS | Options::ENABLE_ATTRIBUTES;
    for (input, expected) in [
        ("[![[]o]b]()]]", "<p><a href=\"\">![[]o]b</a>]]</p>\n"),
        (
            "![x [[]o]b](u)]]",
            "<p><img src=\"u\" alt=\"x [[]o]b\">]]</p>\n",
        ),
        ("[[]|a]![b[]]]()", "<p><a href=\"%5D\">a]![b[</a>]()</p>\n"),
    ] {
        assert_eq!(parse_to_html_ext(input, opts), expected, "{input:?}");
    }
}

#[test]
fn table_rows_with_many_attribute_blocks_stay_linear() {
    let n = 10_000;
    let source = format!(
        "|{}\n|{}\n|{}\n",
        " h |".repeat(n),
        "-|".repeat(n),
        " :d a{.c} |".repeat(n)
    );
    let opts = Options::ENABLE_TABLES | Options::ENABLE_ATTRIBUTES | Options::ENABLE_TEXT_DIRECTIVE;
    assert_eq!(
        parse_to_html_ext(&source, opts),
        format!(
            "<table>\n<thead>\n<tr>\n{}</tr>\n</thead>\n<tbody>\n<tr>\n{}</tr>\n</tbody>\n</table>\n",
            "<th>h</th>\n".repeat(n),
            "<td class=\"c\"> a</td>\n".repeat(n)
        )
    );
}
