---
npm/satteri: patch
cargo/satteri-mdxjs: patch
---

Fixed `parseExpression()` returning `ParenthesizedExpression` nodes, which are not part of ESTree, and `null` for empty expressions and comments.
