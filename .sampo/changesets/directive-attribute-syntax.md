---
npm/satteri: patch
---

Fixed how directive labels and attributes are read: invalid blocks such as `{=}` now stay text, attribute values decode character references, and a text directive's label or attributes can span lines.
