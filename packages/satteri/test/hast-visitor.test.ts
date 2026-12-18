import { describe, test, expect } from "vitest";
import { HastReader } from "../src/hast/hast-reader.js";
import { visitHastHandle, resolveSubscriptions } from "../src/hast/hast-visitor.js";
import { materializeHastTree } from "../src/hast/hast-materializer.js";
import {
  createHastHandle,
  createMdxHastHandle,
  serializeHandle,
  renderHandle,
  getHandleSource,
} from "../src/index.js";
import { defineHastPlugin } from "../src/plugin.js";
import { dropHandle, markdownToHast, markdownToHtml } from "../src/index.js";
import { collect } from "./fixtures.js";
import type { HastNode } from "../src/hast/hast-materializer.js";
import type {
  HastHandle,
  HastParentContent,
  HastVisitorContext,
} from "../src/hast/hast-visitor.js";
import type { Element, ElementContent, Root, RootContent, Text } from "hast";
import type { Position } from "unist";

function setup(source = "# Hello\n\nWorld") {
  const handle = createHastHandle(source);
  const src = getHandleSource(handle);
  return { handle, source: src };
}

describe("visitHastHandle - basic behaviour", () => {
  test("visitor with no subscriptions produces no mutations", () => {
    const { handle, source } = setup();
    const plugin = {};
    const subs = resolveSubscriptions(plugin);
    visitHastHandle(handle, plugin, subs, source, undefined);
    expect(renderHandle(handle)).toContain("Hello");
  });

  test("element() callback fires for each element node", () => {
    const { handle, source } = setup();
    const tags: string[] = [];
    const plugin = {
      element: {
        filter: [] as string[],
        visit(node: HastNode) {
          if (node.type === "element") tags.push(node.tagName);
        },
      },
    };
    const subs = resolveSubscriptions(plugin);
    visitHastHandle(handle, plugin, subs, source, undefined);
    expect(tags).toContain("h1");
    expect(tags).toContain("p");
  });

  test("text() callback fires for each text node", () => {
    const { handle, source } = setup();
    const texts: string[] = [];
    const plugin = {
      text(node: HastNode) {
        if (node.type === "text") texts.push(node.value);
      },
    };
    const subs = resolveSubscriptions(plugin);
    visitHastHandle(handle, plugin, subs, source, undefined);
    expect(texts).toContain("Hello");
    expect(texts).toContain("World");
  });

  test("matched element nodes carry a source position", () => {
    const { handle, source } = setup();
    const positions: Record<string, Position | undefined> = {};
    const plugin = {
      element: {
        filter: [] as string[],
        visit(node: HastNode) {
          if (node.type === "element") positions[node.tagName] = node.position;
        },
      },
    };
    const subs = resolveSubscriptions(plugin);
    visitHastHandle(handle, plugin, subs, source, undefined);
    expect(positions.h1?.start.line).toBe(1);
    expect(positions.h1?.start.column).toBe(1);
    expect(positions.p?.start.line).toBe(3);
  });

  test("matched text nodes carry a source position", () => {
    const { handle, source } = setup();
    const positions: Record<string, Position | undefined> = {};
    const plugin = {
      text(node: HastNode) {
        if (node.type === "text") positions[node.value] = node.position;
      },
    };
    const subs = resolveSubscriptions(plugin);
    visitHastHandle(handle, plugin, subs, source, undefined);
    expect(positions.Hello?.start.line).toBe(1);
    expect(positions.World?.start.line).toBe(3);
  });
});

describe("resolveSubscriptions - malformed filtered visitors", () => {
  test("an element visitor without filter is rejected, naming the plugin and the shape", () => {
    const plugin = { name: "x", element: { visit() {} } };
    expect(() => resolveSubscriptions(plugin as never)).toThrowError(
      /^hast plugin "x": "element" visitors filter by tag\/component name, so each must be an object \{ filter: string\[\], visit: function \}/,
    );
  });

  test("the element function shorthand is rejected", () => {
    const plugin = { name: "shorthand", element() {} };
    expect(() => resolveSubscriptions(plugin as never)).toThrowError(
      /^hast plugin "shorthand": "element" visitors/,
    );
  });

  test("a filtered visitor without visit is rejected, naming the visitor key", () => {
    const plugin = { name: "x", mdxJsxFlowElement: { filter: ["Note"] } };
    expect(() => resolveSubscriptions(plugin as never)).toThrowError(
      /^hast plugin "x": "mdxJsxFlowElement" visitors/,
    );
  });

  test("the error surfaces from markdownToHtml before the compile starts", () => {
    expect(() =>
      markdownToHtml("# Hi", { hastPlugins: [{ name: "x", element: { visit() {} } } as never] }),
    ).toThrowError(/^hast plugin "x": "element" visitors/);
  });
});

describe("visitHastHandle - mutations", () => {
  test("returning a node from element() creates a replace mutation", () => {
    const { handle, source } = setup();
    const plugin = {
      element: {
        filter: ["h1"],
        visit(node: HastNode) {
          if (node.type === "element" && node.tagName === "h1") {
            return {
              type: "element" as const,
              tagName: "h2",
              properties: {},
              children: node.children ?? [],
              data: undefined,
              _nodeId: -1,
            };
          }
        },
      },
    };
    const subs = resolveSubscriptions(plugin);
    visitHastHandle(handle, plugin, subs, source, undefined);
    const html = renderHandle(handle);
    expect(html).toContain("<h2>");
    expect(html).not.toContain("<h1>");
  });

  test("element() may re-parent the visited node into its replacement", () => {
    const { handle, source } = setup("# Hello");
    const plugin = defineHastPlugin({
      name: "reparent-heading-into-div",
      element: {
        filter: ["h1"],
        visit(node) {
          return {
            type: "element",
            tagName: "div",
            properties: {},
            children: [node],
          };
        },
      },
    });
    const subs = resolveSubscriptions(plugin);
    visitHastHandle(handle, plugin, subs, source, undefined);
    const html = renderHandle(handle);
    expect(html.trim()).toBe("<div><h1>Hello</h1></div>");
  });

  test("element() re-parents the visited node alongside a freshly built sibling", () => {
    const { handle, source } = setup("# Hello");
    const plugin = defineHastPlugin({
      name: "reparent-heading-with-anchor",
      element: {
        filter: ["h1"],
        visit(node) {
          return {
            type: "element",
            tagName: "div",
            properties: { className: ["heading-wrapper"] },
            children: [
              node,
              {
                type: "element",
                tagName: "a",
                properties: { href: "#hello" },
                children: [{ type: "text", value: "#" }],
              },
            ],
          };
        },
      },
    });
    const subs = resolveSubscriptions(plugin);
    visitHastHandle(handle, plugin, subs, source, undefined);
    const html = renderHandle(handle);
    expect(html).toContain('<div class="heading-wrapper">');
    expect(html).toContain("<h1>Hello</h1>");
    expect(html).toContain('<a href="#hello">#</a>');
  });

  test("context.removeNode() removes a node", () => {
    const { handle, source } = setup();
    const plugin = {
      element: {
        filter: ["h1"],
        visit(node: HastNode, ctx: HastVisitorContext) {
          ctx.removeNode(node);
        },
      },
    };
    const subs = resolveSubscriptions(plugin);
    visitHastHandle(handle, plugin, subs, source, undefined);
    const html = renderHandle(handle);
    expect(html).not.toContain("<h1>");
    expect(html).toContain("World");
  });

  test("context.setProperty() modifies element attributes", () => {
    const { handle, source } = setup();
    const plugin = {
      element: {
        filter: ["h1"],
        visit(node: HastNode, ctx: HastVisitorContext) {
          ctx.setProperty(node, "id", "title");
        },
      },
    };
    const subs = resolveSubscriptions(plugin);
    visitHastHandle(handle, plugin, subs, source, undefined);
    const html = renderHandle(handle);
    expect(html).toContain('id="title"');
  });

  test("context.setProperty() modifies text node value", () => {
    const { handle, source } = setup("hello");
    const plugin = {
      text(node: HastNode, ctx: HastVisitorContext) {
        ctx.setProperty(node, "value", (node as unknown as { value: string }).value.toUpperCase());
      },
    };
    const subs = resolveSubscriptions(plugin);
    visitHastHandle(handle, plugin, subs, source, undefined);
    const html = renderHandle(handle);
    expect(html).toContain("HELLO");
    expect(html).not.toContain("hello");
  });

  test("context.insertAfter() inserts a sibling element", () => {
    const { handle, source } = setup("# Hello");
    const plugin = {
      element: {
        filter: ["h1"],
        visit(node: HastNode, ctx: HastVisitorContext) {
          ctx.insertAfter(node, {
            type: "element",
            tagName: "hr",
            properties: {},
            children: [],
          });
        },
      },
    };
    const subs = resolveSubscriptions(plugin);
    visitHastHandle(handle, plugin, subs, source, undefined);
    const html = renderHandle(handle);
    expect(html).toContain("<h1>Hello</h1><hr>");
  });

  test("context.wrapNode() wraps an element", () => {
    const { handle, source } = setup("# Hello");
    const plugin = {
      element: {
        filter: ["h1"],
        visit(node: HastNode, ctx: HastVisitorContext) {
          ctx.wrapNode(node, {
            type: "element",
            tagName: "div",
            properties: {},
            children: [],
          });
        },
      },
    };
    const subs = resolveSubscriptions(plugin);
    visitHastHandle(handle, plugin, subs, source, undefined);
    const html = renderHandle(handle);
    expect(html).toContain("<div><h1>Hello</h1></div>");
  });

  test("context.wrapNode() keeps the wrapper's own children after the wrapped node", () => {
    const { handle, source } = setup("# Hello");
    const plugin = {
      element: {
        filter: ["h1"],
        visit(node: HastNode, ctx: HastVisitorContext) {
          ctx.wrapNode(node, {
            type: "element",
            tagName: "div",
            properties: { className: ["heading-wrapper"] },
            children: [
              {
                type: "element",
                tagName: "a",
                properties: { href: "#hello" },
                children: [{ type: "text", value: "#" }],
              },
            ],
          });
        },
      },
    };
    const subs = resolveSubscriptions(plugin);
    visitHastHandle(handle, plugin, subs, source, undefined);
    const html = renderHandle(handle);
    expect(html).toContain(
      '<div class="heading-wrapper"><h1>Hello</h1><a href="#hello">#</a></div>',
    );
  });

  test("context.wrapNode() accepts a raw wrapper, parsed to an element", () => {
    const { handle, source } = setup("# Hello");
    const plugin = defineHastPlugin({
      name: "wrap-h1-in-raw-callout",
      element: {
        filter: ["h1"],
        visit(node, ctx) {
          ctx.wrapNode(node, { raw: '<div class="callout"></div>' });
        },
      },
    });
    const subs = resolveSubscriptions(plugin);
    visitHastHandle(handle, plugin, subs, source, undefined);
    const html = renderHandle(handle);
    expect(html).toContain('<div class="callout"><h1>Hello</h1></div>');
  });

  test("context.wrapNode() accepts the deprecated rawHtml wrapper", () => {
    const { handle, source } = setup("# Hello");
    const plugin = defineHastPlugin({
      name: "wrap-h1-in-raw-html-callout",
      element: {
        filter: ["h1"],
        visit(node, ctx) {
          ctx.wrapNode(node, { rawHtml: '<div class="callout"></div>' });
        },
      },
    });
    const subs = resolveSubscriptions(plugin);
    visitHastHandle(handle, plugin, subs, source, undefined);
    const html = renderHandle(handle);
    expect(html).toContain('<div class="callout"><h1>Hello</h1></div>');
  });

  test("context.wrapNode() keeps a raw wrapper's own children after the wrapped node", () => {
    const { handle, source } = setup("# Hello");
    const plugin = defineHastPlugin({
      name: "wrap-h1-with-anchor",
      element: {
        filter: ["h1"],
        visit(node, ctx) {
          ctx.wrapNode(node, { raw: '<div><a href="#hello">#</a></div>' });
        },
      },
    });
    const subs = resolveSubscriptions(plugin);
    visitHastHandle(handle, plugin, subs, source, undefined);
    const html = renderHandle(handle);
    expect(html).toContain('<div><h1>Hello</h1><a href="#hello">#</a></div>');
  });

  test("context.wrapNode() rejects raw HTML that is not exactly one element", () => {
    for (const raw of ["just text", "<i></i><b></b>", ""]) {
      const { handle, source } = setup("# Hello");
      const plugin = defineHastPlugin({
        name: "wrap-h1-in-raw",
        element: {
          filter: ["h1"],
          visit(node, ctx) {
            ctx.wrapNode(node, { raw });
          },
        },
      });
      const subs = resolveSubscriptions(plugin);
      expect(() => visitHastHandle(handle, plugin, subs, source, undefined), raw).toThrow(
        /exactly one element/,
      );
    }
  });

  test("context.wrapNode() rejects a void element as raw wrapper", () => {
    const { handle, source } = setup("# Hello");
    const plugin = defineHastPlugin({
      name: "wrap-h1-in-void",
      element: {
        filter: ["h1"],
        visit(node, ctx) {
          ctx.wrapNode(node, { raw: '<img src="x.png">' });
        },
      },
    });
    const subs = resolveSubscriptions(plugin);
    expect(() => visitHastHandle(handle, plugin, subs, source, undefined)).toThrow(/void element/);
  });

  test("context.wrapNode() rejects a void element node as the wrapper", () => {
    for (const tagName of ["img", "br"]) {
      const { handle, source } = setup("# Hello");
      const plugin = {
        element: {
          filter: ["h1"],
          visit(node: HastNode, ctx: HastVisitorContext) {
            ctx.wrapNode(node, { type: "element", tagName, properties: {}, children: [] });
          },
        },
      };
      const subs = resolveSubscriptions(plugin);
      expect(() => visitHastHandle(handle, plugin, subs, source, undefined)).toThrow(
        /void element/,
      );
    }
  });

  test("context.wrapNode() accepts every parent-capable HAST type", () => {
    const wrappers: HastParentContent[] = [
      { type: "element", tagName: "div", properties: {}, children: [] },
      { type: "mdxJsxFlowElement", name: "Box", attributes: [], children: [] },
      { type: "mdxJsxTextElement", name: "Badge", attributes: [], children: [] },
    ];
    for (const wrapper of wrappers) {
      const { handle, source } = setup("# Hello");
      const plugin = {
        element: {
          filter: ["h1"],
          visit(node: HastNode, ctx: HastVisitorContext) {
            expect(() => ctx.wrapNode(node, wrapper)).not.toThrow();
          },
        },
      };
      visitHastHandle(handle, plugin, resolveSubscriptions(plugin), source, undefined);
    }
  });

  test("context.wrapNode() wraps a node in an MDX JSX element", () => {
    const handle = createMdxHastHandle("# Hello\n");
    const source = getHandleSource(handle);
    const plugin = {
      element: {
        filter: ["h1"],
        visit(node: HastNode, ctx: HastVisitorContext) {
          ctx.wrapNode(node, {
            type: "mdxJsxFlowElement",
            name: "Callout",
            attributes: [],
            children: [],
          });
        },
      },
    };
    visitHastHandle(handle, plugin, resolveSubscriptions(plugin), source, undefined);
    const tree = materializeHastTree(new HastReader(serializeHandle(handle)));
    const jsx = findHastNode(tree, "mdxJsxFlowElement");
    if (jsx?.type !== "mdxJsxFlowElement") throw new Error("expected mdxJsxFlowElement");
    expect(jsx.name).toBe("Callout");
    const wrapped = jsx.children[0];
    expect(wrapped?.type === "element" && wrapped.tagName).toBe("h1");
  });

  test("context.wrapNode() rejects a leaf node as the wrapper", () => {
    const { handle, source } = setup("# Hello");
    const plugin = {
      element: {
        filter: ["h1"],
        visit(node: HastNode, ctx: HastVisitorContext) {
          expect(() =>
            // @ts-expect-error raw is a leaf, not a wrapNode parent
            ctx.wrapNode(node, { type: "raw", value: "<div></div>" }),
          ).toThrow(/cannot hold children/);
          expect(() =>
            // @ts-expect-error text is a leaf, not a wrapNode parent
            ctx.wrapNode(node, { type: "text", value: "x" }),
          ).toThrow(/cannot hold children/);
        },
      },
    };
    const subs = resolveSubscriptions(plugin);
    visitHastHandle(handle, plugin, subs, source, undefined);
    const html = renderHandle(handle);
    expect(html).toContain("<h1>Hello</h1>");
  });

  test("context.appendChild() adds a child to an element", () => {
    const { handle, source } = setup("# Hello");
    const plugin = {
      element: {
        filter: ["h1"],
        visit(node: HastNode, ctx: HastVisitorContext) {
          ctx.appendChild(node, { type: "text", value: "!" });
        },
      },
    };
    const subs = resolveSubscriptions(plugin);
    visitHastHandle(handle, plugin, subs, source, undefined);
    const html = renderHandle(handle);
    expect(html).toContain("<h1>Hello!</h1>");
  });

  test("context.insertBefore() inserts a sibling before an element", () => {
    const { handle, source } = setup("# Hello");
    const plugin = {
      element: {
        filter: ["h1"],
        visit(node: HastNode, ctx: HastVisitorContext) {
          ctx.insertBefore(node, {
            type: "element",
            tagName: "hr",
            properties: {},
            children: [],
          });
        },
      },
    };
    const subs = resolveSubscriptions(plugin);
    visitHastHandle(handle, plugin, subs, source, undefined);
    const html = renderHandle(handle);
    expect(html).toContain("<hr><h1>Hello</h1>");
  });

  test("context.prependChild() adds a child at the start of an element", () => {
    const { handle, source } = setup("# Hello");
    const plugin = {
      element: {
        filter: ["h1"],
        visit(node: HastNode, ctx: HastVisitorContext) {
          ctx.prependChild(node, { type: "text", value: ">> " });
        },
      },
    };
    const subs = resolveSubscriptions(plugin);
    visitHastHandle(handle, plugin, subs, source, undefined);
    const html = renderHandle(handle);
    expect(html).toContain("<h1>&gt;&gt; Hello</h1>");
  });

  test("context.replaceNode() replaces a node via context method", () => {
    const { handle, source } = setup("# Hello");
    const plugin = {
      element: {
        filter: ["h1"],
        visit(node: HastNode, ctx: HastVisitorContext) {
          ctx.replaceNode(node, {
            type: "element",
            tagName: "h3",
            properties: {},
            children: [{ type: "text", value: "Replaced" }],
          });
        },
      },
    };
    const subs = resolveSubscriptions(plugin);
    visitHastHandle(handle, plugin, subs, source, undefined);
    const html = renderHandle(handle);
    expect(html).toContain("<h3>Replaced</h3>");
    expect(html).not.toContain("<h1>");
  });

  test("context.replaceNode() swaps a node for an array, in order", () => {
    const { handle, source } = setup("# Hello");
    const plugin = defineHastPlugin({
      name: "explode-heading",
      element: {
        filter: ["h1"],
        visit(node, ctx) {
          ctx.replaceNode(node, [
            { type: "element", tagName: "h2", properties: {}, children: [] },
            { type: "comment", value: "mid" },
            { type: "element", tagName: "hr", properties: {}, children: [] },
          ]);
        },
      },
    });
    visitHastHandle(handle, plugin, resolveSubscriptions(plugin), source, undefined);
    const html = renderHandle(handle);
    expect(html.trim()).toBe("<h2></h2><!--mid--><hr>");
  });

  test("an array replacement passes the target's children through as refs", () => {
    const { handle, source } = setup("[hello **bold**](/x)");
    const plugin = defineHastPlugin({
      name: "unwrap-link",
      element: {
        filter: ["a"],
        visit(node, ctx) {
          ctx.replaceNode(node, [
            { type: "element", tagName: "span", properties: {}, children: node.children },
            { type: "text", value: "!" },
          ]);
        },
      },
    });
    visitHastHandle(handle, plugin, resolveSubscriptions(plugin), source, undefined);
    expect(renderHandle(handle)).toContain("<span>hello <strong>bold</strong></span>!");
  });

  test("an array replacement may splice the target back in as a nested ref", () => {
    const { handle, source } = setup("# Hello");
    const plugin = defineHastPlugin({
      name: "wrap-and-rule",
      element: {
        filter: ["h1"],
        visit(node, ctx) {
          ctx.replaceNode(node, [
            { type: "element", tagName: "div", properties: {}, children: [node] },
            { type: "element", tagName: "hr", properties: {}, children: [] },
          ]);
        },
      },
    });
    visitHastHandle(handle, plugin, resolveSubscriptions(plugin), source, undefined);
    expect(renderHandle(handle).trim()).toBe("<div><h1>Hello</h1></div><hr>");
  });

  test("an array replacement lands between sibling inserts on the same node", () => {
    const { handle, source } = setup("# Hello");
    const plugin = defineHastPlugin({
      name: "surround-and-replace",
      element: {
        filter: ["h1"],
        visit(node, ctx) {
          ctx.insertAfter(node, { type: "comment", value: "after" });
          ctx.insertBefore(node, { type: "comment", value: "before" });
          ctx.replaceNode(node, [
            { type: "element", tagName: "h2", properties: {}, children: [] },
            { type: "element", tagName: "h3", properties: {}, children: [] },
          ]);
        },
      },
    });
    visitHastHandle(handle, plugin, resolveSubscriptions(plugin), source, undefined);
    expect(renderHandle(handle).trim()).toBe("<!--before--><h2></h2><h3></h3><!--after-->");
  });

  test("context.replaceNode() with an empty array drops the node, like removeNode", () => {
    const { handle, source } = setup("# Hello\n\nWorld");
    const plugin = defineHastPlugin({
      name: "replace-with-nothing",
      element: {
        filter: ["h1"],
        visit(node, ctx) {
          ctx.replaceNode(node, []);
        },
      },
    });
    visitHastHandle(handle, plugin, resolveSubscriptions(plugin), source, undefined);
    const html = renderHandle(handle);
    expect(html).not.toContain("<h1>");
    expect(html).toContain("World");
  });

  test("a single-element array replacement behaves like the scalar form", () => {
    const { handle, source } = setup("# Hello");
    const plugin = defineHastPlugin({
      name: "replace-with-one",
      element: {
        filter: ["h1"],
        visit(node, ctx) {
          ctx.replaceNode(node, [
            {
              type: "element",
              tagName: "h2",
              properties: {},
              children: [{ type: "text", value: "Hi" }],
            },
          ]);
        },
      },
    });
    visitHastHandle(handle, plugin, resolveSubscriptions(plugin), source, undefined);
    expect(renderHandle(handle).trim()).toBe("<h2>Hi</h2>");
  });

  test("an array replacement accepts a raw node alongside elements", () => {
    const { handle, source } = setup("# Hello");
    const plugin = defineHastPlugin({
      name: "raw-in-list",
      element: {
        filter: ["h1"],
        visit(node, ctx) {
          ctx.replaceNode(node, [
            { type: "raw", value: "<hr>" },
            { type: "element", tagName: "h2", properties: {}, children: [] },
          ]);
        },
      },
    });
    visitHastHandle(handle, plugin, resolveSubscriptions(plugin), source, undefined);
    expect(renderHandle(handle).trim()).toBe("<hr><h2></h2>");
  });

  test("mutations work on child nodes accessed via node.children", () => {
    const { handle, source } = setup("# Hello");
    const plugin = {
      element: {
        filter: ["h1"],
        visit(node: HastNode, ctx: HastVisitorContext) {
          const textChild = "children" in node ? node.children?.[0] : undefined;
          if (textChild) {
            ctx.insertAfter(textChild, { type: "text", value: " World" });
          }
        },
      },
    };
    const subs = resolveSubscriptions(plugin);
    visitHastHandle(handle, plugin, subs, source, undefined);
    const html = renderHandle(handle);
    expect(html).toContain("<h1>Hello World</h1>");
  });

  test("context.setProperty(node, 'children', ...) replaces an element's children", () => {
    const { handle, source } = setup("# Hello");
    const plugin = defineHastPlugin({
      name: "replace-heading-children",
      element: {
        filter: ["h1"],
        visit(node, ctx) {
          ctx.setProperty(node, "children", [{ type: "text", value: "New heading" }]);
        },
      },
    });
    const subs = resolveSubscriptions(plugin);
    visitHastHandle(handle, plugin, subs, source, undefined);
    const html = renderHandle(handle);
    expect(html).toContain("<h1>New heading</h1>");
  });

  test("context.setProperty 'children' composes with a scalar setProperty on the same node", () => {
    const { handle, source } = setup("# Hello");
    const plugin = defineHastPlugin({
      name: "set-id-and-replace-children",
      element: {
        filter: ["h1"],
        visit(node, ctx) {
          ctx.setProperty(node, "id", "title");
          ctx.setProperty(node, "children", [{ type: "text", value: "Hi" }]);
        },
      },
    });
    const subs = resolveSubscriptions(plugin);
    visitHastHandle(handle, plugin, subs, source, undefined);
    const html = renderHandle(handle);
    expect(html).toContain(`<h1 id="title">Hi</h1>`);
  });

  test("a child getter throwing during 'children' encoding leaves the buffer usable", () => {
    const { handle, source } = setup("# Hello");
    const plugin = defineHastPlugin({
      name: "throwing-children-encode",
      element: {
        filter: ["h1"],
        visit(node, ctx) {
          expect(() =>
            ctx.setProperty(node, "children", [
              {
                get type(): "text" {
                  throw new Error("boom");
                },
                value: "x",
              },
            ]),
          ).toThrow("boom");
          ctx.setProperty(node, "children", [{ type: "text", value: "Recovered" }]);
        },
      },
    });
    const subs = resolveSubscriptions(plugin);
    visitHastHandle(handle, plugin, subs, source, undefined);
    const html = renderHandle(handle);
    expect(html).toContain("<h1>Recovered</h1>");
  });

  test("walk-path materialized nodes are frozen against plugin mutation", () => {
    const { handle, source } = setup("# Hello");
    let vandalRan = false;
    const vandal = defineHastPlugin({
      name: "vandal",
      element: {
        filter: ["h1"],
        visit(node, ctx) {
          vandalRan = true;
          const parent = ctx.parent(node);
          if (!parent) throw new Error("h1 must have a parent");
          const h1 = parent.children.find((c) => c.type === "element") as Element;
          const text = h1.children[0] as Text;
          expect(Object.isFrozen(parent)).toBe(true);
          expect(Object.isFrozen(h1)).toBe(true);
          expect(() => {
            (h1 as { tagName: string }).tagName = "h2";
          }).toThrow(TypeError);
          expect(() => {
            h1.properties.id = "corrupted";
          }).toThrow(TypeError);
          expect(() => {
            (text as { value: string }).value = "corrupted";
          }).toThrow(TypeError);
        },
      },
    });
    const subs = resolveSubscriptions(vandal);
    visitHastHandle(handle, vandal, subs, source, undefined);
    expect(vandalRan).toBe(true);

    let witnessRan = false;
    const witness = defineHastPlugin({
      name: "witness",
      element: {
        filter: ["h1"],
        visit(node, ctx) {
          witnessRan = true;
          const parent = ctx.parent(node);
          expect(parent).toBeDefined();
          const h1 = parent!.children.find((c) => c.type === "element") as Element;
          expect((h1.children[0] as Text).value).toBe("Hello");
        },
      },
    });
    visitHastHandle(handle, witness, resolveSubscriptions(witness), source, undefined);
    expect(witnessRan).toBe(true);
    expect(renderHandle(handle)).toContain("<h1>Hello</h1>");
  });

  test("frozen cache: children arrays reject push and stay intact for later reads", () => {
    const { handle, source } = setup("# Hello");
    let ran = false;
    const vandal = defineHastPlugin({
      name: "children-array-vandal",
      element: {
        filter: ["h1"],
        visit(node, ctx) {
          ran = true;
          const parent = ctx.parent(node);
          if (!parent) throw new Error("h1 must have a parent");
          const children = parent.children;
          expect(Object.isFrozen(children)).toBe(true);
          expect(() => {
            (children as ElementContent[]).push({ type: "text", value: "junk" });
          }).toThrow(TypeError);
          expect(parent.children).toBe(children);
          expect(parent.children.length).toBe(1);
        },
      },
    });
    visitHastHandle(handle, vandal, resolveSubscriptions(vandal), source, undefined);
    expect(ran).toBe(true);
    expect(renderHandle(handle)).toContain("<h1>Hello</h1>");
  });

  test("containers are frozen at construction: tagName write throws before children are read", () => {
    const { handle, source } = setup("*Hello* world");
    let ran = false;
    const plugin = defineHastPlugin({
      name: "eager-freeze-probe",
      element: {
        filter: ["em"],
        visit(node, ctx) {
          ran = true;
          const parent = ctx.parent(node) as Element;
          expect(parent.tagName).toBe("p");
          expect(Object.isFrozen(parent)).toBe(true);
          expect(() => {
            (parent as { tagName: string }).tagName = "div";
          }).toThrow(TypeError);
          expect(parent.children.some((c) => c.type === "element")).toBe(true);
        },
      },
    });
    visitHastHandle(handle, plugin, resolveSubscriptions(plugin), source, undefined);
    expect(ran).toBe(true);
    expect(renderHandle(handle)).toContain("<em>Hello</em>");
  });

  test("stub property writes throw on both cold and hot paths", () => {
    const { handle, source } = setup("a *b*");
    let ran = false;
    const plugin = defineHastPlugin({
      name: "stub-write-probe",
      element: {
        filter: ["p"],
        visit(node) {
          ran = true;
          if (node.type !== "element") throw new Error("expected element");
          const [first, em] = node.children as [Text, Element];
          expect(() => {
            (first as { value: string }).value = "X";
          }).toThrow(TypeError);
          expect(first.value).toBe("a ");
          expect(() => {
            (first as { value: string }).value = "Y";
          }).toThrow(TypeError);
          expect(first.value).toBe("a ");
          const emText = em.children[0] as Text;
          expect(Object.isFrozen(emText)).toBe(true);
          expect(() => {
            (emText as { value: string }).value = "Z";
          }).toThrow(TypeError);
          expect(emText.value).toBe("b");
        },
      },
    });
    visitHastHandle(handle, plugin, resolveSubscriptions(plugin), source, undefined);
    expect(ran).toBe(true);
    expect(renderHandle(handle)).toContain("a <em>b</em>");
  });

  test("materialized node positions are deep-frozen", () => {
    const { handle, source } = setup("# Hello");
    let ran = false;
    const plugin = defineHastPlugin({
      name: "position-freeze-probe",
      element: {
        filter: ["h1"],
        visit(node, ctx) {
          ran = true;
          const parent = ctx.parent(node);
          if (!parent) throw new Error("h1 must have a parent");
          const h1 = parent.children[0] as Element;
          const pos = h1.position as Position;
          expect(pos).toBeDefined();
          expect(Object.isFrozen(pos)).toBe(true);
          expect(Object.isFrozen(pos.start)).toBe(true);
          expect(Object.isFrozen(pos.end)).toBe(true);
          expect(() => {
            (pos.start as { line: number }).line = 999;
          }).toThrow(TypeError);
          expect(pos.start.line).toBe(1);
        },
      },
    });
    visitHastHandle(handle, plugin, resolveSubscriptions(plugin), source, undefined);
    expect(ran).toBe(true);
  });

  test("context.setProperty(node, 'children', ...) preserves the element's properties", () => {
    const { handle, source } = setup("[x](https://example.com)");
    const plugin = defineHastPlugin({
      name: "replace-anchor-children",
      element: {
        filter: ["a"],
        visit(node, ctx) {
          ctx.setProperty(node, "children", [{ type: "text", value: "Y" }]);
        },
      },
    });
    const subs = resolveSubscriptions(plugin);
    visitHastHandle(handle, plugin, subs, source, undefined);
    const html = renderHandle(handle);
    expect(html).toContain(`<a href="https://example.com">Y</a>`);
  });

  test("context.insertChildAt() prepends at index 0", () => {
    const { handle, source } = setup("# Hello");
    const plugin = defineHastPlugin({
      name: "prepend-marker-at-index-0",
      element: {
        filter: ["h1"],
        visit(node, ctx) {
          ctx.insertChildAt(node, 0, { type: "text", value: ">> " });
        },
      },
    });
    const subs = resolveSubscriptions(plugin);
    visitHastHandle(handle, plugin, subs, source, undefined);
    const html = renderHandle(handle);
    expect(html).toContain("<h1>&gt;&gt; Hello</h1>");
  });

  test("context.removeChildAt() removes the index-th child of an element", () => {
    const { handle, source } = setup("# Hello");
    const plugin = defineHastPlugin({
      name: "remove-first-child",
      element: {
        filter: ["h1"],
        visit(node, ctx) {
          ctx.removeChildAt(node, 0);
        },
      },
    });
    const subs = resolveSubscriptions(plugin);
    visitHastHandle(handle, plugin, subs, source, undefined);
    const html = renderHandle(handle);
    expect(html).toContain("<h1></h1>");
  });

  test("context.appendChild() accepts an array of nodes on an element, in order", () => {
    const { handle, source } = setup("# Hello");
    const plugin = defineHastPlugin({
      name: "append-text-array",
      element: {
        filter: ["h1"],
        visit(node, ctx) {
          ctx.appendChild(node, [
            { type: "text", value: " A" },
            { type: "text", value: " B" },
          ]);
        },
      },
    });
    const subs = resolveSubscriptions(plugin);
    visitHastHandle(handle, plugin, subs, source, undefined);
    const html = renderHandle(handle);
    expect(html).toContain("<h1>Hello A B</h1>");
  });

  test("context.insertChildAt() inserts before the index-th child of an element", () => {
    const { handle, source } = setup("# Hello *world*");
    const plugin = defineHastPlugin({
      name: "insert-before-second-child",
      element: {
        filter: ["h1"],
        visit(node, ctx) {
          ctx.insertChildAt(node, 1, { type: "text", value: "X" });
        },
      },
    });
    const subs = resolveSubscriptions(plugin);
    visitHastHandle(handle, plugin, subs, source, undefined);
    const html = renderHandle(handle);
    expect(html).toContain("<h1>Hello X<em>world</em></h1>");
  });

  test("context.insertChildAt() appends past the end", () => {
    const { handle, source } = setup("# Hello");
    const plugin = defineHastPlugin({
      name: "append-via-clamped-index",
      element: {
        filter: ["h1"],
        visit(node, ctx) {
          ctx.insertChildAt(node, 99, { type: "text", value: "!" });
        },
      },
    });
    const subs = resolveSubscriptions(plugin);
    visitHastHandle(handle, plugin, subs, source, undefined);
    const html = renderHandle(handle);
    expect(html).toContain("<h1>Hello!</h1>");
  });

  test("context.insertChildAt() accepts an array, keeping order at the index", () => {
    const { handle, source } = setup("# Hello *world*");
    const plugin = defineHastPlugin({
      name: "insert-array-between-children",
      element: {
        filter: ["h1"],
        visit(node, ctx) {
          ctx.insertChildAt(node, 1, [
            { type: "text", value: "X" },
            { type: "text", value: "Y" },
          ]);
        },
      },
    });
    const subs = resolveSubscriptions(plugin);
    visitHastHandle(handle, plugin, subs, source, undefined);
    const html = renderHandle(handle);
    expect(html).toContain("<h1>Hello XY<em>world</em></h1>");
  });

  test("context.insertChildAt() counts a negative index from the end, stopping at the start", () => {
    const { handle, source } = setup("# Hello *world*");
    const plugin = defineHastPlugin({
      name: "insert-at-negative-index",
      element: {
        filter: ["h1"],
        visit(node, ctx) {
          ctx.insertChildAt(node, -1, { type: "text", value: "X" });
          ctx.insertChildAt(node, -3, { type: "text", value: ">> " });
        },
      },
    });
    const subs = resolveSubscriptions(plugin);
    visitHastHandle(handle, plugin, subs, source, undefined);
    const html = renderHandle(handle);
    expect(html).toContain("<h1>&gt;&gt; Hello X<em>world</em></h1>");
  });

  test("context.setProperty(node, 'children', ...) keeps reused children", () => {
    const { handle, source } = setup("# Hello");
    const plugin = defineHastPlugin({
      name: "replace-children-keep-original",
      element: {
        filter: ["h1"],
        visit(node, ctx) {
          const original = node.children[0];
          if (original) {
            ctx.setProperty(node, "children", [{ type: "text", value: "> " }, original]);
          }
        },
      },
    });
    const subs = resolveSubscriptions(plugin);
    visitHastHandle(handle, plugin, subs, source, undefined);
    const html = renderHandle(handle);
    expect(html).toContain("<h1>&gt; Hello</h1>");
  });

  test("context.setProperty(node, 'children', []) clears the children", () => {
    const { handle, source } = setup("# Hello");
    const plugin = defineHastPlugin({
      name: "clear-children",
      element: {
        filter: ["h1"],
        visit(node, ctx) {
          ctx.setProperty(node, "children", []);
        },
      },
    });
    const subs = resolveSubscriptions(plugin);
    visitHastHandle(handle, plugin, subs, source, undefined);
    const html = renderHandle(handle);
    expect(html).toContain("<h1></h1>");
  });

  test("context.removeChildAt() counts a negative index from the end and ignores one out of range", () => {
    const { handle, source } = setup("# Hello *world*");
    const plugin = defineHastPlugin({
      name: "remove-child-at-negative-index",
      element: {
        filter: ["h1"],
        visit(node, ctx) {
          ctx.removeChildAt(node, 9);
          ctx.removeChildAt(node, -1);
        },
      },
    });
    const subs = resolveSubscriptions(plugin);
    visitHastHandle(handle, plugin, subs, source, undefined);
    const html = renderHandle(handle);
    expect(html).toContain("<h1>Hello </h1>");
  });

  test("context.insertBefore() accepts an array of siblings", () => {
    const { handle, source } = setup("# Hello\n\nWorld");
    const plugin = defineHastPlugin({
      name: "insert-two-hr-before",
      element: {
        filter: ["h1"],
        visit(node, ctx) {
          ctx.insertBefore(node, [
            { type: "element", tagName: "hr", properties: {}, children: [] },
            { type: "element", tagName: "hr", properties: {}, children: [] },
          ]);
        },
      },
    });
    const subs = resolveSubscriptions(plugin);
    visitHastHandle(handle, plugin, subs, source, undefined);
    const html = renderHandle(handle);
    expect((html.match(/<hr>/g) ?? []).length).toBe(2);
    expect(html.lastIndexOf("<hr>")).toBeLessThan(html.indexOf("<h1>"));
  });

  test("context.insertAfter() accepts an array of siblings", () => {
    const { handle, source } = setup("# Hello\n\nWorld");
    const plugin = defineHastPlugin({
      name: "insert-two-hr-after",
      element: {
        filter: ["h1"],
        visit(node, ctx) {
          ctx.insertAfter(node, [
            { type: "element", tagName: "hr", properties: {}, children: [] },
            { type: "element", tagName: "hr", properties: {}, children: [] },
          ]);
        },
      },
    });
    const subs = resolveSubscriptions(plugin);
    visitHastHandle(handle, plugin, subs, source, undefined);
    const html = renderHandle(handle);
    expect((html.match(/<hr>/g) ?? []).length).toBe(2);
    expect(html.indexOf("<hr>")).toBeGreaterThan(html.indexOf("<h1>"));
  });

  test("context.prependChild() accepts an array of nodes, in order", () => {
    const { handle, source } = setup("# Hello");
    const plugin = defineHastPlugin({
      name: "prepend-text-array",
      element: {
        filter: ["h1"],
        visit(node, ctx) {
          ctx.prependChild(node, [
            { type: "text", value: "A " },
            { type: "text", value: "B " },
          ]);
        },
      },
    });
    const subs = resolveSubscriptions(plugin);
    visitHastHandle(handle, plugin, subs, source, undefined);
    const html = renderHandle(handle);
    expect(html).toContain("<h1>A B Hello</h1>");
  });

  test("context mutations reject plugin-built nodes, which have no id here", () => {
    const { handle, source } = setup();
    const plugin = defineHastPlugin({
      name: "remove-fresh-node",
      element: {
        filter: ["h1"],
        visit(_node, ctx) {
          ctx.removeNode({ type: "text", value: "x" });
        },
      },
    });
    expect(() =>
      visitHastHandle(handle, plugin, resolveSubscriptions(plugin), source, undefined),
    ).toThrow(/is not in the tree being edited/);
  });
});

describe("visitHastHandle - diagnostics", () => {
  test("context.report() collects diagnostics", () => {
    const { handle, source } = setup();
    let diags: { message: string; severity: string }[] = [];
    const plugin = {
      element: {
        filter: ["h1"],
        visit(node: HastNode, ctx: HastVisitorContext) {
          ctx.report({ message: "heading found", node, severity: "info" });
          diags = ctx.getDiagnostics();
        },
      },
    };
    const subs = resolveSubscriptions(plugin);
    visitHastHandle(handle, plugin, subs, source, undefined);
    expect(diags.length).toBe(1);
    expect(diags[0]!.message).toBe("heading found");
    expect(diags[0]!.severity).toBe("info");
  });
});

describe("visitHastHandle - context", () => {
  test("ctx.source and ctx.fileURL are available", () => {
    const handle = createHastHandle("# Hello\n\nWorld");
    const originalSource = "# Hello\n\nWorld";
    let capturedSource = "";
    let capturedFileURL: URL | undefined;
    const plugin = {
      element: {
        filter: ["h1"],
        visit(_node: HastNode, ctx: HastVisitorContext) {
          capturedSource = ctx.source;
          capturedFileURL = ctx.fileURL;
        },
      },
    };
    const subs = resolveSubscriptions(plugin);
    visitHastHandle(handle, plugin, subs, originalSource, new URL("file:///project/test.md"));
    expect(capturedSource).toBe("# Hello\n\nWorld");
    expect(capturedFileURL?.href).toBe("file:///project/test.md");
  });

  test("ctx.textContent() returns concatenated text", () => {
    const { handle, source } = setup();
    let text = "";
    const plugin = {
      element: {
        filter: ["h1"],
        visit(node: HastNode, ctx: HastVisitorContext) {
          text = ctx.textContent(node);
        },
      },
    };
    const subs = resolveSubscriptions(plugin);
    visitHastHandle(handle, plugin, subs, source, undefined);
    expect(text).toBe("Hello");
  });

  test("code fence data.lang and data.meta are available on code elements", () => {
    const handle = createHastHandle("```typescript {highlight=[1]}\nconst x = 1;\n```");
    const source = "```typescript {highlight=[1]}\nconst x = 1;\n```";
    let lang: string | undefined;
    let meta: string | undefined;
    const plugin = {
      element: {
        filter: ["code"],
        visit(node: HastNode) {
          if (node.type === "element") {
            lang = (node.data as Record<string, string> | null)?.lang;
            meta = (node.data as Record<string, string> | null)?.meta;
          }
        },
      },
    };
    const subs = resolveSubscriptions(plugin);
    visitHastHandle(handle, plugin, subs, source, undefined);
    expect(lang).toBe("typescript");
    expect(meta).toBe("{highlight=[1]}");
  });

  test("code fence data flows through child resolution", () => {
    const handle = createHastHandle("```js\ncode\n```");
    const source = "```js\ncode\n```";
    let childLang: string | undefined;
    const plugin = {
      element: {
        filter: ["pre"],
        visit(node: HastNode) {
          if (node.type === "element") {
            const code = node.children?.[0];
            if (code?.type === "element" && code.tagName === "code") {
              childLang = (code.data as Record<string, string> | null)?.lang;
            }
          }
        },
      },
    };
    const subs = resolveSubscriptions(plugin);
    visitHastHandle(handle, plugin, subs, source, undefined);
    expect(childLang).toBe("js");
  });
});

describe("materializeHastTree", () => {
  test("materializes a tree from a HAST buffer", () => {
    const handle = createHastHandle("# Hello\n\nWorld");
    const reader = new HastReader(serializeHandle(handle));
    const tree = materializeHastTree(reader);
    expect(tree.type).toBe("root");
    if (tree.type !== "root") throw new Error("expected root");
    expect(tree.children).toBeDefined();
    expect(tree.children.length).toBeGreaterThan(0);
  });

  test("element nodes have tagName and properties", () => {
    const handle = createHastHandle("# Hello\n\nWorld");
    const reader = new HastReader(serializeHandle(handle));
    const tree = materializeHastTree(reader);
    if (tree.type !== "root") throw new Error("expected root");
    const h1 = tree.children.find(
      (n): n is Extract<HastNode, { type: "element" }> =>
        n.type === "element" && n.tagName === "h1",
    );
    expect(h1).toBeDefined();
    expect(h1!.type).toBe("element");
    expect(h1!.properties).toBeDefined();
  });

  test("text nodes have value", () => {
    const handle = createHastHandle("# Hello\n\nWorld");
    const reader = new HastReader(serializeHandle(handle));
    const tree = materializeHastTree(reader);
    if (tree.type !== "root") throw new Error("expected root");
    const h1 = tree.children.find(
      (n): n is Extract<HastNode, { type: "element" }> =>
        n.type === "element" && n.tagName === "h1",
    );
    expect(h1).toBeDefined();
    const textNode = h1!.children[0]!;
    expect(textNode.type).toBe("text");
    if (textNode.type === "text") {
      expect(textNode.value).toBe("Hello");
    }
  });
});

function findHastNode(node: HastNode, type: string): HastNode | null {
  if (node.type === type) return node;
  if ("children" in node && node.children) {
    for (const child of node.children) {
      const found = findHastNode(child as HastNode, type);
      if (found) return found;
    }
  }
  return null;
}

describe("MDX JSX attributes on HAST nodes", () => {
  test("self-closing element with no attributes", () => {
    const buf = serializeHandle(createMdxHastHandle("<Component />\n"));
    const reader = new HastReader(buf);
    const tree = materializeHastTree(reader);
    const jsx = findHastNode(tree, "mdxJsxFlowElement");
    expect(jsx).not.toBeNull();
    if (!jsx || jsx.type !== "mdxJsxFlowElement") throw new Error("expected mdxJsxFlowElement");
    expect(jsx.name).toBe("Component");
    expect(jsx.attributes).toEqual([]);
  });

  test("element with string literal attribute", () => {
    const buf = serializeHandle(createMdxHastHandle('<Component foo="bar" />\n'));
    const reader = new HastReader(buf);
    const tree = materializeHastTree(reader);
    const jsx = findHastNode(tree, "mdxJsxFlowElement");
    if (jsx?.type !== "mdxJsxFlowElement") throw new Error("expected mdxJsxFlowElement");
    expect(jsx.name).toBe("Component");
    expect(jsx.attributes).toEqual([{ type: "mdxJsxAttribute", name: "foo", value: "bar" }]);
  });

  test("element with boolean attribute", () => {
    const buf = serializeHandle(createMdxHastHandle("<Component disabled />\n"));
    const reader = new HastReader(buf);
    const tree = materializeHastTree(reader);
    const jsx = findHastNode(tree, "mdxJsxFlowElement");
    if (jsx?.type !== "mdxJsxFlowElement") throw new Error("expected mdxJsxFlowElement");
    expect(jsx.attributes).toEqual([{ type: "mdxJsxAttribute", name: "disabled", value: null }]);
  });

  test("element with expression attribute", () => {
    const buf = serializeHandle(createMdxHastHandle("<Component count={42} />\n"));
    const reader = new HastReader(buf);
    const tree = materializeHastTree(reader);
    const jsx = findHastNode(tree, "mdxJsxFlowElement");
    if (jsx?.type !== "mdxJsxFlowElement") throw new Error("expected mdxJsxFlowElement");
    expect(jsx.attributes).toEqual([
      {
        type: "mdxJsxAttribute",
        name: "count",
        value: { type: "mdxJsxAttributeValueExpression", value: "42" },
      },
    ]);
  });

  test("element with spread attribute", () => {
    const buf = serializeHandle(createMdxHastHandle("<Component {...props} />\n"));
    const reader = new HastReader(buf);
    const tree = materializeHastTree(reader);
    const jsx = findHastNode(tree, "mdxJsxFlowElement");
    if (jsx?.type !== "mdxJsxFlowElement") throw new Error("expected mdxJsxFlowElement");
    expect(jsx.attributes).toEqual([{ type: "mdxJsxExpressionAttribute", value: "...props" }]);
  });

  test("element with multiple mixed attributes", () => {
    const buf = serializeHandle(createMdxHastHandle('<Component a="1" b={2} c {...d} />\n'));
    const reader = new HastReader(buf);
    const tree = materializeHastTree(reader);
    const jsx = findHastNode(tree, "mdxJsxFlowElement");
    if (jsx?.type !== "mdxJsxFlowElement") throw new Error("expected mdxJsxFlowElement");
    expect(jsx.attributes).toHaveLength(4);
    expect(jsx.attributes[0]).toEqual({
      type: "mdxJsxAttribute",
      name: "a",
      value: "1",
    });
    expect(jsx.attributes[1]).toEqual({
      type: "mdxJsxAttribute",
      name: "b",
      value: { type: "mdxJsxAttributeValueExpression", value: "2" },
    });
    expect(jsx.attributes[2]).toEqual({
      type: "mdxJsxAttribute",
      name: "c",
      value: null,
    });
    expect(jsx.attributes[3]).toEqual({
      type: "mdxJsxExpressionAttribute",
      value: "...d",
    });
  });
});

describe("mdxjsEsm visitor", () => {
  test("mdxjsEsm callback receives import statement value", () => {
    const handle = createMdxHastHandle("import Foo from './foo'\n\n# Hello\n");
    const source = getHandleSource(handle);
    const values: string[] = [];
    const plugin = {
      mdxjsEsm(node: HastNode) {
        if ("value" in node && typeof node.value === "string") {
          values.push(node.value);
        }
      },
    };
    const subs = resolveSubscriptions(plugin);
    visitHastHandle(handle, plugin, subs, source, undefined);
    expect(values.length).toBe(1);
    expect(values[0]).toContain("import Foo from");
  });

  test("mdxjsEsm callback receives export statement value", () => {
    const handle = createMdxHastHandle("export const x = 1\n\n# Hello\n");
    const source = getHandleSource(handle);
    const values: string[] = [];
    const plugin = {
      mdxjsEsm(node: HastNode) {
        if ("value" in node && typeof node.value === "string") {
          values.push(node.value);
        }
      },
    };
    const subs = resolveSubscriptions(plugin);
    visitHastHandle(handle, plugin, subs, source, undefined);
    expect(values.length).toBe(1);
    expect(values[0]).toContain("export const x");
  });
});

describe("visitHastHandle - lazy children lifecycle", () => {
  test("async visitor reads `.children` in a deferred callback", async () => {
    const { handle, source } = setup();
    let firstChild: ElementContent | undefined;
    const plugin = defineHastPlugin({
      name: "async-children-read",
      element: {
        filter: ["h1"],
        async visit(node) {
          await new Promise((r) => setTimeout(r, 1));
          firstChild = node.children[0];
        },
      },
    });
    const result = visitHastHandle(handle, plugin, resolveSubscriptions(plugin), source, undefined);
    expect(result).toBeInstanceOf(Promise);
    await result;
    expect(firstChild).toMatchObject({ type: "text", value: "Hello" });
  });

  test("a node retained past a non-mutating pass keeps pass-time children readable", () => {
    const { handle, source } = setup();
    let retained: Readonly<Element> | undefined;
    const plugin = defineHastPlugin({
      name: "retain-h1",
      element: {
        filter: ["h1"],
        visit(node) {
          retained = node;
        },
      },
    });
    visitHastHandle(handle, plugin, resolveSubscriptions(plugin), source, undefined);
    expect(retained).toBeDefined();
    expect(retained!.children[0]).toMatchObject({ type: "text", value: "Hello" });
  });

  test("a retained node keeps `.children` readable after an async pass settles", async () => {
    const { handle, source } = setup();
    let retained: Readonly<Element> | undefined;
    const plugin = defineHastPlugin({
      name: "retain-h1-async",
      element: {
        filter: ["h1"],
        async visit(node) {
          await new Promise((r) => setTimeout(r, 1));
          retained = node;
        },
      },
    });
    await visitHastHandle(handle, plugin, resolveSubscriptions(plugin), source, undefined);
    expect(retained!.children[0]).toMatchObject({ type: "text", value: "Hello" });
  });

  test("an in-pass deep read pins the snapshot: retained nodes survive a later mutating pass", () => {
    const { handle, source } = setup("# Hello\n\nWorld");
    let retainedP: Readonly<Element> | undefined;
    const pinAndRetain = defineHastPlugin({
      name: "pin-and-retain",
      element: {
        filter: ["h1", "p"],
        visit(node) {
          if (node.tagName === "p") {
            retainedP = node;
            return;
          }
          const first = node.children[0]!;
          void (first.type === "text" && first.value);
        },
      },
    });
    visitHastHandle(handle, pinAndRetain, resolveSubscriptions(pinAndRetain), source, undefined);
    // Change the retained node itself so an accidental live reread produces a different value.
    const mutator = defineHastPlugin({
      name: "rewrite-p",
      element: {
        filter: ["p"],
        visit() {
          return {
            type: "element",
            tagName: "p",
            properties: {},
            children: [{ type: "text", value: "Changed" }],
          };
        },
      },
    });
    visitHastHandle(handle, mutator, resolveSubscriptions(mutator), source, undefined);

    let liveValue: string | undefined;
    const readBack = defineHastPlugin({
      name: "read-live-p",
      element: {
        filter: ["p"],
        visit(node) {
          const first = node.children[0]!;
          if (first.type === "text") liveValue = first.value;
        },
      },
    });
    visitHastHandle(handle, readBack, resolveSubscriptions(readBack), source, undefined);
    expect(liveValue).toBe("Changed");
    expect(retainedP!.children[0]).toMatchObject({ type: "text", value: "World" });
  });

  test("children materialized in-pass stay usable after the pass", () => {
    const { handle, source } = setup();
    let retained: Readonly<Element> | undefined;
    const plugin = defineHastPlugin({
      name: "read-then-retain",
      element: {
        filter: ["h1"],
        visit(node) {
          void node.children;
          retained = node;
        },
      },
    });
    visitHastHandle(handle, plugin, resolveSubscriptions(plugin), source, undefined);
    expect(retained!.children[0]).toMatchObject({ type: "text", value: "Hello" });
  });
});

describe("visitHastHandle - text value swap", () => {
  function readTextPosition(handle: HastHandle, source: string): Position | undefined {
    let position: Position | undefined;
    const reader = defineHastPlugin({
      name: "read-text-position",
      text(node) {
        position ??= node.position;
      },
    });
    visitHastHandle(handle, reader, resolveSubscriptions(reader), source, undefined);
    return position;
  }

  test("a sync swap keeps the text node's position", () => {
    const { handle, source } = setup("Hello");
    const shout = defineHastPlugin({
      name: "shout-text",
      text(node) {
        return { type: "text", value: node.value.toUpperCase() } satisfies Text;
      },
    });
    visitHastHandle(handle, shout, resolveSubscriptions(shout), source, undefined);
    expect(readTextPosition(handle, source)).toMatchObject({ start: { line: 1, column: 1 } });
    expect(renderHandle(handle)).toContain("HELLO");
  });

  test("an async swap keeps the text node's position", async () => {
    const { handle, source } = setup("Hello");
    const shout = defineHastPlugin({
      name: "shout-text-async",
      async text(node) {
        await new Promise((r) => setTimeout(r, 1));
        return { type: "text", value: node.value.toUpperCase() } satisfies Text;
      },
    });
    await visitHastHandle(handle, shout, resolveSubscriptions(shout), source, undefined);
    expect(readTextPosition(handle, source)).toMatchObject({ start: { line: 1, column: 1 } });
    expect(renderHandle(handle)).toContain("HELLO");
  });
});

describe("visitHastHandle - child stubs", () => {
  test("passthrough replaceNode keeps children rendering correctly", () => {
    const { handle, source } = setup("[hello **bold**](/x)");
    const plugin = defineHastPlugin({
      name: "swap-links",
      element: {
        filter: ["a"],
        visit(node, ctx) {
          ctx.replaceNode(node, {
            type: "element",
            tagName: "span",
            properties: {},
            children: node.children,
          });
        },
      },
    });
    visitHastHandle(handle, plugin, resolveSubscriptions(plugin), source, undefined);
    expect(renderHandle(handle)).toContain("<span>hello <strong>bold</strong></span>");
  });

  test("reordering and filtering stub children works", () => {
    const { handle, source } = setup("- one\n- two");
    const plugin = defineHastPlugin({
      name: "reverse-list",
      element: {
        filter: ["ul"],
        visit(node, ctx) {
          const items = node.children.filter((c) => c.type === "element");
          items.reverse();
          ctx.setProperty(node, "children", items);
        },
      },
    });
    visitHastHandle(handle, plugin, resolveSubscriptions(plugin), source, undefined);
    const html = renderHandle(handle);
    expect(html).toContain("<li>two</li>");
    expect(html).toContain("<li>one</li>");
    expect(html.indexOf("two")).toBeLessThan(html.indexOf("one"));
  });

  test("stub `.type` stays readable after the pass; first materialization throws", () => {
    const { handle, source } = setup();
    let retained: ElementContent[] = [];
    const plugin = defineHastPlugin({
      name: "retain-children",
      element: {
        filter: ["h1"],
        visit(node, ctx) {
          retained = node.children;
          ctx.setProperty(node, "id", "x");
        },
      },
    });
    visitHastHandle(handle, plugin, resolveSubscriptions(plugin), source, undefined);
    expect(retained).toHaveLength(1);
    const stub = retained[0]!;
    expect(stub.type).toBe("text");
    expect(() => stub.type === "text" && stub.value).toThrow(/retained past its visitor pass/);
  });

  test("a stub materialized after dropHandle throws the retention error", () => {
    const { handle, source } = setup();
    let retained: ElementContent[] = [];
    const plugin = defineHastPlugin({
      name: "retain-children-then-drop",
      element: {
        filter: ["h1"],
        visit(node) {
          retained = node.children;
        },
      },
    });
    visitHastHandle(handle, plugin, resolveSubscriptions(plugin), source, undefined);
    dropHandle(handle);
    const stub = retained[0]!;
    expect(stub.type).toBe("text");
    expect(() => stub.type === "text" && stub.value).toThrow(/retained past its visitor pass/);
  });

  test("a spread copy of a child stub is new content, not a reused ref", () => {
    const { handle, source } = setup("# Hello");
    const plugin = defineHastPlugin({
      name: "edit-spread-stub",
      element: {
        filter: ["h1"],
        visit(node, ctx) {
          const first = node.children[0]!;
          if (first.type !== "text") return;
          const copy = { ...first, value: "Edited" };
          ctx.replaceNode(node, {
            type: "element",
            tagName: "h2",
            properties: {},
            children: [copy],
          });
        },
      },
    });
    visitHastHandle(handle, plugin, resolveSubscriptions(plugin), source, undefined);
    expect(renderHandle(handle)).toContain("<h2>Edited</h2>");
  });
});

test("a spread copy of a matched node is new content, not a reused ref", () => {
  const { handle, source } = setup("# Hello");
  const plugin = defineHastPlugin({
    name: "replace-with-edited-spread-copy",
    element: {
      filter: ["h1"],
      visit(node, ctx) {
        const copy = { ...node, tagName: "h2", properties: {}, children: [...node.children] };
        ctx.replaceNode(node, {
          type: "element",
          tagName: "section",
          properties: {},
          children: [copy],
        });
      },
    },
  });
  const subs = resolveSubscriptions(plugin);
  visitHastHandle(handle, plugin, subs, source, undefined);
  const html = renderHandle(handle);
  expect(html).toContain("<section><h2>Hello</h2></section>");
});

test("a bare spread replacement keeps properties and children without re-specifying them", () => {
  const { handle, source } = setup('[hello **bold**](/x "T")');
  let copyKeys: string[] = [];
  const plugin = defineHastPlugin({
    name: "replace-with-bare-spread-copy",
    element: {
      filter: ["a"],
      visit(node, ctx) {
        const copy = { ...node, tagName: "h2" };
        copyKeys = Object.keys(copy);
        ctx.replaceNode(node, copy);
      },
    },
  });
  visitHastHandle(handle, plugin, resolveSubscriptions(plugin), source, undefined);
  expect(copyKeys).toEqual(expect.arrayContaining(["properties", "children"]));
  expect(copyKeys.filter((k) => k.startsWith("_"))).toEqual([]);
  const tree = materializeHastTree(new HastReader(serializeHandle(handle)));
  const h2 = collect(
    tree,
    (n): n is Element => n.type === "element" && (n as Element).tagName === "h2",
  )[0]!;
  expect(h2.properties).toEqual({ href: "/x", title: "T" });
  expect(h2.children).toMatchObject([
    { type: "text", value: "hello " },
    { type: "element", tagName: "strong" },
  ]);
});

test("a bare doctype as replacement content fails loudly", () => {
  const { handle, source } = setup();
  const plugin = defineHastPlugin({
    name: "doctype-as-content",
    element: {
      filter: ["p"],
      visit() {
        return { type: "doctype" } satisfies HastNode;
      },
    },
  });
  expect(() =>
    visitHastHandle(handle, plugin, resolveSubscriptions(plugin), source, undefined),
  ).toThrow(/a "doctype" node cannot be placed inside the tree/);
});

test("a bare root as replacement content fails loudly", () => {
  const { handle, source } = setup();
  const plugin = defineHastPlugin({
    name: "root-as-content",
    element: {
      filter: ["p"],
      visit() {
        return { type: "root", children: [] } satisfies HastNode;
      },
    },
  });
  expect(() =>
    visitHastHandle(handle, plugin, resolveSubscriptions(plugin), source, undefined),
  ).toThrow(/a "root" node cannot be placed inside the tree/);
});

test("parent climbs from a nested element to the root", () => {
  const { handle, source } = setup("> quoted *text*\n");
  const chain: string[] = [];
  const plugin = defineHastPlugin({
    name: "climb-ancestors",
    element: {
      filter: ["em"],
      visit(node, ctx) {
        let p: HastNode | undefined = ctx.parent(node);
        while (p) {
          chain.push(p.type === "element" ? p.tagName : p.type);
          p = ctx.parent(p);
        }
      },
    },
  });
  visitHastHandle(handle, plugin, resolveSubscriptions(plugin), source, undefined);
  expect(chain).toEqual(["p", "blockquote", "root"]);
});

test("parent is canonical per id and usable as a structural anchor", () => {
  const { handle, source } = setup("alpha\n\nbeta\n");
  const parents = new Set<unknown>();
  const plugin = defineHastPlugin({
    name: "append-via-parent",
    element: {
      filter: ["p"],
      visit(node, ctx) {
        const parent = ctx.parent(node);
        if (parent === undefined || parents.has(parent)) return;
        parents.add(parent);
        ctx.appendChild(parent, {
          type: "element",
          tagName: "footer",
          properties: {},
          children: [{ type: "text", value: "once" }],
        });
      },
    },
  });
  visitHastHandle(handle, plugin, resolveSubscriptions(plugin), source, undefined);
  const html = renderHandle(handle);
  expect(parents.size).toBe(1);
  expect(html.match(/<footer>once<\/footer>/g)).toHaveLength(1);
  expect(html.indexOf("<footer>")).toBeGreaterThan(html.indexOf("beta"));
});

test("indexOf counts the whitespace text nodes between blocks", () => {
  const { handle, source } = setup("alpha\n\nbeta\n");
  const indexes: (number | undefined)[] = [];
  const plugin = defineHastPlugin({
    name: "index-of",
    element: {
      filter: ["p"],
      visit(node, ctx) {
        indexes.push(ctx.indexOf(node));
        const root = ctx.parent(node)!;
        indexes.push(ctx.indexOf(root));
      },
    },
  });
  visitHastHandle(handle, plugin, resolveSubscriptions(plugin), source, undefined);
  expect(indexes).toEqual([0, undefined, 2, undefined]);
});

test("parent and indexOf work on child stubs, not just visited nodes", () => {
  const { handle, source } = setup("hello\n");
  let stubParentTag: string | undefined;
  let stubIndex: number | undefined;
  const plugin = defineHastPlugin({
    name: "stub-parent",
    element: {
      filter: ["p"],
      visit(node, ctx) {
        const firstChild: HastNode = node.children[0]!;
        const parent = ctx.parent(firstChild);
        stubParentTag = parent?.type === "element" ? parent.tagName : parent?.type;
        stubIndex = ctx.indexOf(firstChild);
      },
    },
  });
  visitHastHandle(handle, plugin, resolveSubscriptions(plugin), source, undefined);
  expect(stubParentTag).toBe("p");
  expect(stubIndex).toBe(0);
});

test("parent throws on plugin-built nodes, which have no id here", () => {
  const { handle, source } = setup("hello\n");
  let error: Error | undefined;
  const plugin = defineHastPlugin({
    name: "parent-of-new-node",
    element: {
      filter: ["p"],
      visit(_node, ctx) {
        try {
          ctx.parent({ type: "element", tagName: "div", properties: {}, children: [] });
        } catch (e) {
          error = e as Error;
        }
      },
    },
  });
  visitHastHandle(handle, plugin, resolveSubscriptions(plugin), source, undefined);
  expect(error?.message).toMatch(/is not in the tree being edited/);
});

function childTags(node: { readonly children: readonly (RootContent | ElementContent)[] }) {
  return node.children.flatMap((child) => (child.type === "element" ? [child.tagName] : []));
}

describe("visitHastHandle - a child element's tagName", () => {
  // Multibyte text ahead of the tags sets byte and UTF-16 string offsets apart.
  const mixed = "Café 😀 *em* **strong** [link](/x) <kbd>k</kbd> <my-widget>w</my-widget>";
  const features = { rawHtml: true };

  test("matches the tagName of the built node", () => {
    let read: string[] = [];
    const plugin = defineHastPlugin({
      name: "read-child-tags",
      element: {
        filter: ["p"],
        visit(node) {
          read = childTags(node);
        },
      },
    });
    markdownToHtml(mixed, { features, hastPlugins: [plugin] });
    const built = childTags((markdownToHast(mixed, { features }) as Root).children[0] as Element);
    expect(built).toEqual(["em", "strong", "a", "kbd", "my-widget"]);
    expect(read).toEqual(built);
  });

  test("reads a tag name that is not ASCII, from the tree or from a pass snapshot", () => {
    let fromTree: string[] = [];
    let fromSnapshot: string[] = [];
    const rename = defineHastPlugin({
      name: "rename-em",
      element: {
        filter: ["em"],
        visit(node, ctx) {
          ctx.setField(node, "tagName", "x-élément");
        },
      },
    });
    const readFromTree = defineHastPlugin({
      name: "read-from-tree",
      element: {
        filter: ["p"],
        visit(node) {
          fromTree = childTags(node);
        },
      },
    });
    const readFromSnapshot = defineHastPlugin({
      name: "read-from-snapshot",
      element: {
        filter: ["p"],
        visit(node, ctx) {
          const children = node.children;
          // Takes the pass snapshot after the stubs exist, so their tagName reads go through it.
          ctx.parent(node);
          fromSnapshot = childTags({ children });
        },
      },
    });
    markdownToHtml(mixed, { features, hastPlugins: [rename, readFromTree, readFromSnapshot] });
    expect(fromTree).toEqual(["x-élément", "strong", "a", "kbd", "my-widget"]);
    expect(fromSnapshot).toEqual(fromTree);
  });

  test("reads the root's children in before and after", () => {
    const tags: Record<string, string[]> = {};
    const plugin = defineHastPlugin({
      name: "root-child-tags",
      before(root) {
        tags.before = childTags(root);
      },
      after(root) {
        tags.after = childTags(root);
      },
    });
    markdownToHtml("# Hello\n\nWorld\n\n---", { hastPlugins: [plugin] });
    expect(tags).toEqual({ before: ["h1", "p", "hr"], after: ["h1", "p", "hr"] });
  });

  test("reads a <template> child, whose content stays readable", () => {
    let read: [string, string | undefined] | undefined;
    const plugin = defineHastPlugin({
      name: "template-child",
      element: {
        filter: ["div"],
        visit(node) {
          const child = node.children[0];
          if (child?.type === "element") read = [child.tagName, child.content?.type];
        },
      },
    });
    markdownToHtml("<div><template><p>Hi</p></template></div>", {
      features,
      hastPlugins: [plugin],
    });
    expect(read).toEqual(["template", "root"]);
  });

  test("agrees with the node's other fields, whichever is read first", () => {
    const { handle, source } = setup("[one](/x) [two](/y)");
    const seen: unknown[] = [];
    let first: Element | undefined;
    const plugin = defineHastPlugin({
      name: "tag-then-fields",
      element: {
        filter: ["p"],
        visit(node) {
          const [a, , b] = node.children as Element[];
          first = a;
          seen.push(a!.tagName, a!.properties.href, (a!.children[0] as Text).value);
          seen.push(b!.properties.href, b!.tagName, (b!.children[0] as Text).value);
        },
      },
    });
    visitHastHandle(handle, plugin, resolveSubscriptions(plugin), source, undefined);
    expect(seen).toEqual(["a", "/x", "one", "/y", "a", "two"]);
    // Like every other stub field, it settles as an immutable own value.
    expect(Object.getOwnPropertyDescriptor(first, "tagName")).toEqual({
      value: "a",
      writable: false,
      enumerable: true,
      configurable: false,
    });
  });

  // Reading only tagName takes no snapshot, so it no longer keeps a retained child's other fields readable.
  test("reading only a child's tagName does not pin the pass snapshot", () => {
    const { handle, source } = setup("# Hello *world*");
    let retained: ElementContent[] = [];
    const plugin = defineHastPlugin({
      name: "retain-after-tag-read",
      element: {
        filter: ["h1"],
        visit(node, ctx) {
          retained = node.children;
          expect(retained[1]?.type === "element" && retained[1].tagName).toBe("em");
          ctx.setProperty(node, "id", "x");
        },
      },
    });
    visitHastHandle(handle, plugin, resolveSubscriptions(plugin), source, undefined);
    const stub = retained[1]!;
    expect(stub.type === "element" && stub.tagName).toBe("em");
    expect(() => stub.type === "element" && stub.children).toThrow(
      /retained past its visitor pass/,
    );
  });

  test("a child's tagName first read after the tree changed throws, never reading the new tree", () => {
    const { handle, source } = setup("# Hello *world*");
    let retained: ElementContent[] = [];
    const plugin = defineHastPlugin({
      name: "retain-unread",
      element: {
        filter: ["h1"],
        visit(node, ctx) {
          retained = node.children;
          ctx.replaceNode(node, { type: "element", tagName: "h2", properties: {}, children: [] });
        },
      },
    });
    visitHastHandle(handle, plugin, resolveSubscriptions(plugin), source, undefined);
    const stub = retained[1]!;
    expect(() => stub.type === "element" && stub.tagName).toThrow(/retained past its visitor pass/);
  });
});
