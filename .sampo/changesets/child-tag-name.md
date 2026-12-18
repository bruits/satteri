---
cargo/satteri-ast: patch
npm/satteri: patch
---

Improved the speed of reading `tagName` on a child element in a HAST plugin, such as `node.children[0].tagName`, which no longer builds the child node. A child kept past its plugin pass whose only field read during the pass was `tagName` now throws when its other fields are first read after the tree has changed, like a child whose fields were not read at all.
