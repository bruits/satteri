---
cargo/satteri-plugin-api: patch
npm/satteri: patch
---

Fixed `ctx.setField` on `properties`, `attributes` or `align` discarding other edits made to the same node in the same plugin pass.
