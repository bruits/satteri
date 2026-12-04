---
cargo/satteri-pulldown-cmark: patch
npm/satteri: patch
---

Fixed the end position of unclosed fenced code and math blocks inside containers with CRLF line endings: the end no longer includes the carriage return, and a fence followed by a new list item keeps its line ending as it does with LF.
