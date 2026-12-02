// Usage: node oracle.mjs cases.jsonl trees.jsonl [--show N] [--class NAME] [--strict]
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { fileURLToPath } from "node:url";

const require = createRequire(fileURLToPath(new URL("../../../packages/satteri/package.json", import.meta.url)));
const load = async (name) => (await import(require.resolve(name))).default;
const { unified } = await import(require.resolve("unified"));
const remarkParse = await load("remark-parse");
const remarkGfm = await load("remark-gfm");
const remarkMath = await load("remark-math");
const remarkFrontmatter = await load("remark-frontmatter");

const args = process.argv.slice(2);
const flag = (name, fallback) => {
  const i = args.indexOf(name);
  return i === -1 ? fallback : args[i + 1];
};
const show = Number(flag("--show", 3));
const only = flag("--class", null);
const strict = args.includes("--strict");
const cases = readFileSync(args[0], "utf8").trim().split("\n").map(JSON.parse);
const trees = readFileSync(args[1], "utf8").trim().split("\n").map(JSON.parse);

const GFM_BITS = (1 << 1) | (1 << 2) | (1 << 3) | (1 << 4) | (1 << 11);
const DEFAULT_OPTIONS = 2078;

function processor(options) {
  let p = unified().use(remarkParse);
  if (options & GFM_BITS) p = p.use(remarkGfm);
  if (options & ((1 << 10) | (1 << 22) | (1 << 23))) {
    p = p.use(remarkMath, { singleDollarTextMath: Boolean(options & ((1 << 10) | (1 << 22))) });
  }
  const matters = [];
  if (options & (1 << 7)) matters.push("yaml");
  if (options & (1 << 8)) matters.push("toml");
  if (matters.length) p = p.use(remarkFrontmatter, matters);
  return p;
}

function byteOffsets(src) {
  const map = new Uint32Array(src.length + 1);
  let bytes = 0;
  for (let i = 0; i < src.length; i++) {
    map[i] = bytes;
    const c = src.charCodeAt(i);
    bytes += c < 0x80 ? 1 : c < 0x800 ? 2 : c >= 0xd800 && c < 0xdc00 ? 4 : c >= 0xdc00 && c < 0xe000 ? 0 : 3;
  }
  map[src.length] = bytes;
  return map;
}

const nullIfEmpty = (v) => (v === undefined || v === null || v === "" ? null : v);

function fields(node) {
  switch (node.type) {
    case "text":
    case "inlineCode":
    case "html":
    case "yaml":
    case "toml":
    case "inlineMath":
      return { value: node.value };
    case "code":
      return { lang: nullIfEmpty(node.lang), meta: nullIfEmpty(node.meta), value: node.value };
    case "math":
      return { meta: nullIfEmpty(node.meta), value: node.value };
    case "heading":
      return { depth: node.depth };
    case "list":
      return { ordered: Boolean(node.ordered), start: node.ordered ? node.start : null, spread: Boolean(node.spread) };
    case "listItem":
      return { checked: node.checked ?? null, spread: Boolean(node.spread) };
    case "link":
      return { url: node.url, title: nullIfEmpty(node.title) };
    case "image":
      return { url: node.url, alt: node.alt ?? "", title: nullIfEmpty(node.title) };
    case "definition":
      return { url: node.url, title: nullIfEmpty(node.title), identifier: node.identifier, label: node.label };
    case "footnoteReference":
    case "footnoteDefinition":
      return { identifier: node.identifier, label: node.label };
    default:
      return {};
  }
}

function flatten(tree, map) {
  const out = [];
  const walk = (node, depth) => {
    const start = map[node.position?.start.offset ?? 0];
    const end = map[node.position?.end.offset ?? 0];
    out.push([depth, node.type, start, end, fields(node)]);
    for (const child of node.children ?? []) walk(child, depth + 1);
  };
  walk(tree, 0);
  return out;
}

function firstDiff(a, b) {
  for (let i = 0; i < Math.max(a.length, b.length); i++) {
    if (JSON.stringify(a[i]) !== JSON.stringify(b[i])) return i;
  }
  return -1;
}

const classes = { same: [], both_wrong: [], new_ok: [], old_ok: [], neither: [], panic: [] };
cases.forEach((c, i) => {
  const { old, new: neu } = trees[i];
  if (neu === null) return classes.panic.push({ c });
  const o = JSON.stringify(old);
  const n = JSON.stringify(neu);
  if (o === n && !strict) return classes.same.push({ c });
  const remark = flatten(processor(c.options ?? DEFAULT_OPTIONS).parse(c.md), byteOffsets(c.md));
  const r = JSON.stringify(remark);
  if (o === n) return classes[n === r ? "same" : "both_wrong"].push({ c, old, neu, remark });
  const cls = n === r ? "new_ok" : o === r ? "old_ok" : "neither";
  classes[cls].push({ c, old, neu, remark });
});

for (const [name, list] of Object.entries(classes)) console.log(`${name}: ${list.length}`);
for (const [name, list] of Object.entries(classes)) {
  if (name === "same" || (only && only !== name)) continue;
  for (const { c, old, neu, remark } of list.slice(0, show)) {
    console.log(`\n--- ${name} ${JSON.stringify(c.md)}`);
    if (!remark) continue;
    const i = firstDiff(neu, remark);
    const at = i === -1 ? firstDiff(old, remark) : i;
    console.log(`  old    ${JSON.stringify(old[at])}`);
    console.log(`  new    ${JSON.stringify(neu[at])}`);
    console.log(`  remark ${JSON.stringify(remark[at])}`);
  }
}
