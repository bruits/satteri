---
cargo/satteri-parser: patch
cargo/satteri-ast: patch
cargo/satteri-arena: patch
cargo/satteri-plugin-api: patch
npm/satteri: patch
---

Added a `braceSpans` feature that reads a balanced `{...}` in inline text as a `braceSpan` node holding the raw source between the braces, without parsing it as Markdown (`Returns {Array<string>}.`).
