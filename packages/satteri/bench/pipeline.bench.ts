import { readFileSync } from "node:fs";
import { beforeAll, bench, describe } from "vitest";
import {
  markdownToHtml,
  mdxToJs,
  markdownToMdast,
  mdxToMdast,
  markdownToHast,
  mdxToHast,
  hastToHtml,
  defineHastPlugin,
  defineMdastPlugin,
} from "../src/index.js";
import type { HastNode } from "../src/hast/hast-materializer.js";
import type { HastVisitorContext } from "../src/hast/hast-visitor.js";
import type { MdastNode } from "../src/types.js";

const MARKDOWN = readFileSync(new URL("./fixtures/markdown.md", import.meta.url), "utf8");
const MDX = readFileSync(new URL("./fixtures/document.mdx", import.meta.url), "utf8");
// Add autolink triggers because markdown.md has none.
const AUTOLINKS = readFileSync(new URL("./fixtures/autolinks.md", import.meta.url), "utf8");

const noopHastPlugin = defineHastPlugin({
  name: "noop",
  element: { filter: [], visit() {} },
});

const filteredHastPlugin = defineHastPlugin({
  name: "filtered",
  element: {
    filter: ["a"],
    visit(_node: HastNode, _ctx: HastVisitorContext) {},
  },
});

const childTagsHastPlugin = defineHastPlugin({
  name: "child-tags",
  element: {
    filter: ["p"],
    visit(node) {
      for (const child of node.children) if (child.type === "element") void child.tagName;
    },
  },
});

const mutatingHastPlugin = defineHastPlugin({
  name: "mutating",
  element: {
    filter: ["h1", "h2", "h3"],
    visit(node: HastNode, ctx: HastVisitorContext) {
      ctx.setProperty(node, "id", "heading");
    },
  },
});

const touchAllElementsOnly = () => {
  let count = 0;
  return defineHastPlugin({
    name: "hast-elements-only",
    element: {
      filter: [],
      visit(node, ctx) {
        ctx.setProperty(node, "data-count", String(++count));
      },
    },
  });
};

const touchAllTextOnly = defineHastPlugin({
  name: "hast-text-only",
  text(node) {
    return { type: "text", value: node.value.toUpperCase() };
  },
});

const touchAllTextNoop = defineHastPlugin({
  name: "hast-text-noop",
  text() {},
});

const noopMdastPlugin = defineMdastPlugin({
  name: "noop-mdast",
  heading() {},
});

const mutatingMdastPlugin = defineMdastPlugin({
  name: "mdast-mutating",
  heading(node, ctx) {
    ctx.setProperty(node, "depth", 2);
  },
});

const touchAllMdastTextOnly = defineMdastPlugin({
  name: "mdast-text-only",
  text(node) {
    return { type: "text", value: node.value.toUpperCase() };
  },
});

const touchAllMdastTextNoop = defineMdastPlugin({
  name: "mdast-text-noop",
  text() {},
});

const replaceLinksHast = defineHastPlugin({
  name: "replace-links",
  element: {
    filter: ["a"],
    visit(node, ctx) {
      ctx.replaceNode(node, {
        type: "element",
        tagName: "span",
        properties: { className: ["link"], "data-href": String(node.properties.href ?? "") },
        children: node.children,
      });
    },
  },
});

const replaceLinksMdast = defineMdastPlugin({
  name: "replace-links-mdast",
  link(node, ctx) {
    ctx.replaceNode(node, { type: "emphasis", children: node.children });
  },
});

const buildSubtreeMdast = defineMdastPlugin({
  name: "build-subtree-mdast",
  paragraph() {
    return {
      type: "blockquote",
      children: [
        { type: "heading", depth: 3, children: [{ type: "text", value: "Note" }] },
        { type: "paragraph", children: [{ type: "text", value: "Rebuilt paragraph body." }] },
      ],
    } satisfies MdastNode;
  },
});

describe("markdownToHtml", () => {
  bench("no plugins", () => {
    markdownToHtml(MARKDOWN);
  });

  bench("noop HAST plugin (all elements)", () => {
    markdownToHtml(MARKDOWN, { hastPlugins: [noopHastPlugin] });
  });

  bench("filtered HAST plugin ([a] only)", () => {
    markdownToHtml(MARKDOWN, { hastPlugins: [filteredHastPlugin] });
  });

  bench("HAST plugin reading child tagNames ([p] only)", () => {
    markdownToHtml(MARKDOWN, { hastPlugins: [childTagsHastPlugin] });
  });

  bench("mutating HAST plugin (set id on headings)", () => {
    markdownToHtml(MARKDOWN, { hastPlugins: [mutatingHastPlugin] });
  });

  bench("hast-elements-only (setProperty per element)", () => {
    markdownToHtml(MARKDOWN, { hastPlugins: [touchAllElementsOnly] });
  });

  bench("hast-text-only (text replace per text node)", () => {
    markdownToHtml(MARKDOWN, { hastPlugins: [touchAllTextOnly] });
  });

  bench("hast-text-noop (visit text nodes, no return)", () => {
    markdownToHtml(MARKDOWN, { hastPlugins: [touchAllTextNoop] });
  });

  bench("noop MDAST plugin", () => {
    markdownToHtml(MARKDOWN, { mdastPlugins: [noopMdastPlugin] });
  });

  bench("mutating MDAST plugin (set depth on headings)", () => {
    markdownToHtml(MARKDOWN, { mdastPlugins: [mutatingMdastPlugin] });
  });

  bench("mdast-text-only (text replace per text node)", () => {
    markdownToHtml(MARKDOWN, { mdastPlugins: [touchAllMdastTextOnly] });
  });

  bench("mdast-text-noop (visit text nodes, no return)", () => {
    markdownToHtml(MARKDOWN, { mdastPlugins: [touchAllMdastTextNoop] });
  });

  bench("MDAST + HAST plugins", () => {
    markdownToHtml(MARKDOWN, {
      mdastPlugins: [noopMdastPlugin],
      hastPlugins: [mutatingHastPlugin],
    });
  });
});

describe("markdownToHtml (autolinks)", () => {
  bench("no plugins", () => {
    markdownToHtml(AUTOLINKS);
  });
});

describe("markdownToHtml (plugin transforms)", () => {
  bench("HAST replaceNode keep-children (links)", () => {
    markdownToHtml(MARKDOWN, { hastPlugins: [replaceLinksHast] });
  });

  bench("MDAST replaceNode keep-children (links)", () => {
    markdownToHtml(MARKDOWN, { mdastPlugins: [replaceLinksMdast] });
  });

  bench("MDAST build-subtree (paragraphs)", () => {
    markdownToHtml(MARKDOWN, { mdastPlugins: [buildSubtreeMdast] });
  });
});

describe("mdxToJs", () => {
  bench("no plugins", () => {
    mdxToJs(MDX);
  });

  bench("noop HAST plugin", () => {
    mdxToJs(MDX, { hastPlugins: [noopHastPlugin] });
  });

  bench("MDAST + HAST plugins", () => {
    mdxToJs(MDX, {
      mdastPlugins: [noopMdastPlugin],
      hastPlugins: [mutatingHastPlugin],
    });
  });
});

// Force traversal so deferred materialization is included in the measurement.
function walk(node: MdastNode | HastNode): number {
  let count = 1;
  const children = (node as { children?: (MdastNode | HastNode)[] }).children;
  if (children !== undefined) {
    for (const child of children) count += walk(child);
  }
  return count;
}

describe("markdownToMdast", () => {
  bench("markdown", () => {
    walk(markdownToMdast(MARKDOWN));
  });

  bench("autolinks", () => {
    walk(markdownToMdast(AUTOLINKS));
  });
});

describe("mdxToMdast", () => {
  bench("mdx", () => {
    walk(mdxToMdast(MDX));
  });
});

describe("markdownToHast", () => {
  bench("markdown", () => {
    walk(markdownToHast(MARKDOWN));
  });
});

describe("mdxToHast", () => {
  bench("mdx", () => {
    walk(mdxToHast(MDX));
  });
});

describe("hastToHtml", () => {
  let HAST: HastNode;
  let HAST_LISTS: HastNode;
  beforeAll(() => {
    HAST = markdownToHast(MARKDOWN);
    HAST_LISTS = {
      type: "root",
      children: Array.from({ length: 100 }, (_, index) => ({
        type: "element",
        tagName: "area",
        properties: { coords: [index, index + 1, index + 2], className: ["region", "active"] },
        children: [],
      })),
    };
  });
  bench("materialized markdown tree", () => {
    hastToHtml(HAST);
  });

  bench("list properties", () => {
    hastToHtml(HAST_LISTS);
  });
});
