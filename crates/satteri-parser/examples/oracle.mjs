// Usage: node oracle.mjs cases.jsonl trees.jsonl [--show N] [--class NAME] [--strict] [--per-case]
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
const remarkDirective = await load("remark-directive");
const remarkBreaks = await load("remark-breaks");
const remarkMdx = await load("remark-mdx");
const { remarkMarkAndUnravel } = await import(
  require.resolve("@mdx-js/mdx").replace(/index\.js$/, "lib/plugin/remark-mark-and-unravel.js")
);
const { remarkDefinitionList } = await import(require.resolve("remark-definition-list"));

const args = process.argv.slice(2);
const flag = (name, fallback) => {
  const i = args.indexOf(name);
  return i === -1 ? fallback : args[i + 1];
};
const show = Number(flag("--show", 3));
const only = flag("--class", null);
const strict = args.includes("--strict");
const perCase = args.includes("--per-case");
const cases = readFileSync(args[0], "utf8").trim().split("\n").map(JSON.parse);
const trees = readFileSync(args[1], "utf8").trim().split("\n").map(JSON.parse);

const GFM_BITS = (1 << 1) | (1 << 2) | (1 << 3) | (1 << 4) | (1 << 11);
const MDX = 1 << 17;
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
  if (options & (1 << 16)) p = p.use(remarkDirective);
  if (options & (1 << 25)) p = p.use(remarkBreaks);
  if (options & MDX) p = p.use(remarkMdx).use(remarkMarkAndUnravel);
  if (options & (1 << 12)) p = p.use(remarkDefinitionList);
  return p;
}

// remark-breaks is a transform, so it only runs on a tree that has been through `runSync`.
function parseTree(options, md) {
  const p = processor(options);
  const tree = p.parse(md);
  return options & ((1 << 25) | MDX) ? p.runSync(tree) : tree;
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

const compare = (a, b) => (a < b ? -1 : a > b ? 1 : 0);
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
    case "mdxJsxFlowElement":
    case "mdxJsxTextElement":
      return {
        name: node.name ?? null,
        attributes: node.attributes
          .map((a) =>
            a.type === "mdxJsxExpressionAttribute"
              ? [3, "", a.value]
              : a.value === null || a.value === undefined
                ? [0, a.name, ""]
                : typeof a.value === "string"
                  ? [1, a.name, a.value]
                  : [2, a.name, a.value.value],
          )
          .sort((x, y) => x[0] - y[0] || compare(x[1], y[1]) || compare(x[2], y[2])),
      };
    case "mdxFlowExpression":
    case "mdxTextExpression":
    case "mdxjsEsm":
      return { value: node.value };
    case "containerDirective":
    case "leafDirective":
    case "textDirective":
      return {
        name: node.name,
        attributes: Object.entries(node.attributes ?? {})
          .map(([k, v]) => [k, v ?? ""])
          .sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0)),
      };
    default:
      return {};
  }
}

// Definition list nodes keep their own source spans in Sätteri, so only their shape is compared.
const DEFINITION_LIST_TYPES = { defList: "descriptionList", defListTerm: "descriptionTerm", defListDescription: "descriptionDetails" };

function flatten(tree, map) {
  const out = [];
  const walk = (node, depth) => {
    const deflist = DEFINITION_LIST_TYPES[node.type];
    const start = node.position && !deflist ? map[node.position.start.offset] : null;
    const end = node.position && !deflist ? map[node.position.end.offset] : null;
    out.push([depth, deflist ?? node.type, start, end, fields(node)]);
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

// Smart punctuation, heading attributes, sub/superscript, wikilinks, alerts and attributes have no remark plugin installed.
const NO_REFERENCE =
  (1 << 5) | (1 << 6) | (1 << 13) | (1 << 14) | (1 << 15) | (1 << 18) | (1 << 19) | (1 << 20) | (1 << 21) | (1 << 24);

// remark-gfm is all-or-nothing, and remark-math cannot turn off display math.
const mappable = (o) =>
  ((o & GFM_BITS) === 0 || (o & GFM_BITS) === GFM_BITS) &&
  !(o & (1 << 22) && !(o & (1 << 10))) &&
  !(o & NO_REFERENCE);

const classes = {
  unmappable: [],
  remark_error: [],
  same: [],
  both_wrong: [],
  new_ok: [],
  old_ok: [],
  neither: [],
  panic: [],
  old_panic: [],
};
cases.forEach((c, i) => {
  const { old, new: neu, old_error: oldError, new_error: newError } = trees[i];
  if (!mappable(c.options ?? DEFAULT_OPTIONS)) return classes.unmappable.push({ c });
  if (neu === null) return classes.panic.push({ c });
  if (old === null) return classes.old_panic.push({ c });
  const o = JSON.stringify(old);
  const n = JSON.stringify(neu);
  const mdx = (c.options ?? DEFAULT_OPTIONS) & MDX;
  const oldThrows = mdx && oldError !== null && oldError !== undefined;
  const newThrows = mdx && newError !== null && newError !== undefined;
  if (o === n && oldThrows === newThrows && !strict) return classes.same.push({ c });
  let remark;
  try {
    remark = flatten(parseTree(c.options ?? DEFAULT_OPTIONS, c.md), byteOffsets(c.md));
  } catch (e) {
    if (!mdx) return classes.remark_error.push({ c });
    const cls = newThrows ? (oldThrows ? "same" : "new_ok") : oldThrows ? "old_ok" : "both_wrong";
    return classes[cls].push({ c, old, neu, remark: [["throws", e.message]] });
  }
  if (newThrows || oldThrows) {
    const cls = newThrows ? (oldThrows ? "both_wrong" : "old_ok") : "new_ok";
    return classes[cls].push({ c, old, neu, remark });
  }
  const r = JSON.stringify(remark);
  // Nodes that remark-gfm transforms create have no position, so any position matches them.
  const unpositioned = (tree) =>
    JSON.stringify(tree.map((node, k) => (remark[k]?.[2] === null ? [node[0], node[1], null, null, node[4]] : node)));
  const [o2, n2] = [unpositioned(old), unpositioned(neu)];
  if (o === n) return classes[n2 === r ? "same" : "both_wrong"].push({ c, old, neu, remark });
  const cls = n2 === r ? (o2 === r ? "same" : "new_ok") : o2 === r ? "old_ok" : "neither";
  classes[cls].push({ c, old, neu, remark });
});

if (perCase) {
  const byCase = new Map();
  for (const [name, list] of Object.entries(classes)) for (const { c } of list) byCase.set(c, name);
  for (const c of cases) console.log(byCase.get(c));
  process.exit(0);
}
for (const [name, list] of Object.entries(classes)) console.log(`${name}: ${list.length}`);
for (const [name, list] of Object.entries(classes)) {
  if (["same", "unmappable", "remark_error", "old_panic"].includes(name) || (only && only !== name)) continue;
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
