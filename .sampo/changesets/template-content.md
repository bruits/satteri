---
cargo/satteri-ast: patch
cargo/satteri-mdxjs: patch
cargo/satteri-plugin-api: patch
npm/satteri: patch
---

Fixed `<template>` contents being put in `children` instead of `content` in HAST trees, and being dropped by `hastToHtml`.
