import { describe, test, expect } from "vitest";
import { toString as hastToString } from "hast-util-to-string";
import { h } from "hastscript";
import { parseToHtml } from "../index.js";
import {
  createHastHandle,
  createMdastHandle,
  serializeHandle,
  renderHandle,
  dropHandle,
  convertMdastToHastHandle,
  getHandleSource,
} from "../src/index.js";
import { HastReader } from "../src/hast/hast-reader.js";
import { visitHastHandle, resolveSubscriptions } from "../src/hast/hast-visitor.js";
import { markdownToHtml, defineMdastPlugin, defineHastPlugin } from "../src/index.js";
import { DEFAULT_PARSE_OPTIONS } from "../src/compile.js";
import type { HastNode } from "../src/hast/hast-materializer.js";
import type { HastVisitorContext, HastVisitorInstance } from "../src/hast/hast-visitor.js";

function makeHastReader(source: string): {
  reader: HastReader;
  handle: ReturnType<typeof createHastHandle>;
} {
  const handle = createHastHandle(source);
  const buf = serializeHandle(handle);
  return { reader: new HastReader(buf), handle };
}

describe("MDAST plugins affecting HTML output", () => {
  test("no plugins: simple markdown renders correct HTML", () => {
    const { html } = markdownToHtml("# Hello\n\nWorld");
    expect(html).toContain("<h1>");
    expect(html).toContain("Hello");
    expect(html).toContain("<p>");
    expect(html).toContain("World");
  });

  test("MDAST plugin that removes headings - heading disappears from HTML", () => {
    const removeHeadings = defineMdastPlugin({
      name: "remove-headings",
      heading(node, ctx) {
        ctx.removeNode(node);
      },
    });
    const { html } = markdownToHtml("# Title\n\nKeep this paragraph", {
      mdastPlugins: [removeHeadings],
    });
    expect(html).not.toContain("<h1>");
    expect(html).not.toContain("Title");
    expect(html).toContain("<p>");
    expect(html).toContain("Keep this paragraph");
  });

  test("MDAST plugin that replaces heading with paragraph - h1 becomes p in HTML", () => {
    const replaceHeading = defineMdastPlugin({
      name: "heading-to-paragraph",
      heading(node) {
        if (node.type === "heading") {
          return { type: "paragraph", children: node.children };
        }
      },
    });
    const { html } = markdownToHtml("# Hello\n\nWorld", { mdastPlugins: [replaceHeading] });
    expect(html).not.toContain("<h1>");
    expect(html).toContain("<p>");
    expect(html).toContain("Hello");
  });

  test("MDAST plugin chain: plugin 1 sets data, plugin 2 reads it (data persists)", () => {
    let seenIdInPlugin2: string | null = null;
    const setId = defineMdastPlugin({
      name: "set-id",
      heading(node, ctx) {
        ctx.setProperty(node, "data", { id: "custom-id" });
      },
    });
    const readId = defineMdastPlugin({
      name: "read-id",
      heading(node) {
        seenIdInPlugin2 = (node.data as { id?: string } | null)?.id ?? null;
      },
    });
    markdownToHtml("# Test\n\nBody", { mdastPlugins: [setId, readId] });
    expect(seenIdInPlugin2).toBe("custom-id");
  });

  test("MDAST plugin chain: data survives rebuild when another node is mutated", () => {
    let seenIdInPlugin2: string | null = null;
    const setDataAndMutate = defineMdastPlugin({
      name: "set-and-mutate",
      heading(node, ctx) {
        ctx.setProperty(node, "data", { id: "survives-rebuild" });
      },
      text(node, ctx) {
        ctx.setProperty(node, "value", "mutated");
      },
    });
    const readData = defineMdastPlugin({
      name: "read-data",
      heading(node) {
        seenIdInPlugin2 = (node.data as { id?: string } | null)?.id ?? null;
      },
    });
    markdownToHtml("# Title\n\nBody text", { mdastPlugins: [setDataAndMutate, readData] });
    expect(seenIdInPlugin2).toBe("survives-rebuild");
  });

  test("MDAST plugin removing a link - anchor disappears from HTML", () => {
    const removeLinks = defineMdastPlugin({
      name: "remove-links",
      link(node, ctx) {
        ctx.removeNode(node);
      },
    });
    const { html } = markdownToHtml("Visit [example](https://example.com) today", {
      mdastPlugins: [removeLinks],
    });
    expect(html).not.toContain("<a");
    expect(html).not.toContain("href");
    expect(html).not.toContain("example.com");
  });
});

describe("HAST plugins affecting HTML output", () => {
  test("no HAST plugin: basic rendering is correct", () => {
    const { html } = markdownToHtml("**bold** and *italic*");
    expect(html).toContain("<strong>");
    expect(html).toContain("bold");
    expect(html).toContain("<em>");
    expect(html).toContain("italic");
  });

  test("HAST visitor sees all element nodes", () => {
    const handle = createHastHandle("# Title\n\n- one\n- two\n\n> quote");
    const source = getHandleSource(handle);
    const tags: string[] = [];
    const plugin: HastVisitorInstance = {
      element: {
        filter: [] as string[],
        visit(node) {
          if (node.type === "element") tags.push(node.tagName);
        },
      },
    };
    visitHastHandle(handle, plugin, resolveSubscriptions(plugin), source, undefined);
    dropHandle(handle);
    expect(tags).toContain("h1");
    expect(tags).toContain("ul");
    expect(tags).toContain("li");
    expect(tags).toContain("blockquote");
  });

  test("HAST visitor can inspect link properties (href)", () => {
    const handle = createHastHandle("[click](https://example.com)");
    const source = getHandleSource(handle);
    const hrefs: string[] = [];
    const plugin: HastVisitorInstance = {
      element: {
        filter: ["a"],
        visit(node) {
          if (node.type === "element" && node.tagName === "a" && node.properties?.href) {
            hrefs.push(node.properties.href as string);
          }
        },
      },
    };
    visitHastHandle(handle, plugin, resolveSubscriptions(plugin), source, undefined);
    dropHandle(handle);
    expect(hrefs).toContain("https://example.com");
  });

  test("HAST visitor can identify images and their attributes", () => {
    const handle = createHastHandle('![alt text](image.png "my title")');
    const source = getHandleSource(handle);
    let imgNode: HastNode | null = null;
    const plugin: HastVisitorInstance = {
      element: {
        filter: ["img"],
        visit(node) {
          if (node.type === "element" && node.tagName === "img") {
            imgNode = node;
          }
        },
      },
    };
    visitHastHandle(handle, plugin, resolveSubscriptions(plugin), source, undefined);
    dropHandle(handle);
    expect(imgNode).not.toBeNull();
    const img = imgNode!;
    if (img.type !== "element") throw new Error("expected element");
    expect(img.properties.src).toBe("image.png");
    expect(img.properties.alt).toBe("alt text");
    expect(img.properties.title).toBe("my title");
  });

  test("HAST visitor text() sees all text content", () => {
    const handle = createHastHandle("Hello **world**");
    const source = getHandleSource(handle);
    const texts: string[] = [];
    const plugin: HastVisitorInstance = {
      text(node) {
        if (node.type === "text") texts.push(node.value);
      },
    };
    visitHastHandle(handle, plugin, resolveSubscriptions(plugin), source, undefined);
    dropHandle(handle);
    expect(texts).toContain("Hello ");
    expect(texts).toContain("world");
  });

  test("appended SVG child converts React-cased properties to kebab-case", () => {
    const plugin = defineHastPlugin({
      name: "svg-append",
      element: {
        filter: ["p"],
        visit(node, ctx) {
          ctx.appendChild(node, {
            type: "element",
            tagName: "svg",
            properties: { strokeWidth: "1.2", strokeLinecap: "round", strokeLinejoin: "miter" },
            children: [
              {
                type: "element",
                tagName: "path",
                properties: { strokeLinecap: "round", fillRule: "evenodd" },
                children: [],
              },
            ],
          });
        },
      },
    });
    const { html } = markdownToHtml("hello", { hastPlugins: [plugin] });
    expect(html).toContain(
      '<svg stroke-width="1.2" stroke-linecap="round" stroke-linejoin="miter">',
    );
    expect(html).toContain('<path stroke-linecap="round" fill-rule="evenodd">');
  });

  test("HAST visitor: setProperty mutation is applied to elements", () => {
    const handle = createHastHandle("# Hello");
    const source = getHandleSource(handle);
    const plugin: HastVisitorInstance = {
      element: {
        filter: ["h1"],
        visit(node, ctx) {
          ctx.setProperty(node, "id", "my-title");
        },
      },
    };
    visitHastHandle(handle, plugin, resolveSubscriptions(plugin), source, undefined);
    const html = renderHandle(handle);
    dropHandle(handle);
    expect(html).toContain('id="my-title"');
  });

  test("HAST visitor: remove mutation removes element from result", () => {
    const handle = createHastHandle("# Keep\n\nRemove this");
    const source = getHandleSource(handle);
    const plugin: HastVisitorInstance = {
      element: {
        filter: ["p"],
        visit(node, ctx) {
          ctx.removeNode(node);
        },
      },
    };
    visitHastHandle(handle, plugin, resolveSubscriptions(plugin), source, undefined);
    const html = renderHandle(handle);
    dropHandle(handle);
    expect(html).not.toContain("Remove this");
    expect(html).toContain("Keep");
  });

  test("HAST visitor: replace mutation swaps an element", () => {
    const handle = createHastHandle("# Hello");
    const source = getHandleSource(handle);
    const plugin: HastVisitorInstance = {
      element: {
        filter: ["h1"],
        visit(node) {
          if (node.type === "element" && node.tagName === "h1") {
            return {
              type: "element" as const,
              _nodeId: -1,
              tagName: "h2",
              properties: {},
              children: node.children ?? [],
              data: undefined,
            };
          }
        },
      },
    };
    visitHastHandle(handle, plugin, resolveSubscriptions(plugin), source, undefined);
    const html = renderHandle(handle);
    dropHandle(handle);
    expect(html).toContain("<h2>");
    expect(html).not.toContain("<h1>");
  });

  test("HAST visitor: diagnostics from HAST plugins are collected", () => {
    const handle = createHastHandle("# Hello");
    const source = getHandleSource(handle);
    let diags: { message: string; severity: string }[] = [];
    const plugin: HastVisitorInstance = {
      element: {
        filter: ["h1"],
        visit(node, ctx) {
          ctx.report({ message: "headings should have IDs", node, severity: "warning" });
          diags = ctx.getDiagnostics();
        },
      },
    };
    visitHastHandle(handle, plugin, resolveSubscriptions(plugin), source, undefined);
    dropHandle(handle);
    expect(diags.length).toBe(1);
    expect(diags[0]!.message).toBe("headings should have IDs");
    expect(diags[0]!.severity).toBe("warning");
  });
});

describe("Handle-based HAST pipeline", () => {
  test("serializeHandle returns valid HAST binary", () => {
    const handle = createHastHandle("Hello");
    const buf = serializeHandle(handle);
    expect(buf).toBeInstanceOf(Uint8Array);
    expect(buf.length).toBeGreaterThan(44);
    const view = new DataView(buf.buffer, buf.byteOffset);
    expect(view.getUint32(0, true)).toBe(0x5241444d);
    dropHandle(handle);
  });

  test("convertMdastToHastHandle produces valid HAST", () => {
    const mdastHandle = createMdastHandle("# Test\n\nParagraph");
    const hastHandle = convertMdastToHastHandle(mdastHandle);
    const buf = serializeHandle(hastHandle);
    const reader = new HastReader(buf);
    expect(reader.nodeCount).toBeGreaterThan(0);
    dropHandle(hastHandle);
  });

  test("renderHandle produces valid HTML", () => {
    const handle = createHastHandle("**bold**");
    const html = renderHandle(handle);
    dropHandle(handle);
    expect(html).toContain("<strong>");
    expect(html).toContain("bold");
    expect(html).toContain("</strong>");
  });

  test("parseToHtml produces same result as handle pipeline", () => {
    const source = "# Hello\n\nA [link](https://example.com) here.\n\n> blockquote";
    const singleCall = parseToHtml(source, DEFAULT_PARSE_OPTIONS);
    const handle = createHastHandle(source);
    const handleResult = renderHandle(handle);
    dropHandle(handle);
    expect(singleCall).toBe(handleResult);
  });

  test("full pipeline handles HTML entities and special characters", () => {
    const { html } = markdownToHtml('Use `<div>` and `"quotes"` & ampersands');
    expect(html).toContain("&amp;");
    expect(html).toContain("<code>");
  });

  test("full pipeline handles tables", () => {
    const md = "| A | B |\n|---|---|\n| 1 | 2 |";
    const { html } = markdownToHtml(md);
    expect(html).toContain("<table>");
    expect(html).toContain("<th>");
    expect(html).toContain("<td>");
  });

  test("full pipeline handles nested lists", () => {
    const md = "- a\n  - b\n    - c";
    const { html } = markdownToHtml(md);
    expect(html).toContain("<ul>");
    expect(html).toContain("<li>");
  });

  test("HastReader reads correct node count", () => {
    const { reader, handle } = makeHastReader("# Hello\n\nWorld");
    dropHandle(handle);
    expect(reader.nodeCount).toBeGreaterThanOrEqual(5);
  });
});

describe("combined MDAST + HAST plugin scenarios", () => {
  test("MDAST plugin removes heading, HAST tree reflects the removal", () => {
    const { html } = markdownToHtml("# Gone\n\nStays", {
      mdastPlugins: [
        defineMdastPlugin({
          name: "remove-headings",
          heading(_node, ctx) {
            ctx.removeNode(_node);
          },
        }),
      ],
    });
    expect(html).not.toContain("<h1>");
    expect(html).not.toContain("Gone");
    expect(html).toContain("<p>");
    expect(html).toContain("Stays");
  });

  test("MDAST plugin replaces heading → HAST sees paragraph instead of h1", () => {
    const { html } = markdownToHtml("# Was Heading\n\nParagraph", {
      mdastPlugins: [
        defineMdastPlugin({
          name: "heading-to-paragraph",
          heading(node) {
            if (node.type === "heading") {
              return { type: "paragraph", children: node.children };
            }
          },
        }),
      ],
    });
    expect(html).not.toContain("<h1>");
    expect(html).toContain("<p>");
    expect(html).toContain("Was Heading");
  });

  test("HAST visitor can inspect the result of MDAST plugin transforms", () => {
    const { html } = markdownToHtml("See [link](https://example.com) here", {
      mdastPlugins: [
        defineMdastPlugin({
          name: "remove-links",
          link(_node, ctx) {
            ctx.removeNode(_node);
          },
        }),
      ],
    });
    expect(html).not.toContain("<a");
    expect(html).toContain("here");
  });
});

const tagsOf = (nodes: readonly HastNode[] | undefined): string[] =>
  (nodes ?? []).map((n) => (n.type === "element" ? n.tagName : n.type));

describe("<template> content in HAST plugins", () => {
  const md = "<div><template><p>Hi</p></template></div>";
  const features = { rawHtml: true };

  test("visitors do not enter a template's content, like unist-util-visit", () => {
    const seen: string[] = [];
    const plugin = defineHastPlugin({
      name: "tags",
      element: {
        filter: [],
        visit(node) {
          seen.push(node.tagName);
        },
      },
    });
    markdownToHtml(md, { features, hastPlugins: [plugin] });
    expect(seen).toEqual(["div", "template"]);
  });

  test("a matched template has empty children and its content in `content`", () => {
    let children: string[] = [];
    let content: string[] = [];
    const plugin = defineHastPlugin({
      name: "read",
      element: {
        filter: ["template"],
        visit(node) {
          children = tagsOf(node.children);
          content = tagsOf(node.content?.children);
        },
      },
    });
    markdownToHtml(md, { features, hastPlugins: [plugin] });
    expect(children).toEqual([]);
    expect(content).toEqual(["p"]);
  });

  test("a template reached through its parent's children has its content", () => {
    let content: string[] = [];
    const plugin = defineHastPlugin({
      name: "read",
      element: {
        filter: ["div"],
        visit(node) {
          const template = node.children[0];
          if (template?.type === "element") content = tagsOf(template.content?.children);
        },
      },
    });
    markdownToHtml(md, { features, hastPlugins: [plugin] });
    expect(content).toEqual(["p"]);
  });

  test("a spread copy of a matched template keeps its content", () => {
    const plugin = defineHastPlugin({
      name: "spread",
      element: {
        filter: ["template"],
        visit(node, ctx) {
          ctx.replaceNode(node, { ...node, properties: { id: "t" } });
        },
      },
    });
    const { html } = markdownToHtml(md, { features, hastPlugins: [plugin] });
    expect(html).toContain('<template id="t"><p>Hi</p></template>');
  });

  test("appending to a template's content renders inside it", () => {
    const plugin = defineHastPlugin({
      name: "append",
      element: {
        filter: ["template"],
        visit(node, ctx) {
          if (node.content) ctx.appendChild(node.content, h("i", "!"));
        },
      },
    });
    const { html } = markdownToHtml(md, { features, hastPlugins: [plugin] });
    expect(html).toContain("<template><p>Hi</p><i>!</i></template>");
  });

  test("setting a template's children to its own content keeps a single content", () => {
    let children: string[] = [];
    let content: string[] = [];
    const plugins = [
      defineHastPlugin({
        name: "set",
        element: {
          filter: ["template"],
          visit(node, ctx) {
            if (node.content) ctx.setField(node, "children", [node.content]);
          },
        },
      }),
      defineHastPlugin({
        name: "read",
        element: {
          filter: ["template"],
          visit(node) {
            children = tagsOf(node.children);
            content = tagsOf(node.content?.children);
          },
        },
      }),
    ];
    const { html } = markdownToHtml(md, { features, hastPlugins: plugins });
    expect(html).toContain("<template><p>Hi</p></template>");
    expect(children).toEqual([]);
    expect(content).toEqual(["p"]);
  });

  test("setting the content of a template with none adds it", () => {
    const plugins = [
      defineHastPlugin({
        name: "rename",
        element: {
          filter: ["div"],
          visit(node, ctx) {
            ctx.setField(node, "tagName", "template");
          },
        },
      }),
      defineHastPlugin({
        name: "fill",
        element: {
          filter: ["template"],
          visit(node, ctx) {
            if (!node.content) {
              ctx.setField(node, "content", { type: "root", children: [h("i", "x")] });
            }
          },
        },
      }),
    ];
    const { html } = markdownToHtml("<div>a</div>", { features, hastPlugins: plugins });
    expect(html.trim()).toBe("<template><i>x</i></template>");
  });

  const contentEdits: Array<{
    name: string;
    edit: (content: Readonly<HastNode>, ctx: HastVisitorContext) => void;
  }> = [
    { name: "replaceNode", edit: (content, ctx) => ctx.replaceNode(content, h("i", "x")) },
    { name: "insertBefore", edit: (content, ctx) => ctx.insertBefore(content, h("i", "x")) },
    { name: "insertAfter", edit: (content, ctx) => ctx.insertAfter(content, h("i", "x")) },
    { name: "wrapNode", edit: (content, ctx) => ctx.wrapNode(content, h("i")) },
  ];
  for (const { name, edit } of contentEdits) {
    test(`${name} on a template's content throws, as the content is not a child`, () => {
      const plugin = defineHastPlugin({
        name,
        element: {
          filter: ["template"],
          visit(node, ctx) {
            if (node.content) edit(node.content, ctx);
          },
        },
      });
      expect(() => markdownToHtml(md, { features, hastPlugins: [plugin] })).toThrow(
        /template content/,
      );
    });
  }

  test("setting a template's content to anything but a root throws", () => {
    const plugin = defineHastPlugin({
      name: "content",
      element: {
        filter: ["template"],
        visit(node, ctx) {
          // @ts-expect-error a template's content is a root
          ctx.setField(node, "content", h("i", "x"));
        },
      },
    });
    expect(() => markdownToHtml(md, { features, hastPlugins: [plugin] })).toThrow(
      /must be a root node/,
    );
  });

  test("textContent leaves out a template's content, like hast-util-to-string", () => {
    const ours: Record<string, string> = {};
    const reference: Record<string, string> = {};
    const plugin = defineHastPlugin({
      name: "text",
      element: {
        filter: ["div", "template"],
        visit(node, ctx) {
          ours[node.tagName] = ctx.textContent(node);
          reference[node.tagName] = hastToString(node);
          if (node.content) {
            ours.content = ctx.textContent(node.content);
            reference.content = hastToString(node.content);
          }
        },
      },
    });
    markdownToHtml("<div>a<template><p>Hi</p></template>b</div>", {
      features,
      hastPlugins: [plugin],
    });
    expect(ours).toEqual({ div: "ab", template: "", content: "Hi" });
    expect(ours).toEqual(reference);
  });

  test("a template built with hastscript renders its content", () => {
    const plugin = defineHastPlugin({
      name: "replace",
      element: {
        filter: ["div"],
        visit(node, ctx) {
          ctx.replaceNode(node, h("template", h("b", "kept")));
        },
      },
    });
    const { html } = markdownToHtml(md, { features, hastPlugins: [plugin] });
    expect(html).toContain("<template><b>kept</b></template>");
  });
});
