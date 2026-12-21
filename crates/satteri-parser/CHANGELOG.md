# satteri-parser

## 0.1.1 — 2026-12-21

### Patch changes

- [aab9278](https://github.com/bruits/satteri/commit/aab927852de9a80d43d63101cec53c5741d5d003) Added options to enable container, leaf and text directives separately. — Thanks @Princesseuh!
- [cdb5d35](https://github.com/bruits/satteri/commit/cdb5d3559d9182ff72e3c50b74ecbad17c5e7e88) Fixed processing slowing to a crawl or running out of memory on some unusual inputs, such as long runs of mismatched emphasis markers, MDX documents with many JSX tags, very wide tables, or thousands of properties on one element. — Thanks @Saeris!
- [40e9e94](https://github.com/bruits/satteri/commit/40e9e94aa6baf4fe65977f76548ca78b3a5083f2) Fixed links and images that contain or overlap a wikilink or an `![[embed]]` losing their text, not forming, or swallowing the text after them, with `wikilinks` enabled. — Thanks @Princesseuh!
- [ab9094f](https://github.com/bruits/satteri/commit/ab9094f78bfa2494020eabca8e7a9591d1ec7766) Improved the `cjkFriendlyEmphasis` feature: strikethrough, subscript and superscript now open and close next to CJK punctuation too (`これは~~「削除」~~です`). — Thanks @Saeris!
- [4f4ee4e](https://github.com/bruits/satteri/commit/4f4ee4e5429dd259f90740483a3ce5ca694f13cb) Added a `cjkFriendlyEmphasis` feature that lets `*` and `_` emphasis open and close next to CJK punctuation, following the [CommonMark CJK-friendly amendments](https://github.com/tats-u/markdown-cjk-friendly/blob/main/specification.md) (`これは**「重要」**です`). — Thanks @Saeris!
- [cdb5d35](https://github.com/bruits/satteri/commit/cdb5d3559d9182ff72e3c50b74ecbad17c5e7e88) Fixed MDX not reporting an error when a JSX tag or expression in a block quote or list continues onto a line without the `>` or indentation. — Thanks @Saeris!
- Updated dependencies: satteri-arena (Cargo)@0.4.4, satteri-ast (Cargo)@0.6.4

