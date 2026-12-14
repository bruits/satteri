---
cargo/satteri-plugin-api: patch
npm/satteri: patch
---

Fixed `setField` on `properties`, `attributes` or `align` discarding other edits made to the same node in the same plugin pass.
