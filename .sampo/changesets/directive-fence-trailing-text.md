---
npm/satteri: patch
---

Fixed container directives closing on a line such as `::: card`; a closing fence can now only be followed by whitespace, so that line stays content.
