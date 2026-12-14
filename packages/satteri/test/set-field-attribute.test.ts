import { describe, test, expect } from "vitest";
import { markdownToHtml, mdxToJs, defineHastPlugin, defineMdastPlugin } from "../src/index.js";
import type { LeafDirective } from "../src/types.js";
import type { MdastVisitorContext } from "../src/mdast/mdast-visitor.js";

describe("setField", () => {
  test("renames a hast element", () => {
    const rename = defineHastPlugin({
      name: "rename-anchor",
      element: {
        filter: ["a"],
        visit(node, ctx) {
          ctx.setField(node, "tagName", "span");
        },
      },
    });

    const { html } = markdownToHtml("[label](/target)", { hastPlugins: [rename] });
    expect(html).toContain("<span");
    expect(html).toContain("label");
    expect(html).not.toContain("<a ");
  });

  test("renaming keeps the element's existing properties", () => {
    const rename = defineHastPlugin({
      name: "rename-keeping-props",
      element: {
        filter: ["a"],
        visit(node, ctx) {
          ctx.setField(node, "tagName", "span");
        },
      },
    });

    const { html } = markdownToHtml("[label](/target)", { hastPlugins: [rename] });
    expect(html).toContain('href="/target"');
  });

  test("does not leak the field name into the element's properties", () => {
    const rename = defineHastPlugin({
      name: "rename-no-leak",
      element: {
        filter: ["a"],
        visit(node, ctx) {
          ctx.setField(node, "tagName", "span");
        },
      },
    });

    const { html } = markdownToHtml("[label](/target)", { hastPlugins: [rename] });
    expect(html).not.toContain("tagName");
  });

  test("sets a text node's value", () => {
    const shout = defineHastPlugin({
      name: "shout",
      text(node, ctx) {
        ctx.setField(node, "value", node.value.toUpperCase());
      },
    });

    const { html } = markdownToHtml("hello", { hastPlugins: [shout] });
    expect(html).toContain("HELLO");
  });

  test("renames an mdast directive", () => {
    const after = editDirective("::note\n", (node, ctx) => {
      ctx.setField(node, "name", "warning");
    });
    expect(after?.name).toBe("warning");
  });

  test("wins when called after a hast replacement", () => {
    const rename = defineHastPlugin({
      name: "rename-replacement",
      element: {
        filter: ["a"],
        visit(node, ctx) {
          ctx.replaceNode(node, { ...node, tagName: "div" });
          ctx.setField(node, "tagName", "span");
        },
      },
    });

    const { html } = markdownToHtml("[label](/target)", { hastPlugins: [rename] });
    expect(html.trim()).toBe('<p><span href="/target">label</span></p>');
  });

  test("wins when called after an mdast replacement", () => {
    const after = editDirective("::note\n", (node, ctx) => {
      ctx.replaceNode(node, { ...node, name: "warning" });
      ctx.setField(node, "name", "danger");
    });
    expect(after?.name).toBe("danger");
  });

  test("updates table align in place without discarding row mutations", () => {
    const md = "| a | b |\n| :--- | ---: |\n| c | d |\n| e | f |\n";
    const extraRow = {
      type: "tableRow" as const,
      children: [
        { type: "tableCell" as const, children: [{ type: "text" as const, value: "g" }] },
        { type: "tableCell" as const, children: [{ type: "text" as const, value: "h" }] },
      ],
    };

    const removeBeforeAlign = defineMdastPlugin({
      name: "remove-before-align",
      table(t, ctx) {
        ctx.removeNode(t.children[1]!);
        ctx.setField(t, "align", [null, null]);
      },
    });
    const removeBeforeHtml = markdownToHtml(md, { mdastPlugins: [removeBeforeAlign] }).html;
    expect(rowsOf(removeBeforeHtml)).toEqual(["ab", "ef"]);
    expect(removeBeforeHtml).not.toContain("text-align:");

    const alignBeforeRemove = defineMdastPlugin({
      name: "align-before-remove",
      table(t, ctx) {
        ctx.setField(t, "align", ["center", "right"]);
        ctx.removeNode(t.children[1]!);
      },
    });
    const alignBeforeHtml = markdownToHtml(md, { mdastPlugins: [alignBeforeRemove] }).html;
    expect(rowsOf(alignBeforeHtml)).toEqual(["ab", "ef"]);
    expect(alignBeforeHtml).toContain('style="text-align: center"');
    expect(alignBeforeHtml).toContain('style="text-align: right"');

    const removeChildAtWithAlign = defineMdastPlugin({
      name: "remove-child-at-with-align",
      table(t, ctx) {
        ctx.removeChildAt(t, 1);
        ctx.setField(t, "align", []);
      },
    });
    expect(rowsOf(markdownToHtml(md, { mdastPlugins: [removeChildAtWithAlign] }).html)).toEqual([
      "ab",
      "ef",
    ]);

    const appendWithAlign = defineMdastPlugin({
      name: "append-with-align",
      table(t, ctx) {
        ctx.appendChild(t, extraRow);
        ctx.setField(t, "align", [null, "center"]);
      },
    });
    const appendHtml = markdownToHtml(md, { mdastPlugins: [appendWithAlign] }).html;
    expect(rowsOf(appendHtml)).toEqual(["ab", "cd", "ef", "gh"]);
    expect(appendHtml).toContain('style="text-align: center"');

    const prependAndVisitorRemove = defineMdastPlugin({
      name: "prepend-and-visitor-remove",
      table(t, ctx) {
        ctx.prependChild(t, extraRow);
        ctx.setField(t, "align", null);
      },
      tableRow(row, ctx) {
        if (ctx.textContent(row) === "cd") {
          ctx.removeNode(row);
        }
      },
    });
    const combinedHtml = markdownToHtml(md, { mdastPlugins: [prependAndVisitorRemove] }).html;
    expect(rowsOf(combinedHtml)).toEqual(["gh", "ab", "ef"]);
    expect(combinedHtml).not.toContain("text-align:");
  });

  test("preserves distinction between empty align and null column alignments", () => {
    const md = "| a | b |\n| --- | --- |\n| c |\n";

    const keepColumnCount = defineMdastPlugin({
      name: "keep-column-count",
      table(t, ctx) {
        ctx.setField(t, "align", [null, null]);
      },
    });
    const paddedHtml = markdownToHtml(md, { mdastPlugins: [keepColumnCount] }).html;
    expect(paddedHtml.match(/<td>/g)?.length).toBe(2);

    const clearAlign = defineMdastPlugin({
      name: "clear-align",
      table(t, ctx) {
        ctx.setField(t, "align", []);
      },
    });
    const unpaddedHtml = markdownToHtml(md, { mdastPlugins: [clearAlign] }).html;
    expect(unpaddedHtml.match(/<td>/g)?.length).toBe(1);
  });
});

describe("setAttribute", () => {
  test("adds an attribute to an mdast directive", () => {
    const after = editDirective("::note\n", (node, ctx) => {
      ctx.setAttribute(node, "id", "intro");
    });
    expect(after?.attributes?.id).toBe("intro");
  });

  test("replaces an existing directive attribute rather than duplicating it", () => {
    const after = editDirective("::note{.tip}\n", (node, ctx) => {
      ctx.setAttribute(node, "class", "warn");
    });
    const attributes = after?.attributes ?? {};
    expect(attributes.class).toBe("warn");
    expect(Object.keys(attributes).filter((k) => k === "class")).toHaveLength(1);
  });

  test("leaves the directive's name alone", () => {
    const after = editDirective("::note\n", (node, ctx) => {
      ctx.setAttribute(node, "id", "intro");
    });
    expect(after?.name).toBe("note");
  });

  test("keeps an existing attribute when adding another", () => {
    const after = editDirective("::note{.tip}\n", (node, ctx) => {
      ctx.setAttribute(node, "id", "intro");
    });
    expect(after?.attributes?.class).toBe("tip");
    expect(after?.attributes?.id).toBe("intro");
  });

  test("sets an attribute on an MDX JSX element", () => {
    const annotate = defineHastPlugin({
      name: "annotate-jsx",
      mdxJsxFlowElement: {
        filter: ["Box"],
        visit(node, ctx) {
          ctx.setAttribute(node, "className", "card");
        },
      },
    });

    const { code } = mdxToJs("<Box>hi</Box>", { hastPlugins: [annotate] });
    expect(code).toContain("card");
    expect(code).toContain("className");
  });

  test("wins when called after a hast MDX JSX replacement", () => {
    const annotate = defineHastPlugin({
      name: "annotate-replacement",
      mdxJsxFlowElement: {
        filter: ["Box"],
        visit(node, ctx) {
          ctx.replaceNode(node, { ...node, name: "Card" });
          ctx.setAttribute(node, "id", "intro");
        },
      },
    });

    const { code } = mdxToJs("<Box>hi</Box>", { hastPlugins: [annotate] });
    expect(code).toContain("Card");
    expect(code).toContain("intro");
  });

  test("wins when called after an mdast directive replacement", () => {
    const after = editDirective("::note{.tip}\n", (node, ctx) => {
      ctx.replaceNode(node, { ...node, name: "warning" });
      ctx.setAttribute(node, "id", "intro");
    });
    expect(after?.name).toBe("warning");
    expect(after?.attributes).toEqual({ class: "tip", id: "intro" });
  });

  test("rejects array values for string-only directive attributes", () => {
    expect(() =>
      editDirective("::note\n", (node, ctx) => {
        // @ts-expect-error directive attributes only accept strings
        ctx.setAttribute(node, "class", ["a", "b"]);
      }),
    ).toThrow(/directive attributes must be strings/);
  });
});

describe("setField on MDX JSX", () => {
  test("renames the element", () => {
    const rename = defineHastPlugin({
      name: "rename-jsx",
      mdxJsxFlowElement: {
        filter: ["Box"],
        visit(node, ctx) {
          ctx.setField(node, "name", "Card");
        },
      },
    });

    const { code } = mdxToJs("<Box>hi</Box>", { hastPlugins: [rename] });
    expect(code).toContain("Card");
    expect(code).not.toContain("Box");
  });

  test("keeps the element's attributes", () => {
    const rename = defineHastPlugin({
      name: "rename-jsx-keep-attrs",
      mdxJsxFlowElement: {
        filter: ["Box"],
        visit(node, ctx) {
          ctx.setField(node, "name", "Card");
        },
      },
    });

    const { code } = mdxToJs('<Box id="x">hi</Box>', { hastPlugins: [rename] });
    expect(code).toContain("Card");
    expect(code).toContain("x");
  });

  test("accepts null to turn an element into a fragment", () => {
    const fragment = defineHastPlugin({
      name: "jsx-fragment",
      mdxJsxFlowElement: {
        filter: ["Box"],
        visit(node, ctx) {
          ctx.setField(node, "name", null);
        },
      },
    });

    const { code } = mdxToJs("<Box>hi</Box>", { hastPlugins: [fragment] });
    expect(code).toContain("Fragment");
    expect(code).not.toContain("Box");
  });
});

type DirectiveEdit = (node: Readonly<LeafDirective>, ctx: MdastVisitorContext) => void;

/** A later plugin pass is the only place the applied mutation is observable. */
function editDirective(source: string, edit: DirectiveEdit): LeafDirective | undefined {
  const seen: LeafDirective[] = [];
  const mutate = defineMdastPlugin({ name: "mutate-directive", leafDirective: edit });
  const observe = defineMdastPlugin({
    name: "observe-directive",
    leafDirective(node) {
      seen.push({ ...node, attributes: { ...node.attributes } });
    },
  });

  markdownToHtml(source, {
    features: { directive: true },
    mdastPlugins: [mutate, observe],
  });
  return seen[0];
}

function rowsOf(html: string): string[] {
  return [...html.matchAll(/<tr>(.*?)<\/tr>/gs)].map((m) =>
    m[1]!.replace(/<\/?t[hd][^>]*>/g, "").replace(/\s/g, ""),
  );
}
