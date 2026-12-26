import { describe, expect, test } from "vitest";
import { remark } from "remark";
import remarkMdx from "remark-mdx";
import type { Program } from "estree-jsx";
import type { Node } from "unist";
import { defineMdastPlugin, markdownToMdast, mdxToHast, mdxToMdast } from "../src/index.js";

const parser = remark().use(remarkMdx);

type JsNode = {
  type: string;
  value?: unknown;
  attributes?: JsNode[];
  children?: JsNode[];
  data?: { estree?: Program };
};

const JS_TYPES = new Set([
  "mdxjsEsm",
  "mdxFlowExpression",
  "mdxTextExpression",
  "mdxJsxExpressionAttribute",
  "mdxJsxAttributeValueExpression",
]);

/** The ESTree programs of a tree, in document order, attributes included. */
function programsOf(tree: Node): Array<Program | undefined> {
  const { type, value, attributes = [], children = [], data } = tree as JsNode;
  const own = JS_TYPES.has(type) ? [data?.estree] : [];
  const nested = typeof value === "object" && value !== null ? [value as JsNode] : [];

  return [...own, ...[...nested, ...attributes, ...children].flatMap(programsOf)];
}

// Positions, comments, and import attributes, which one of the parsers leaves out.
const IGNORED_KEYS = new Set(["start", "end", "loc", "range", "comments", "attributes"]);

/** Programs without what differs between acorn and oxc. */
function comparable(programs: Array<Program | undefined>): unknown {
  return JSON.parse(
    JSON.stringify(programs, (key, value: unknown) =>
      IGNORED_KEYS.has(key) || value === null ? undefined : value,
    ),
  );
}

describe("estree option", () => {
  test.each([
    ["flow expression", "{1 + 2}\n"],
    ["text expression", "a {b.c} d\n"],
    ["parentheses", "{(a + b) * (c)}\n"],
    ["JSX in an expression", "{a && <B c={d}>é</B>}\n"],
    ["empty expression", "{}\n"],
    ["comment", "{/* a */}\n"],
    ["line comment", "{// a\n}\n"],
    ["ESM", 'import a, {b as c} from "d"\nexport const e = (1)\n'],
    ["attribute values", '<A b={c} d="e" f />\n'],
    ["attribute spread", "<A {...b} {...{c: 1}} />\n"],
    ["nested elements", "<A>\n  text <B c={d}>{e}</B>\n</A>\n"],
    ["block quote", "> {a +\n> b}\n"],
  ])("%s matches remark-mdx", (_, source) => {
    const expected = programsOf(parser.parse(source));

    expect(expected).not.toContain(undefined);
    expect(expected.length).toBeGreaterThan(0);
    for (const tree of [
      mdxToMdast(source, { estree: true }),
      mdxToHast(source, { estree: true }),
    ]) {
      expect(comparable(programsOf(tree))).toEqual(comparable(expected));
    }
  });

  test("is off by default", () => {
    expect(programsOf(mdxToMdast("{a}\n"))).toEqual([undefined]);
    expect(programsOf(mdxToHast("{a}\n"))).toEqual([undefined]);
  });

  test("applies after asynchronous plugins", async () => {
    const plugin = defineMdastPlugin({
      name: "rename",
      async mdxTextExpression(node) {
        await Promise.resolve();
        return { ...node, value: "renamed" };
      },
    });
    const tree = await mdxToMdast("a {b}\n", { estree: true, mdastPlugins: [plugin] });

    expect(comparable(programsOf(tree))).toMatchObject([
      { body: [{ expression: { type: "Identifier", name: "renamed" } }] },
    ]);
  });

  test("throws on invalid ESM, telling where", () => {
    expect(() => mdxToMdast("# a\n\nimport a from\n", { estree: true })).toThrow(/^3:1: /);
  });

  test("is not an option of Markdown", () => {
    // @ts-expect-error Markdown has no JavaScript.
    markdownToMdast("a", { estree: true });
  });
});
