---
cargo/satteri: patch
cargo/satteri-mdxjs: patch
---

Replaced `satteri-pulldown-cmark` with the new, faster `satteri-parser`. `satteri_mdxjs::compile` now takes `satteri_parser::Options`.
