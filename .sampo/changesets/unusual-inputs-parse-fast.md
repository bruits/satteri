---
npm/satteri: patch
cargo/satteri-parser: patch
cargo/satteri-ast: patch
cargo/satteri-arena: patch
---

Fixed processing slowing to a crawl or running out of memory on some unusual inputs, such as long runs of mismatched emphasis markers, unclosed MDX tags and expressions, very wide tables, or thousands of properties on one element.
