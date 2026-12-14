---
cargo/satteri-ast: patch
npm/satteri: patch
---

Fixed a paragraph whose `data.hName` is set by a plugin being unwrapped in a tight list item, which dropped its element and `hProperties` from the output.
