import { describe, test, expect } from "vitest";
import { unified } from "unified";
import remarkParse from "remark-parse";
import remarkGfm from "remark-gfm";
import remarkRehype from "remark-rehype";
import rehypeStringify from "rehype-stringify";
import type { Root as MdastRoot, Nodes as MdastNodes, PhrasingContent } from "mdast";
import { markdownToHtml, defineMdastPlugin } from "../../src/index.js";
import type { MdastPluginInstance } from "../../src/mdast/mdast-visitor.js";
import type { MdastNode } from "../../src/types.js";

function referenceHtml(md: string, transform: (tree: MdastRoot) => void): string {
  const processor = unified()
    .use(remarkParse)
    .use(remarkGfm)
    .use(() => (tree: MdastRoot) => transform(tree))
    .use(remarkRehype, { allowDangerousHtml: true })
    .use(rehypeStringify, { allowDangerousHtml: true });
  return normalize(String(processor.processSync(md)));
}

async function satteriHtml(md: string, plugin: MdastPluginInstance): Promise<string> {
  const { html } = await markdownToHtml(md, {
    features: { gfm: true, frontmatter: false, math: false },
    mdastPlugins: [defineMdastPlugin({ name: "custom-conformance", ...plugin, before() {} })],
  });
  return normalize(html);
}

function normalize(html: string): string {
  // Normalize equivalent entity spellings before comparing HTML serializers.
  return html
    .replace(/<br>/g, "<br />")
    .replace(/<hr>/g, "<hr />")
    .replace(/&#x3C;/g, "&lt;")
    .replace(/&#x3E;/g, "&gt;")
    .replace(/&#x26;/g, "&amp;")
    .replace(/&#x22;/g, "&quot;")
    .replace(/&gt;/g, ">")
    .replace(/&quot;/g, '"')
    .trim();
}

type Build = (node: MdastNodes) => MdastNodes;

function replaceOnRemark(
  predicate: (node: MdastNodes) => boolean,
  build: Build,
): (tree: MdastRoot) => void {
  const walk = (kids: MdastNodes[]): void => {
    for (let i = 0; i < kids.length; i++) {
      const child = kids[i];
      if (!child) continue;
      if (predicate(child)) {
        kids[i] = build(child);
      } else if ("children" in child && Array.isArray(child.children)) {
        walk(child.children as MdastNodes[]);
      }
    }
  };
  return (tree) => walk(tree.children as MdastNodes[]);
}

function replacePlugin(type: keyof MdastPluginInstance, build: Build): MdastPluginInstance {
  return {
    [type]: ((node: MdastNode, ctx: { replaceNode: (n: MdastNode, r: unknown) => void }) => {
      ctx.replaceNode(node, build(node) as unknown as MdastNode);
    }) as MdastPluginInstance[typeof type],
  };
}

function childrenOf(node: MdastNodes): MdastNodes[] {
  if ("children" in node && Array.isArray(node.children)) return node.children as MdastNodes[];
  return [];
}

function parent(data: Record<string, unknown> | undefined, node: MdastNodes): MdastNodes {
  const n: Record<string, unknown> = { type: "section", children: childrenOf(node) };
  if (data !== undefined) n.data = data;
  return n as unknown as MdastNodes;
}

function leaf(value: string): MdastNodes {
  return { type: "token", value } as unknown as MdastNodes;
}

async function assertMatches(
  md: string,
  type: keyof MdastPluginInstance,
  build: Build,
): Promise<void> {
  const ref = referenceHtml(
    md,
    replaceOnRemark((n) => n.type === type, build),
  );
  const got = await satteriHtml(md, replacePlugin(type, build));
  expect(got).toBe(ref);
}

describe("custom node rendering conformance vs remark-rehype", () => {
  test("parent with hName renders as that element, children recursed", () => {
    return assertMatches("Hello **bold** world", "paragraph", (n) =>
      parent({ hName: "section" }, n),
    );
  });

  test("parent without hName defaults to <div>", () => {
    return assertMatches("Hello **bold** world", "paragraph", (n) => parent(undefined, n));
  });

  test("parent with hName + hProperties merges attributes", () => {
    return assertMatches("Hi there", "paragraph", (n) =>
      parent({ hName: "section", hProperties: { className: ["note"], id: "s1" } }, n),
    );
  });

  test("leaf (value, no children/data) renders as a text node", () => {
    return assertMatches("placeholder", "paragraph", () => leaf("just some text"));
  });

  test("leaf value with special characters is escaped identically", () => {
    return assertMatches("placeholder", "paragraph", () => leaf('a < b & c > d " e'));
  });

  test("custom parent preserves GFM content inside it (table)", () => {
    const md = "> | a | b |\n> | - | - |\n> | 1 | 2 |\n";
    return assertMatches(md, "blockquote", (n) => parent({ hName: "section" }, n));
  });

  test.each([
    { name: "tight", md: "- a\n- b", hName: "span" },
    { name: "tight", md: "- a\n- b", hName: "p" },
    { name: "tight, before a block,", md: "- a\n  > b", hName: "span" },
    { name: "tight task", md: "- [ ] a\n  > b", hName: "span" },
    { name: "loose task", md: "- [ ] a\n\n- [x] b", hName: "span" },
  ])("paragraph with hName $hName in a $name list item", ({ md, hName }) =>
    assertMatches(md, "paragraph", (n) => ({
      type: "paragraph",
      children: childrenOf(n) as PhrasingContent[],
      data: { hName },
    })),
  );
});
