---
npm/satteri: patch
---

Fixed `ctx.setField(table, "align", …)` in MDAST plugins discarding structural mutations on the table's rows or failing when combined with `appendChild` and `prependChild`.
