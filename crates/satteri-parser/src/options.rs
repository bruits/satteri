bitflags::bitflags! {
    /// Syntax extensions to enable on top of CommonMark.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
    pub struct Options: u32 {
        const ENABLE_TABLES = 1 << 1;
        /// GitHub-style footnotes: `[^id]` references and `[^id]: text` definitions.
        const ENABLE_FOOTNOTES = 1 << 2;
        const ENABLE_STRIKETHROUGH = 1 << 3;
        const ENABLE_TASKLISTS = 1 << 4;
        /// Curly quotes, dashes and ellipses: all of `ENABLE_SMART_QUOTES`,
        /// `ENABLE_SMART_DASHES` and `ENABLE_SMART_ELLIPSES`.
        const ENABLE_SMART_PUNCTUATION = 1 << 5;
        /// Replace straight quotes (`"`, `'`) with curly quotes.
        const ENABLE_SMART_QUOTES = 1 << 18;
        /// Replace `--` with an en dash and `---` with an em dash.
        const ENABLE_SMART_DASHES = 1 << 19;
        /// Replace `...` with an ellipsis (`…`).
        const ENABLE_SMART_ELLIPSES = 1 << 20;
        /// Trailing `{#id .class key=value}` attributes on headings.
        ///
        /// Prefer [`ENABLE_ATTRIBUTES`](Self::ENABLE_ATTRIBUTES), which implies
        /// this and reads attributes on other elements too.
        const ENABLE_HEADING_ATTRIBUTES = 1 << 6;
        /// YAML frontmatter, opened by a `---` line and closed by a `---` or `...` line.
        const ENABLE_YAML_STYLE_METADATA_BLOCKS = 1 << 7;
        /// TOML frontmatter, delimited by `+++` lines.
        const ENABLE_PLUSES_DELIMITED_METADATA_BLOCKS = 1 << 8;
        /// TeX math: all of [`ENABLE_MATH_SINGLE_DOLLAR`](Self::ENABLE_MATH_SINGLE_DOLLAR)
        /// and [`ENABLE_MATH_MULTI_DOLLAR`](Self::ENABLE_MATH_MULTI_DOLLAR).
        const ENABLE_MATH = 1 << 10;
        /// Single-dollar inline math (`$x$`).
        const ENABLE_MATH_SINGLE_DOLLAR = 1 << 22;
        /// Multi-dollar math: inline `$$x$$` and `$$` block fences.
        const ENABLE_MATH_MULTI_DOLLAR = 1 << 23;
        /// GitHub Flavored Markdown: tables, strikethrough, task lists and autolink literals.
        const ENABLE_GFM = 1 << 11;
        /// GitHub blockquote alerts (`[!NOTE]`, `[!TIP]`, `[!IMPORTANT]`, `[!WARNING]`, `[!CAUTION]`).
        const ENABLE_GITHUB_ALERTS = 1 << 21;
        /// Definition lists: a term line followed by `: definition` lines.
        const ENABLE_DEFINITION_LIST = 1 << 12;
        const ENABLE_SUPERSCRIPT = 1 << 13;
        const ENABLE_SUBSCRIPT = 1 << 14;
        /// Obsidian-style `[[wikilinks]]`.
        const ENABLE_WIKILINKS = 1 << 15;
        /// Container (`:::`), leaf (`::`) and text (`:`) directives: all of
        /// [`ENABLE_CONTAINER_DIRECTIVE`](Self::ENABLE_CONTAINER_DIRECTIVE),
        /// [`ENABLE_LEAF_DIRECTIVE`](Self::ENABLE_LEAF_DIRECTIVE) and
        /// [`ENABLE_TEXT_DIRECTIVE`](Self::ENABLE_TEXT_DIRECTIVE).
        const ENABLE_DIRECTIVE = 1 << 16;
        /// Container directives (`:::name`).
        const ENABLE_CONTAINER_DIRECTIVE = 1 << 26;
        /// Leaf directives (`::name`).
        const ENABLE_LEAF_DIRECTIVE = 1 << 27;
        /// Text directives (`:name`).
        const ENABLE_TEXT_DIRECTIVE = 1 << 28;
        /// MDX: JSX elements, expressions, and ESM `import`/`export`.
        const ENABLE_MDX = 1 << 17;
        /// `{#id .class key=value}` attributes on fenced code, inline elements,
        /// paragraphs, list items, lists, blockquotes, tables, table cells and
        /// thematic breaks. Implies [`ENABLE_HEADING_ATTRIBUTES`](Self::ENABLE_HEADING_ATTRIBUTES).
        const ENABLE_ATTRIBUTES = 1 << 24;
        /// Every soft line break in inline content becomes a hard break.
        const ENABLE_BREAKS = 1 << 25;
        /// `*` and `_` emphasis next to CJK characters, following the
        /// [CommonMark CJK-friendly amendments](https://github.com/tats-u/markdown-cjk-friendly/blob/main/specification.md).
        const ENABLE_CJK_FRIENDLY_EMPHASIS = 1 << 29;
        /// A balanced `{...}` in inline text is a `braceSpan` leaf holding the source between the
        /// outer braces, which is not parsed as Markdown. No effect with [`ENABLE_MDX`](Self::ENABLE_MDX),
        /// where braces hold expressions.
        const ENABLE_BRACE_SPANS = 1 << 30;
    }
}

/// GFM, footnotes, math and YAML frontmatter.
///
/// Heading attributes stay off: headings that happen to end in `{…}` text would lose it.
pub const DEFAULT_OPTIONS: Options = Options::ENABLE_GFM
    .union(Options::ENABLE_TABLES)
    .union(Options::ENABLE_STRIKETHROUGH)
    .union(Options::ENABLE_TASKLISTS)
    .union(Options::ENABLE_FOOTNOTES)
    .union(Options::ENABLE_MATH)
    .union(Options::ENABLE_YAML_STYLE_METADATA_BLOCKS);

/// [`DEFAULT_OPTIONS`] plus MDX.
#[cfg(feature = "mdx")]
pub const MDX_OPTIONS: Options = DEFAULT_OPTIONS.union(Options::ENABLE_MDX);
