---
cargo/satteri-pulldown-cmark: patch
npm/satteri: patch
---

Fixed `{...}` attributes on paragraphs and inline elements not applying when `smartPunctuation` or `directive` is enabled, as in `![x](a.png){style="float:left"}`: their quotes and colons are now read as written.
