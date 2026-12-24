import { describe, test, expect } from "vitest";
import {
  markdownToHtml,
  markdownToJs,
  mdxToJs,
  markdownToMdast,
  mdxToMdast,
  markdownToHast,
  mdxToHast,
  defineMdastPlugin,
  defineHastPlugin,
} from "../src/index.js";
import type { DirectiveOptions, MarkdownToJsOptions } from "../src/index.js";
import type { HastNode } from "../src/hast/hast-materializer.js";
import type { Custom, MdastNode } from "../src/types.js";
import type { Element } from "hast";
import type { MdxJsxFlowElement, MdxJsxFlowElementData } from "../src/mdx-types.js";

interface TreeLike {
  type: string;
  value?: unknown;
  tagName?: unknown;
  position?: unknown;
  children?: readonly TreeLike[];
}

const hasAnyPosition = (node: TreeLike): boolean =>
  node.position !== undefined || (node.children ?? []).some(hasAnyPosition);

const shape = (node: TreeLike): unknown => ({
  type: node.type,
  value: node.value,
  tagName: node.tagName,
  children: (node.children ?? []).map(shape),
});

describe("frontmatter extraction", () => {
  test("returns null when there is no frontmatter", () => {
    const result = markdownToHtml("# Hello");
    if (result instanceof Promise) throw new Error("expected sync");
    expect(result.frontmatter).toBeNull();
  });

  test("returns yaml frontmatter raw value", () => {
    const source = `---\ntitle: Hi\nn: 1\n---\n# Body`;
    const result = markdownToHtml(source);
    if (result instanceof Promise) throw new Error("expected sync");
    expect(result.frontmatter).toEqual({ kind: "yaml", value: "title: Hi\nn: 1" });
  });

  test("returns toml frontmatter raw value", () => {
    const source = `+++\ntitle = "Hi"\n+++\n# Body`;
    const result = markdownToHtml(source);
    if (result instanceof Promise) throw new Error("expected sync");
    expect(result.frontmatter).toEqual({ kind: "toml", value: 'title = "Hi"' });
  });

  test("frontmatter is null when frontmatter feature is disabled", () => {
    const source = `---\ntitle: Hi\n---\n# Body`;
    const result = markdownToHtml(source, { features: { frontmatter: false } });
    if (result instanceof Promise) throw new Error("expected sync");
    expect(result.frontmatter).toBeNull();
  });

  test("mdxToJs also returns frontmatter", () => {
    const source = `---\ntitle: MDX Hi\n---\n# Body`;
    const result = mdxToJs(source);
    if (result instanceof Promise) throw new Error("expected sync");
    expect(result.frontmatter).toEqual({ kind: "yaml", value: "title: MDX Hi" });
    expect(result.code).toContain("MDXContent");
  });

  test("yaml/toml/null frontmatter flow through the hast-plugins-only path", () => {
    const noop = defineHastPlugin({ name: "noop", element: { filter: [], visit() {} } });

    const yaml = markdownToHtml(`---\ntitle: Hi\n---\n# Body`, { hastPlugins: [noop] });
    if (yaml instanceof Promise) throw new Error("expected sync");
    expect(yaml.frontmatter).toEqual({ kind: "yaml", value: "title: Hi" });

    const toml = markdownToHtml(`+++\ntitle = "Hi"\n+++\n# Body`, { hastPlugins: [noop] });
    if (toml instanceof Promise) throw new Error("expected sync");
    expect(toml.frontmatter).toEqual({ kind: "toml", value: 'title = "Hi"' });

    const none = markdownToHtml("# Body", { hastPlugins: [noop] });
    if (none instanceof Promise) throw new Error("expected sync");
    expect(none.frontmatter).toBeNull();
  });

  test("frontmatter flows through the MDX hast-plugins-only path", () => {
    const noop = defineHastPlugin({ name: "noop", element: { filter: [], visit() {} } });

    const yaml = mdxToJs(`---\ntitle: MDX Hi\n---\n# Body`, { hastPlugins: [noop] });
    if (yaml instanceof Promise) throw new Error("expected sync");
    expect(yaml.frontmatter).toEqual({ kind: "yaml", value: "title: MDX Hi" });

    const none = mdxToJs("# Body", { hastPlugins: [noop] });
    if (none instanceof Promise) throw new Error("expected sync");
    expect(none.frontmatter).toBeNull();
  });
});

describe("features.superscript / features.subscript", () => {
  test("superscript renders <sup>", () => {
    const result = markdownToHtml("2^10^", { features: { superscript: true } });
    if (result instanceof Promise) throw new Error("expected sync");
    expect(result.html).toContain("<p>2<sup>10</sup></p>");
  });

  test("subscript renders <sub>", () => {
    const result = markdownToHtml("H~2~O", { features: { subscript: true } });
    if (result instanceof Promise) throw new Error("expected sync");
    expect(result.html).toContain("<p>H<sub>2</sub>O</p>");
  });

  test("both features together", () => {
    const result = markdownToHtml("H~2~O and 2^10^.", {
      features: { superscript: true, subscript: true },
    });
    if (result instanceof Promise) throw new Error("expected sync");
    expect(result.html).toContain("<p>H<sub>2</sub>O and 2<sup>10</sup>.</p>");
  });

  test("disabled by default: delimiters stay literal", () => {
    const result = markdownToHtml("H~2~O and 2^10^.");
    if (result instanceof Promise) throw new Error("expected sync");
    expect(result.html).not.toContain("<sub>");
    expect(result.html).not.toContain("<sup>");
  });

  test("mdast exposes superscript / subscript node types", () => {
    const ast = markdownToMdast("H~2~O and 2^10^.", {
      features: { superscript: true, subscript: true },
    });
    expect(ast.type).toBe("root");
    if (ast.type !== "root") return;
    const para = ast.children[0];
    expect(para?.type).toBe("paragraph");
    if (para?.type !== "paragraph") return;
    expect(para.children.map((c) => c.type)).toEqual([
      "text",
      "subscript",
      "text",
      "superscript",
      "text",
    ]);
  });

  test("mdast plugin visits superscript and replacement survives rebuild", () => {
    const plugin = defineMdastPlugin({
      name: "swap-sup-to-sub",
      superscript() {
        return { type: "subscript", children: [{ type: "text", value: "swapped" }] };
      },
    });
    const result = markdownToHtml("a^x^b", {
      features: { superscript: true, subscript: true },
      mdastPlugins: [plugin],
    });
    if (result instanceof Promise) throw new Error("expected sync");
    expect(result.html).toContain("<p>a<sub>swapped</sub>b</p>");
  });
});

describe("features.braceSpans", () => {
  const source = "Returns {Array<string>} or {**a**}.";

  test("braces stay text by default", () => {
    expect(markdownToHtml("{**a**}").html).toBe("<p>{<strong>a</strong>}</p>\n");
  });

  test("a span renders as written", () => {
    const { html } = markdownToHtml(source, { features: { braceSpans: true } });
    expect(html).toBe("<p>Returns {Array&lt;string&gt;} or {**a**}.</p>\n");
  });

  test("a plugin visits spans and replaces them", () => {
    const values: string[] = [];
    const types = defineMdastPlugin({
      name: "types",
      braceSpan(node) {
        values.push(node.value);
        return { type: "inlineCode", value: node.value };
      },
    });
    const { html } = markdownToHtml(source, {
      mdastPlugins: [types],
      features: { braceSpans: true },
    });
    expect(values).toEqual(["Array<string>", "**a**"]);
    expect(html).toBe("<p>Returns <code>Array&lt;string&gt;</code> or <code>**a**</code>.</p>\n");
  });

  test("changing only the value keeps the node a span", () => {
    const upper = defineMdastPlugin({
      name: "upper",
      braceSpan(node) {
        return { type: "braceSpan", value: node.value.toUpperCase() };
      },
    });
    const { html } = markdownToHtml("{a}", {
      mdastPlugins: [upper],
      features: { braceSpans: true },
    });
    expect(html).toBe("<p>{A}</p>\n");
  });

  test("data.hProperties puts the span in an element", () => {
    const mark = defineMdastPlugin({
      name: "mark",
      braceSpan(node, ctx) {
        ctx.setProperty(node, "data", { hProperties: { className: ["type"] } });
      },
    });
    const { html } = markdownToHtml("{a}", {
      mdastPlugins: [mark],
      features: { braceSpans: true },
    });
    expect(html).toBe('<p><span class="type">{a}</span></p>\n');
  });
});

describe("features.headingAttributes", () => {
  test("emits id and class", () => {
    const result = markdownToHtml("## Heading {#explicit .custom}", {
      features: { headingAttributes: true },
    });
    if (result instanceof Promise) throw new Error("expected sync");
    expect(result.html).toContain('<h2 id="explicit" class="custom">Heading</h2>');
  });

  test("emits custom attributes", () => {
    const result = markdownToHtml("# Title {#t data-role=heading flag}", {
      features: { headingAttributes: true },
    });
    if (result instanceof Promise) throw new Error("expected sync");
    expect(result.html).toContain('<h1 id="t" data-role="heading" flag="">Title</h1>');
  });

  test("merges shorthand and explicit id/class", () => {
    const result = markdownToHtml("## Heading {.c1 #x class=c2 id=y}", {
      features: { headingAttributes: true },
    });
    if (result instanceof Promise) throw new Error("expected sync");
    expect(result.html).toContain('<h2 class="c1 c2" id="y">Heading</h2>');
  });

  test("quoted values keep their spaces", () => {
    const result = markdownToHtml('# Title {data-label="hello world"}', {
      features: { headingAttributes: true },
    });
    if (result instanceof Promise) throw new Error("expected sync");
    expect(result.html).toContain('<h1 data-label="hello world">Title</h1>');
  });

  test("disabled by default: attribute block stays literal", () => {
    const result = markdownToHtml("## Heading {#explicit .custom}");
    if (result instanceof Promise) throw new Error("expected sync");
    expect(result.html).toContain("<h2>Heading {#explicit .custom}</h2>");
  });

  test("mdast exposes attributes via data.hProperties", () => {
    const ast = markdownToMdast("## Heading {#explicit .custom}", {
      features: { headingAttributes: true },
    });
    expect(ast.type).toBe("root");
    if (ast.type !== "root") return;
    const heading = ast.children[0];
    expect(heading?.type).toBe("heading");
    if (heading?.type !== "heading") return;
    expect(heading.data?.hProperties).toEqual({ id: "explicit", className: ["custom"] });
  });
});

describe("features.math.singleDollarTextMath", () => {
  test("default keeps single-$ as inline math", () => {
    const result = markdownToHtml("inline $x$ here", { features: { math: true } });
    if (result instanceof Promise) throw new Error("expected sync");
    expect(result.html).toContain("language-math");
  });

  test("false keeps single-$ literal but still parses $$..$$", () => {
    const result = markdownToHtml("the deficit grew from $50 to $100 billion", {
      features: { math: { singleDollarTextMath: false } },
    });
    if (result instanceof Promise) throw new Error("expected sync");
    expect(result.html).toContain("$50");
    expect(result.html).toContain("$100");
    expect(result.html).not.toContain("language-math");

    const display = markdownToHtml("text $$x^2$$ end", {
      features: { math: { singleDollarTextMath: false } },
    });
    if (display instanceof Promise) throw new Error("expected sync");
    expect(display.html).toContain("language-math");
  });
});

describe("features.gfm.footnotes", () => {
  const SRC = "See[^a] and[^a] again.\n\n[^a]: Shared note.\n";

  test("default emits English strings", () => {
    const result = markdownToHtml(SRC);
    if (result instanceof Promise) throw new Error("expected sync");
    expect(result.html).toContain(">Footnotes<");
    expect(result.html).toContain('aria-label="Back to reference 1"');
    expect(result.html).toContain('aria-label="Back to reference 1-2"');
  });

  test("footnotes: false drops the footnotes section entirely", () => {
    const result = markdownToHtml(SRC, {
      features: { gfm: { footnotes: false } },
    });
    if (result instanceof Promise) throw new Error("expected sync");
    expect(result.html).not.toContain(">Footnotes<");
    expect(result.html).toContain("[^a]");
  });

  test("footnote options localize label / back-content / back-label", () => {
    const result = markdownToHtml(SRC, {
      features: {
        gfm: {
          footnotes: {
            label: "Notas",
            backContent: "up",
            backLabel: "Volver a {reference}",
          },
        },
      },
    });
    if (result instanceof Promise) throw new Error("expected sync");
    expect(result.html).toContain(">Notas<");
    expect(result.html).not.toContain(">Footnotes<");
    expect(result.html).toContain(">up<");
    expect(result.html).toContain('aria-label="Volver a 1"');
    expect(result.html).toContain('aria-label="Volver a 1-2"');
  });

  test("backLabel callback receives (referenceNumber, rerunIndex)", () => {
    const seen: Array<[number, number]> = [];
    const result = markdownToHtml(SRC, {
      features: {
        gfm: {
          footnotes: {
            backLabel: (n, k) => {
              seen.push([n, k]);
              return k > 1 ? `cb n=${n} k=${k}` : `cb n=${n}`;
            },
          },
        },
      },
    });
    if (result instanceof Promise) throw new Error("expected sync");
    expect(seen).toEqual([
      [1, 1],
      [1, 2],
    ]);
    expect(result.html).toContain('aria-label="cb n=1"');
    expect(result.html).toContain('aria-label="cb n=1 k=2"');
  });

  test("backContent callback returns per-backref text", () => {
    const result = markdownToHtml(SRC, {
      features: {
        gfm: {
          footnotes: {
            backContent: (_n, k) => (k === 1 ? "first" : "more"),
          },
        },
      },
    });
    if (result instanceof Promise) throw new Error("expected sync");
    expect(result.html).toContain(">first<");
    expect(result.html).toContain(">more<");
  });

  test("backContent callback can compile another document mid-render", () => {
    const outer = `${"Outer prose before the notes. ".repeat(20)}\n\nOne[^a] and two[^b].\n\n[^a]: First note.\n\n[^b]: Ünïcödé second note.\n`;
    const inner = `${"内側の文書です。".repeat(80)}\n`;
    const plain = markdownToHtml(outer).html;
    const result = markdownToHtml(outer, {
      features: {
        gfm: { footnotes: { backContent: () => markdownToHtml(inner).html.slice(3, 7) } },
      },
    });
    if (result instanceof Promise) throw new Error("expected sync");
    expect(result.html).toBe(plain.replaceAll("\u{21A9}", "内側の文"));
  });

  test("can mix template label and callback backLabel", () => {
    const result = markdownToHtml(SRC, {
      features: {
        gfm: {
          footnotes: {
            label: "Notas",
            backLabel: (n, k) => `#${n}.${k}`,
          },
        },
      },
    });
    if (result instanceof Promise) throw new Error("expected sync");
    expect(result.html).toContain(">Notas<");
    expect(result.html).toContain('aria-label="#1.1"');
    expect(result.html).toContain('aria-label="#1.2"');
  });

  test("can customize footnote clobber prefix", () => {
    const result = markdownToHtml(SRC, {
      features: {
        gfm: {
          footnotes: {
            clobberPrefix: "prefix-",
          },
        },
      },
    });
    if (result instanceof Promise) throw new Error("expected sync");
    expect(result.html).toContain('href="#prefix-fn-a"');
    expect(result.html).toContain('id="prefix-fnref-a"');
    expect(result.html).toContain('id="prefix-fnref-a-2"');
    expect(result.html).toContain('id="prefix-fn-a"');
    expect(result.html).toContain('href="#prefix-fnref-a"');
    expect(result.html).toContain('href="#prefix-fnref-a-2"');
  });

  // Exercise every plugin mix because each selects a different native conversion path.

  test("footnote options apply on the MDAST-plugins-only path", () => {
    const noop = defineMdastPlugin({ name: "noop", heading() {} });
    const result = markdownToHtml(SRC, {
      mdastPlugins: [noop],
      features: { gfm: { footnotes: { label: "Notas" } } },
    });
    if (result instanceof Promise) throw new Error("expected sync");
    expect(result.html).toContain(">Notas<");
    expect(result.html).not.toContain(">Footnotes<");
  });

  test("footnote options apply on the HAST-plugins path", () => {
    const noop = defineHastPlugin({ name: "noop", text() {} });
    const result = markdownToHtml(SRC, {
      hastPlugins: [noop],
      features: { gfm: { footnotes: { label: "Notas" } } },
    });
    if (result instanceof Promise) throw new Error("expected sync");
    expect(result.html).toContain(">Notas<");
    expect(result.html).not.toContain(">Footnotes<");
  });
});

describe("markdownToHtml", () => {
  test("basic markdown to HTML", () => {
    const { html } = markdownToHtml("# Hello\n\nWorld");
    expect(html).toContain("<h1>");
    expect(html).toContain("Hello");
    expect(html).toContain("<p>");
    expect(html).toContain("World");
  });

  test("empty string produces empty output", () => {
    const { html } = markdownToHtml("");
    expect(html).toBe("");
  });

  test("non-ASCII text survives short and long sources", () => {
    const text = "Ünïcödé → 日本語 😀 \uD800 end";
    const long = `${"Plain filler sentence. ".repeat(40)}\n\n${text}\n`;
    const expected = "Ünïcödé → 日本語 😀 \u{FFFD} end";
    for (const source of [text, long]) {
      expect(markdownToHtml(source).html).toContain(`<p>${expected}</p>`);
      expect(mdxToJs(source).code).toContain(`"${expected}"`);
      expect(markdownToJs(source).code).toContain(`"${expected}"`);
    }
  });

  test("inline formatting", () => {
    const { html } = markdownToHtml("**bold** and *italic*");
    expect(html).toContain("<strong>bold</strong>");
    expect(html).toContain("<em>italic</em>");
  });

  test("link renders as anchor", () => {
    const { html } = markdownToHtml("[click](https://example.com)");
    expect(html).toContain('<a href="https://example.com">click</a>');
  });

  test("code block with language", () => {
    const { html } = markdownToHtml("```js\nconsole.log(1)\n```");
    expect(html).toContain('<code class="language-js">');
    expect(html).toContain("console.log(1)");
  });

  test("rawHtml preserves Mermaid curly braces in rendered HTML", () => {
    const plugin = defineMdastPlugin({
      name: "raw-html-mermaid-braces",
      code(node) {
        if (node.type === "code" && node.lang === "mermaid") {
          return {
            rawHtml: `<pre class="mermaid">${node.value}</pre>`,
          };
        }
      },
    });

    const { html } = markdownToHtml("```mermaid\nflowchart TD\n    C{JWT valid?}\n```", {
      features: { gfm: true },
      mdastPlugins: [plugin],
    });

    expect(html).toContain("C{JWT valid?}");
    expect(html).not.toContain("{'{'}");
    expect(html).not.toContain("{'}'}");
  });

  test("rawHtml preserves Shiki-like curly braces in rendered HTML", () => {
    const plugin = defineMdastPlugin({
      name: "raw-html-shiki-braces",
      code() {
        return {
          rawHtml: '<pre class="shiki"><code><span style="color:red">{foo: 1}</span></code></pre>',
        };
      },
    });

    const { html } = markdownToHtml("```js\nconst x = {foo: 1}\n```", {
      mdastPlugins: [plugin],
    });

    expect(html).toContain("{foo: 1}");
    expect(html).not.toContain("{'{'}");
    expect(html).not.toContain("{'}'}");
    expect(html).toContain("shiki");
  });

  test("MDAST plugin removes headings", () => {
    const removeHeadings = defineMdastPlugin({
      name: "remove-headings",
      heading(node, ctx) {
        ctx.removeNode(node);
      },
    });

    const { html } = markdownToHtml("# Title\n\nKeep this", {
      mdastPlugins: [removeHeadings],
    });
    expect(html).not.toContain("<h1>");
    expect(html).not.toContain("Title");
    expect(html).toContain("Keep this");
  });

  test("MDAST plugin replaces text with raw markdown", () => {
    const uppercaseHeadings = defineMdastPlugin({
      name: "uppercase-headings",
      heading(_node) {
        return { raw: "# REPLACED" };
      },
    });

    const { html } = markdownToHtml("# Original\n\npara", {
      mdastPlugins: [uppercaseHeadings],
    });
    expect(html).toContain("REPLACED");
    expect(html).not.toContain("Original");
  });

  test("raw return from a block (paragraph) visitor does not nest a root", () => {
    const replace = defineMdastPlugin({
      name: "replace-para",
      paragraph() {
        return { raw: "Lorem **ipsum** dolor." };
      },
    });

    const { html } = markdownToHtml("placeholder", { mdastPlugins: [replace] });
    expect(html.trim()).toBe("<p>Lorem <strong>ipsum</strong> dolor.</p>");
  });

  test("raw return parsing to several blocks splices them as siblings", () => {
    const replace = defineMdastPlugin({
      name: "expand-para",
      paragraph() {
        return { raw: "# Title\n\nBody." };
      },
    });

    const { html } = markdownToHtml("placeholder", { mdastPlugins: [replace] });
    expect(html).toContain("<h1>Title</h1>");
    expect(html).toContain("<p>Body.</p>");
    expect(html).not.toContain("</h1>\n<root");
  });

  test("raw return from an inline (text) visitor keeps a single paragraph wrapper", () => {
    const decorate = defineMdastPlugin({
      name: "decorate-text",
      text() {
        return { raw: "Lorem **ipsum** dolor." };
      },
    });

    const { html } = markdownToHtml("placeholder", { mdastPlugins: [decorate] });
    expect(html).not.toContain("<root>");
    expect(html).toContain("<strong>ipsum</strong>");
  });

  test("HAST plugin adds class to all elements", () => {
    const addClasses = defineHastPlugin({
      name: "add-classes",
      element: {
        filter: [],
        visit(node, ctx) {
          ctx.setProperty(node, "class", "styled");
        },
      },
    });

    const { html } = markdownToHtml("# Hello\n\nWorld", {
      hastPlugins: [addClasses],
    });
    expect(html).toContain('<h1 class="styled">');
    expect(html).toContain('<p class="styled">');
  });

  test("HAST plugin removes elements", () => {
    const removeHeadings = defineHastPlugin({
      name: "remove-h1",
      element: {
        filter: [],
        visit(node, ctx) {
          if (node.tagName === "h1") {
            ctx.removeNode(node);
          }
        },
      },
    });

    const { html } = markdownToHtml("# Gone\n\nStays", {
      hastPlugins: [removeHeadings],
    });
    expect(html).not.toContain("<h1>");
    expect(html).not.toContain("Gone");
    expect(html).toContain("Stays");
  });

  test("HAST plugin replaces element via return value", () => {
    const replaceH1 = defineHastPlugin({
      name: "demote-h1",
      element: {
        filter: ["h1"],
        visit(node) {
          return {
            type: "element" as const,
            tagName: "h2",
            properties: { class: "demoted" },
            children: node.children,
            data: undefined,
          } as HastNode;
        },
      },
    });

    const { html } = markdownToHtml("# Title", {
      hastPlugins: [replaceH1],
    });
    expect(html).toContain("<h2");
    expect(html).toContain('class="demoted"');
    expect(html).toContain("Title");
    expect(html).not.toContain("<h1");
  });

  test("HAST plugin sets id on heading", () => {
    const addIds = defineHastPlugin({
      name: "add-ids",
      element: {
        filter: [],
        visit(node, ctx) {
          if (node.tagName === "h1") {
            ctx.setProperty(node, "id", "main-title");
          }
        },
      },
    });

    const { html } = markdownToHtml("# Hello", {
      hastPlugins: [addIds],
    });
    expect(html).toContain('id="main-title"');
  });

  test("no mutations - fast Rust path still works", () => {
    const noopPlugin = defineHastPlugin({
      name: "noop",
      element: {
        filter: [],
        visit() {},
      },
    });

    const { html } = markdownToHtml("# Test\n\nParagraph", {
      hastPlugins: [noopPlugin],
    });
    expect(html).toContain("<h1>");
    expect(html).toContain("Test");
    expect(html).toContain("<p>");
  });

  test("MDAST plugin removes headings, HAST plugin adds class", () => {
    const removeHeadings = defineMdastPlugin({
      name: "remove-headings",
      heading(node, ctx) {
        ctx.removeNode(node);
      },
    });

    const addClasses = defineHastPlugin({
      name: "add-classes",
      element: {
        filter: [],
        visit(node, ctx) {
          ctx.setProperty(node, "class", "styled");
        },
      },
    });

    const { html } = markdownToHtml("# Gone\n\nKeep", {
      mdastPlugins: [removeHeadings],
      hastPlugins: [addClasses],
    });
    expect(html).not.toContain("<h1>");
    expect(html).toContain('<p class="styled">');
    expect(html).toContain("Keep");
  });

  test("multiple HAST plugins compose", () => {
    const addIds = defineHastPlugin({
      name: "add-ids",
      element: {
        filter: [],
        visit(node, ctx) {
          if (node.tagName === "h1") {
            ctx.setProperty(node, "id", "title");
          }
        },
      },
    });

    const addClasses = defineHastPlugin({
      name: "add-classes",
      element: {
        filter: [],
        visit(node, ctx) {
          ctx.setProperty(node, "class", "styled");
        },
      },
    });

    const { html } = markdownToHtml("# Hello", {
      hastPlugins: [addIds, addClasses],
    });
    expect(html).toContain('id="title"');
    expect(html).toContain('class="styled"');
  });

  test("HAST plugin chain: data set on a fresh element is visible to a later plugin", () => {
    const tagFreshH2 = defineHastPlugin({
      name: "tag-fresh-h2",
      element: {
        filter: ["h1"],
        visit(node) {
          return {
            type: "element" as const,
            tagName: "h2",
            properties: {},
            children: node.children,
            data: { origin: "demoted-from-h1", depth: { from: 1, to: 2 } },
          } as HastNode;
        },
      },
    });

    const consumeData = defineHastPlugin({
      name: "consume-data",
      element: {
        filter: ["h2"],
        visit(node, ctx) {
          const origin = (node.data as { origin?: string } | undefined)?.origin;
          if (origin === "demoted-from-h1") {
            ctx.setProperty(node, "data-origin", origin);
          }
        },
      },
    });

    const { html } = markdownToHtml("# Title", {
      hastPlugins: [tagFreshH2, consumeData],
    });
    expect(html).toContain("<h2");
    expect(html).toContain('data-origin="demoted-from-h1"');
  });

  test("HAST plugin factory shape: invoked per document, closure state resets", () => {
    let factoryCalls = 0;
    const makePlugin = () => {
      factoryCalls++;
      let firstHeading = true;
      return defineHastPlugin({
        name: "tag-first-heading",
        element: {
          filter: ["h1"],
          visit(node, ctx) {
            ctx.setProperty(node, "data-first", firstHeading ? "yes" : "no");
            firstHeading = false;
          },
        },
      });
    };

    const { html: docA } = markdownToHtml("# A1\n\n# A2", { hastPlugins: [makePlugin] });
    const { html: docB } = markdownToHtml("# B1\n\n# B2", { hastPlugins: [makePlugin] });

    expect(factoryCalls).toBe(2);
    expect(docA).toContain('data-first="yes"');
    expect(docA).toContain('data-first="no"');
    expect(docB).toContain('data-first="yes"');
    expect(docB).toContain('data-first="no"');
  });

  test("HAST plugins: object and factory shapes can be mixed in one array", () => {
    const addBaseClass = defineHastPlugin({
      name: "base",
      element: {
        filter: ["h1"],
        visit(node, ctx) {
          ctx.setProperty(node, "class", "base");
        },
      },
    });

    const addOrderAttr = () => {
      let i = 0;
      return defineHastPlugin({
        name: "order",
        element: {
          filter: ["h1"],
          visit(node, ctx) {
            ctx.setProperty(node, "data-order", String(i++));
          },
        },
      });
    };

    const { html } = markdownToHtml("# One\n\n# Two", {
      hastPlugins: [addBaseClass, addOrderAttr],
    });
    expect(html).toContain('class="base"');
    expect(html).toContain('data-order="0"');
    expect(html).toContain('data-order="1"');
  });

  test("MDAST plugin factory shape: invoked per document", () => {
    let factoryCalls = 0;
    const makePlugin = () => {
      factoryCalls++;
      return defineMdastPlugin({
        name: "noop-mdast-factory",
        heading() {},
      });
    };

    markdownToHtml("# A", { mdastPlugins: [makePlugin] });
    markdownToHtml("# B", { mdastPlugins: [makePlugin] });
    expect(factoryCalls).toBe(2);
  });
});

// Declared locally because `_mdxExplicitJsx` is private to the Data interfaces.
interface ExplicitJsxData extends MdxJsxFlowElementData {
  _mdxExplicitJsx: true;
}
const explicitJsxData: ExplicitJsxData = { _mdxExplicitJsx: true };

describe("mdxToJs", () => {
  test("basic MDX compilation", () => {
    const { code: js } = mdxToJs("# Hello\n\nWorld");
    expect(js).toContain("function");
    expect(js).toContain("Hello");
  });

  test("MDX with JSX element", () => {
    const { code: js } = mdxToJs("<MyComponent />", {});
    expect(js).toContain("MyComponent");
  });

  test("MDAST plugin affects MDX output", () => {
    const removeHeadings = defineMdastPlugin({
      name: "remove-headings",
      heading(node, ctx) {
        ctx.removeNode(node);
      },
    });

    const { code: js } = mdxToJs("# Gone\n\nKept", {
      mdastPlugins: [removeHeadings],
    });
    expect(js).not.toContain("Gone");
    expect(js).toContain("Kept");
  });

  test("rawHtml braces survive MDX reparse as escaped literals", () => {
    const plugin = defineMdastPlugin({
      name: "raw-html-mermaid-braces",
      code(node) {
        if (node.type === "code" && node.lang === "mermaid") {
          return {
            rawHtml: `<pre class="mermaid">${node.value}</pre>`,
          };
        }
      },
    });

    const { code: js } = mdxToJs("```mermaid\nflowchart TD\n    C{JWT valid?}\n```", {
      mdastPlugins: [plugin],
    });

    expect(js).toContain('"{"');
    expect(js).toContain('"}"');
    expect(js).toContain("JWT valid?");
  });

  test("{ raw, mdxExpressions: false } keeps MDX braces literal; deprecated rawHtml is equivalent", () => {
    const html = '<span class="k">{foo}</span>';
    const withOption = defineMdastPlugin({
      name: "raw-opt",
      paragraph() {
        return { raw: html, mdxExpressions: false };
      },
    });
    const legacy = defineMdastPlugin({
      name: "raw-html-legacy",
      paragraph() {
        return { rawHtml: html };
      },
    });
    const expressionsLive = defineMdastPlugin({
      name: "raw-default",
      paragraph() {
        return { raw: html };
      },
    });

    const optCode = mdxToJs("x\n", { mdastPlugins: [withOption] }).code;
    const legacyCode = mdxToJs("x\n", { mdastPlugins: [legacy] }).code;
    expect(optCode).toBe(legacyCode);
    expect(optCode).toContain('"{"');
    expect(optCode).toContain('"}"');

    const liveCode = mdxToJs("x\n", { mdastPlugins: [expressionsLive] }).code;
    expect(liveCode).not.toContain('"{"');
    expect(liveCode).toContain("children: foo");
  });

  test("{ raw, mdxExpressions: false } keeps braces literal after a bare `<`", () => {
    const rawParagraph = (html: string) =>
      defineMdastPlugin({
        name: "raw-bare-lt",
        paragraph() {
          return { raw: html, mdxExpressions: false };
        },
      });

    const tagged = mdxToJs("x\n", {
      mdastPlugins: [rawParagraph("<span>5 < 6 and {literal} here</span>")],
    }).code;
    expect(tagged).toContain('"5 < 6 and "');
    expect(tagged).toContain('"{"');
    expect(tagged).toContain('"literal"');
    expect(tagged).toContain('"}"');

    const tagless = mdxToJs("x\n", {
      mdastPlugins: [rawParagraph("a < b {notExpr} tail")],
    }).code;
    expect(tagless).toContain('"a < b "');
    expect(tagless).toContain('"{"');
    expect(tagless).toContain('"notExpr"');

    const attributeBraces = mdxToJs("x\n", {
      mdastPlugins: [rawParagraph('<span data-x="{a}">{b}</span>')],
    }).code;
    expect(attributeBraces).toContain('"data-x": "{a}"');
    expect(attributeBraces).toContain('"b"');

    const { html } = markdownToHtml("x\n", {
      mdastPlugins: [rawParagraph("<span>5 < 6 and {literal} here</span>")],
    });
    expect(html).toContain("<span>5 &lt; 6 and {literal} here</span>");
  });

  test("wrapNode({ raw, mdxExpressions: false }) keeps the wrapper's braces literal", () => {
    const quote = "> {foo}";
    const literal = defineMdastPlugin({
      name: "wrap-literal",
      paragraph(node, ctx) {
        ctx.wrapNode(node, { raw: quote, mdxExpressions: false });
      },
    });
    const live = defineMdastPlugin({
      name: "wrap-live",
      paragraph(node, ctx) {
        ctx.wrapNode(node, { raw: quote });
      },
    });

    const literalCode = mdxToJs("x\n", { mdastPlugins: [literal] }).code;
    expect(literalCode).toContain("blockquote");
    expect(literalCode).toContain('"{"');
    expect(literalCode).toContain('"}"');

    const liveCode = mdxToJs("x\n", { mdastPlugins: [live] }).code;
    expect(liveCode).toContain("blockquote");
    expect(liveCode).not.toContain('"{"');
    expect(liveCode).toMatch(/^\s*foo,$/m);
  });

  test("html node compiling to MDX throws (raw HTML has no JSX representation)", () => {
    const plugin = defineMdastPlugin({
      name: "html-node",
      code(node) {
        if (node.type === "code") {
          return { type: "html", value: `<pre class="hl">${node.value}</pre>` };
        }
      },
    });

    expect(() => mdxToJs("```\nhi\n```", { mdastPlugins: [plugin] })).toThrow(/mdxExpressions/);

    const { html } = markdownToHtml("```\nhi\n```", { mdastPlugins: [plugin] });
    expect(html).toContain('<pre class="hl">hi</pre>');
  });

  test("MDAST plugin can read JSX attributes", () => {
    const collected: unknown[] = [];
    const readAttrs = defineMdastPlugin({
      name: "read-attrs",
      mdxJsxFlowElement(node) {
        if (node.type === "mdxJsxFlowElement") {
          collected.push({
            name: node.name,
            attributes: node.attributes,
          });
        }
      },
    });

    mdxToJs('<Component foo="bar" disabled count={42} />', {
      mdastPlugins: [readAttrs],
    });

    expect(collected).toHaveLength(1);
    const el = collected[0] as { name: string; attributes: unknown[] };
    expect(el.name).toBe("Component");
    expect(el.attributes).toHaveLength(3);
    expect(el.attributes[0]).toEqual({
      type: "mdxJsxAttribute",
      name: "foo",
      value: "bar",
    });
    expect(el.attributes[1]).toEqual({
      type: "mdxJsxAttribute",
      name: "disabled",
      value: null,
    });
    expect(el.attributes[2]).toEqual({
      type: "mdxJsxAttribute",
      name: "count",
      value: { type: "mdxJsxAttributeValueExpression", value: "42" },
    });
  });

  test("MDAST plugin can replace JSX element with modified attributes", () => {
    const addAttr = defineMdastPlugin({
      name: "add-attr",
      mdxJsxFlowElement(node) {
        if (node.type === "mdxJsxFlowElement" && node.name === "Component") {
          return {
            type: "mdxJsxFlowElement",
            name: "Component",
            attributes: [{ type: "mdxJsxAttribute", name: "added", value: "yes" }],
            children: [],
          };
        }
      },
    });

    const { code: js } = mdxToJs("<Component />\n", {
      mdastPlugins: [addAttr],
    });
    expect(js).toContain("added");
    expect(js).toContain("yes");
  });

  test("MDAST plugin can replace JSX element removing all attributes", () => {
    const stripAttrs = defineMdastPlugin({
      name: "strip-attrs",
      mdxJsxFlowElement(node) {
        if (node.type === "mdxJsxFlowElement" && node.name === "Component") {
          return {
            type: "mdxJsxFlowElement",
            name: "Component",
            attributes: [],
            children: [],
          };
        }
      },
    });

    const { code: js } = mdxToJs('<Component foo="bar" />\n', {
      mdastPlugins: [stripAttrs],
    });
    expect(js).toContain("Component");
    expect(js).not.toContain("foo");
    expect(js).not.toContain("bar");
  });

  test("plugin-inserted mdxJsx with hyphenated name routes through _components", () => {
    const insertAstroImage = defineHastPlugin({
      name: "insert-astro-image",
      element: [
        {
          filter: ["h1"],
          visit(node, ctx) {
            ctx.insertAfter(node, {
              type: "mdxJsxFlowElement",
              name: "astro-image",
              attributes: [{ type: "mdxJsxAttribute", name: "src", value: "pic.png" }],
              children: [],
            } as unknown as HastNode);
          },
        },
      ],
    });

    const sourceWritten = mdxToJs('<astro-image src="x" />\n').code;
    expect(sourceWritten).toContain('_jsx("astro-image"');
    expect(sourceWritten).not.toContain('_components["astro-image"]');

    const pluginInserted = mdxToJs("# hi\n", { hastPlugins: [insertAstroImage] }).code;
    expect(pluginInserted).toContain('"astro-image": "astro-image"');
    expect(pluginInserted).toContain('_components["astro-image"]');
  });

  test("explicit JSX from one plugin-inserted node doesn't leak to the others", () => {
    const insertExplicit = defineMdastPlugin({
      name: "insert-explicit",
      paragraph(node, ctx) {
        ctx.replaceNode(node, {
          type: "mdxJsxFlowElement",
          name: "Building",
          attributes: [],
          children: [],
          data: explicitJsxData,
        } satisfies MdxJsxFlowElement);
      },
    });
    const highlight = defineHastPlugin({
      name: "highlight",
      element: {
        filter: ["pre"],
        visit(node, ctx) {
          ctx.replaceNode(node, {
            type: "element",
            tagName: "pre",
            properties: { className: ["shiki"] },
            children: [{ type: "text", value: "highlighted" }],
          } satisfies Element);
        },
      },
    });

    const { code } = mdxToJs("# Title\n\n```js\nconsole.log('hi');\n```\n\nSome paragraph.\n", {
      mdastPlugins: [insertExplicit],
      hastPlugins: [highlight],
    });

    expect(code).toContain('pre: "pre"');
    expect(code).toContain("_components.pre");
    expect(code).not.toContain('_jsx("pre"');
  });

  test("explicit JSX is honoured per node, not per span", () => {
    const insertWidgets = defineMdastPlugin({
      name: "insert-widgets",
      paragraph(node, ctx) {
        ctx.replaceNode(node, {
          type: "mdxJsxFlowElement",
          name: "my-widget",
          attributes: [{ type: "mdxJsxAttribute", name: "foo", value: "bar" }],
          children: [],
          data: explicitJsxData,
        } satisfies MdxJsxFlowElement);
      },
      heading(node, ctx) {
        ctx.insertAfter(node, {
          type: "mdxJsxFlowElement",
          name: "other-widget",
          attributes: [{ type: "mdxJsxAttribute", name: "foo", value: "bar" }],
          children: [],
        } satisfies MdxJsxFlowElement);
      },
    });

    const { code } = mdxToJs("# hi\n\npara\n", { mdastPlugins: [insertWidgets] });

    expect(code).toContain('_jsx("my-widget"');
    expect(code).toContain('_components["other-widget"]');
  });

  test("HAST plugin setProperty on MDX JSX element preserves existing attributes", () => {
    const injectMeta = defineHastPlugin({
      name: "inject-meta",
      mdxJsxFlowElement: {
        filter: [],
        visit(node, ctx) {
          ctx.setProperty(node, "client:component-path", "/absolute/path/B.jsx");
          ctx.setProperty(node, "client:component-export", "default");
          ctx.setProperty(node, "client:component-hydration", "");
        },
      },
    });

    const { code: js } = mdxToJs('import B from "./B.jsx"\n\n<B client:load foo="bar">hi</B>', {
      hastPlugins: [injectMeta],
    });

    expect(js).toContain('"client:load": true');
    expect(js).toContain('foo: "bar"');
    expect(js).toContain('"client:component-path": "/absolute/path/B.jsx"');
    expect(js).toContain('"client:component-export": "default"');
    expect(js).toContain('"client:component-hydration": ""');
  });

  test("HAST plugin setProperty on MDX JSX element - no-op plugin preserves all attributes", () => {
    const noop = defineHastPlugin({
      name: "noop",
      mdxJsxFlowElement: {
        filter: [],
        visit() {},
      },
    });

    const { code: withPlugin } = mdxToJs(
      'import B from "./B.jsx"\n\n<B client:load foo="bar">hi</B>',
      { hastPlugins: [noop] },
    );
    const { code: without } = mdxToJs('import B from "./B.jsx"\n\n<B client:load foo="bar">hi</B>');

    expect(withPlugin).toBe(without);
  });

  test("HAST plugin setProperty overwrites existing MDX JSX attribute", () => {
    const overwrite = defineHastPlugin({
      name: "overwrite-attr",
      mdxJsxFlowElement: {
        filter: [],
        visit(node, ctx) {
          ctx.setProperty(node, "foo", "replaced");
        },
      },
    });

    const { code: js } = mdxToJs('import B from "./B.jsx"\n\n<B foo="bar">hi</B>', {
      hastPlugins: [overwrite],
    });

    expect(js).toContain('foo: "replaced"');
    expect(js).not.toContain('"bar"');
  });

  test("optimizeStatic collapses static subtrees (Astro-style)", () => {
    const { code: js } = mdxToJs("# Hello\n\nWorld", {
      optimizeStatic: {
        component: "Fragment",
        prop: "set:html",
      },
    });
    expect(js).toContain("set:html");
    expect(js).toContain("<h1>Hello</h1>");
    expect(js).toContain("<p>World</p>");
    expect(js).not.toMatch(/"h1"/);
  });

  test("optimizeStatic React-style with wrapPropValue", () => {
    const { code: js } = mdxToJs("# Hello", {
      optimizeStatic: {
        component: "div",
        prop: "dangerouslySetInnerHTML",
        wrapPropValue: true,
      },
    });
    expect(js).toContain("dangerouslySetInnerHTML");
    expect(js).toContain("__html");
  });

  describe("a raw <template>", () => {
    const rawTemplate = defineMdastPlugin({
      name: "template",
      paragraph() {
        return { raw: "<template><p>Hi</p></template>", mdxExpressions: false };
      },
    });

    test("compiles its content to the template's JSX children", () => {
      const { code: js } = mdxToJs("x\n", { mdastPlugins: [rawTemplate] });
      expect(js).toContain(
        '_jsx(_components.template, { children: _jsx(_components.p, { children: "Hi" }) })',
      );
    });

    test("collapses with its content under optimizeStatic", () => {
      const { code: js } = mdxToJs("x\n", {
        mdastPlugins: [rawTemplate],
        optimizeStatic: { component: "Fragment", prop: "set:html" },
      });
      expect(js).toContain('"set:html": "<template><p>Hi</p></template>"');
    });
  });

  test("optimizeStatic preserves dynamic MDX components", () => {
    const { code: js } = mdxToJs("# Static\n\n<Dynamic />\n\nAlso static", {
      optimizeStatic: {
        component: "Fragment",
        prop: "set:html",
      },
    });
    expect(js).toContain("set:html");
    expect(js).toContain("Dynamic");
  });

  // Astro’s renderJSX drops whitespace-only HTMLString values.
  test("optimizeStatic keeps whitespace between components as a plain string", () => {
    const { code: js } = mdxToJs("<Span>hello</Span> <Span>world</Span>", {
      optimizeStatic: {
        component: "Fragment",
        prop: "set:html",
      },
    });
    expect(js).toContain('"\\n"');
    expect(js).not.toContain("set:html");
  });

  test("optimizeStatic off by default", () => {
    const { code: js } = mdxToJs("# Hello\n\nWorld");
    expect(js).not.toContain("set:html");
    expect(js).toContain('"h1"');
  });

  test("elementAttributeNameCase defaults to React casing", () => {
    const { code: js } = mdxToJs("```js\nconsole.log(1);\n```\n");
    expect(js).toContain('className: "language-js"');
    expect(js).not.toContain('class: "language-js"');
  });

  test("elementAttributeNameCase: 'html' emits HTML attribute names", () => {
    const { code: js } = mdxToJs("```js\nconsole.log(1);\n```\n\na[^1]\n\n[^1]: note\n", {
      elementAttributeNameCase: "html",
      features: { gfm: true },
    });
    expect(js).toContain('class: "language-js"');
    expect(js).not.toContain("className:");
    expect(js).toContain('class: "footnotes"');
    expect(js).toContain('"data-footnote-ref"');
    expect(js).toContain('"aria-describedby"');
  });

  test("elementAttributeNameCase only affects HAST elements, not MDX-written JSX", () => {
    const { code: js } = mdxToJs('<div className="x">hi</div>\n', {
      elementAttributeNameCase: "html",
    });
    expect(js).toContain('className: "x"');
  });

  test("elementAttributeNameCase: 'html' converts a nested appended <svg>'s own attributes", () => {
    const plugin = defineHastPlugin({
      name: "svg-append",
      element: {
        filter: ["p"],
        visit(node, ctx) {
          ctx.appendChild(node, {
            type: "element",
            tagName: "span",
            properties: {},
            children: [
              {
                type: "element",
                tagName: "svg",
                properties: { strokeWidth: "1.2", strokeLinecap: "round" },
                children: [
                  {
                    type: "element",
                    tagName: "path",
                    properties: { fillRule: "evenodd" },
                    children: [],
                  },
                ],
              },
            ],
          });
        },
      },
    });
    const { code: js } = mdxToJs("hello", {
      hastPlugins: [plugin],
      elementAttributeNameCase: "html",
    });
    expect(js).toContain('"stroke-width": "1.2"');
    expect(js).toContain('"stroke-linecap": "round"');
    expect(js).not.toContain("strokeWidth");
    expect(js).toContain('"fill-rule": "evenodd"');
  });

  test("elementAttributeNameCase: 'html' converts an appended root <svg> and setProperty names alike", () => {
    const plugin = defineHastPlugin({
      name: "svg-root-and-setprop",
      element: {
        filter: ["p", "svg"],
        visit(node, ctx) {
          if (node.tagName === "p") {
            ctx.appendChild(node, {
              type: "element",
              tagName: "svg",
              properties: { strokeWidth: "ROOT" },
              children: [
                {
                  type: "element",
                  tagName: "path",
                  properties: { strokeWidth: "NESTED" },
                  children: [],
                },
              ],
            });
            return;
          }
          ctx.setProperty(node, "strokeLinecap", "round");
        },
      },
    });
    const { code: js } = markdownToJs('<svg viewBox="0 0 1 1"></svg>\n', {
      hastPlugins: [plugin],
      elementAttributeNameCase: "html",
      features: { rawHtml: true },
    });
    expect(js).toContain('"stroke-width": "ROOT"');
    expect(js).toContain('"stroke-width": "NESTED"');
    expect(js).toContain('"stroke-linecap": "round"');
    expect(js).not.toContain("strokeWidth");
    expect(js).not.toContain("strokeLinecap");
  });

  test("elementAttributeNameCase: 'html' resolves setProperty names against the element's own schema", () => {
    const plugin = defineHastPlugin({
      name: "p-setprop",
      element: {
        filter: ["p"],
        visit(node, ctx) {
          ctx.setProperty(node, "ariaHidden", "true");
          ctx.setProperty(node, "dataFoo", "bar");
          ctx.setProperty(node, "strokeWidth", "1");
        },
      },
    });
    const { code: js } = mdxToJs("hello", {
      hastPlugins: [plugin],
      elementAttributeNameCase: "html",
    });
    expect(js).toContain('"aria-hidden": "true"');
    expect(js).toContain('"data-foo": "bar"');
    expect(js).toContain('strokeWidth: "1"');
  });

  test("rawHtml keeps the SVG schema for raw HTML inside a JSX <svg> (#249)", () => {
    // An `html` node is the only way raw HTML reaches the MDX path: `{ raw }`
    // is parsed as MDX, where `<path .../>` would already be JSX.
    const inject = defineMdastPlugin({
      name: "inject-html-path",
      paragraph() {
        return {
          type: "html" as const,
          value: '<path fill-rule="evenodd" stroke-width="2"/>',
        } as MdastNode;
      },
    });
    const { code: js } = mdxToJs('<svg viewBox="0 0 10 10">\n\ntext\n\n</svg>\n', {
      mdastPlugins: [inject],
      features: { rawHtml: true },
    });
    // The raw <path> reparses in the SVG namespace, so its attributes map to
    // the canonical SVG property names instead of passing through unknown.
    expect(js).toContain('fillRule: "evenodd"');
    expect(js).toContain('strokeWidth: "2"');
    expect(js).not.toContain("fill-rule");
  });

  test("elementAttributeNameCase: 'react' keeps SVG `datatype` apart from custom `data-*` (#250)", () => {
    const { code: js } = markdownToJs(
      '<svg datatype="rdf" data-foo="1"></svg>\n\n<div data-type="custom"></div>\n',
      { features: { rawHtml: true } },
    );
    // `datatype` is a real SVG attribute (hast `dataType`), so React casing
    // must not kebab-case it like a custom data property.
    expect(js).toContain('datatype: "rdf"');
    expect(js).toContain('"data-foo": "1"');
    // On HTML elements `dataType` is only ever the custom `data-type`.
    expect(js).toContain('"data-type": "custom"');
    expect(js).not.toContain('"data-type": "rdf"');
  });

  test.each([
    ["script", 'if (a<b && c) { const label = "&copy;"; }'],
    ["style", 'a::before { content: "<b>&copy;"; }'],
  ])("rawHtml preserves plugin-created %s text inside JSX svg", (tag, value) => {
    const inject = defineMdastPlugin({
      name: "inject-svg-text",
      paragraph(): MdastNode {
        return {
          type: "paragraph",
          data: { hName: tag },
          children: [{ type: "text", value }],
        };
      },
    });
    const tree = mdxToHast("<svg>\n\ntext\n\n</svg>", {
      mdastPlugins: [inject],
      features: { rawHtml: true },
      position: false,
    });
    expect(tree.type).toBe("root");
    if (tree.type !== "root") throw new Error("expected a root");
    expect(tree.children).toEqual([
      expect.objectContaining({
        type: "mdxJsxFlowElement",
        name: "svg",
        children: [
          {
            type: "element",
            tagName: tag,
            properties: {},
            children: [{ type: "text", value }],
          },
        ],
      }),
    ]);
  });

  test("rawHtml preserves children and siblings of a plugin-created SVG input", () => {
    const path: Custom = {
      type: "custom",
      data: { hName: "path", hProperties: { fillRule: "evenodd" } },
      children: [],
    };
    const inject = defineMdastPlugin({
      name: "inject-svg-input",
      paragraph(node, ctx) {
        ctx.replaceNode(node, {
          type: "custom",
          data: { hName: "g" },
          children: [{ type: "custom", data: { hName: "input" }, children: [path] }, path],
        });
      },
    });
    const tree = mdxToHast("<svg>\n\ntext\n\n</svg>", {
      mdastPlugins: [inject],
      features: { rawHtml: true },
      position: false,
    });
    const expectedPath = {
      type: "element",
      tagName: "path",
      properties: { fillRule: "evenodd" },
      children: [],
    };
    expect(tree.type).toBe("root");
    if (tree.type !== "root") throw new Error("expected a root");
    expect(tree.children).toEqual([
      expect.objectContaining({
        type: "mdxJsxFlowElement",
        name: "svg",
        children: [
          {
            type: "element",
            tagName: "g",
            properties: {},
            children: [
              { type: "element", tagName: "input", properties: {}, children: [expectedPath] },
              expectedPath,
            ],
          },
        ],
      }),
    ]);
  });

  test.each(["svg", "foreignObject", "desc", "title"])(
    "optimizeStatic preserves the content namespace below a dynamic %s",
    (tag) => {
      const inject = defineMdastPlugin({
        name: "inject-html-in-svg",
        paragraph(node, ctx) {
          ctx.replaceNode(node, {
            type: "custom",
            data: { hName: "g" },
            children: [
              { type: "custom", data: { hName: "input" }, children: [] },
              {
                type: "custom",
                data: { hName: "script" },
                children: [{ type: "text", value: "a<b & &copy;" }],
              },
            ],
          });
        },
      });
      const source =
        tag === "svg"
          ? "<svg>{value}\n\ntext\n\n</svg>"
          : `<svg><${tag}>{value}\n\ntext\n\n</${tag}></svg>`;
      const { code } = mdxToJs(source, {
        mdastPlugins: [inject],
        features: { rawHtml: true },
        optimizeStatic: { component: "Fragment", prop: "set:html" },
      });
      expect(code).toContain(
        tag === "svg"
          ? '"set:html": "<g><input></input><script>a&lt;b &amp; &amp;copy;'
          : '"set:html": "<g><input><script>a<b & &copy;',
      );
    },
  );

  test("style attribute parses into an object by default (DOM casing)", () => {
    const { code: js } = mdxToJs("| a | b |\n|:--|--:|\n| c | d |\n", {
      features: { gfm: true },
    });
    expect(js).toContain('style: { textAlign: "right" }');
    expect(js).toContain('style: { textAlign: "left" }');
    expect(js).not.toContain('style: "text-align');
  });

  test("stylePropertyNameCase: 'css' keeps kebab-case keys", () => {
    const { code: js } = mdxToJs("| a | b |\n|:--|--:|\n| c | d |\n", {
      features: { gfm: true },
      stylePropertyNameCase: "css",
    });
    expect(js).toContain('"text-align": "right"');
    expect(js).toContain('"text-align": "left"');
    expect(js).not.toContain("textAlign:");
  });

  test("stylePropertyNameCase via hast plugin: vendor prefixes and custom properties", () => {
    // Plugin-supplied styles exercise parsing beyond the table-alignment path.
    const setStyle = defineHastPlugin({
      name: "set-style",
      element: {
        filter: ["p"],
        visit(node, ctx) {
          ctx.setProperty(
            node,
            "style",
            "background-color: red; -webkit-line-clamp: 2; --tmLabel: blue; --x: 1",
          );
        },
      },
    });

    const dom = mdxToJs("hi\n", { hastPlugins: [setStyle] }).code;
    expect(dom).toContain('backgroundColor: "red"');
    expect(dom).toContain('WebkitLineClamp: "2"');
    expect(dom).toContain('"--tmLabel": "blue"');
    expect(dom).toContain('"--x": "1"');

    const css = mdxToJs("hi\n", {
      hastPlugins: [setStyle],
      stylePropertyNameCase: "css",
    }).code;
    expect(css).toContain('"background-color": "red"');
    expect(css).toContain('"-webkit-line-clamp": "2"');
    expect(css).toContain('"--tmLabel": "blue"');
    expect(css).toContain('"--x": "1"');
  });

  test("case-insensitive standard property names are lowercased", () => {
    const setStyle = defineHastPlugin({
      name: "set-style",
      element: {
        filter: ["p"],
        visit(node, ctx) {
          ctx.setProperty(node, "style", "COLOR: red");
        },
      },
    });

    const { code } = mdxToJs("hi\n", { hastPlugins: [setStyle] });
    expect(code).toContain('color: "red"');
    expect(code).not.toContain("COLOR");
  });

  test("style on MDX-written JSX is preserved as a string", () => {
    const { code: js } = mdxToJs('<div style="color: red">hi</div>\n');
    expect(js).toContain('style: "color: red"');
    expect(js).not.toContain("style: {");
  });

  test("rawHtml preserves curly braces as literal text", () => {
    const plugin = defineMdastPlugin({
      name: "raw-html-braces",
      code() {
        return {
          rawHtml: '<pre class="shiki"><code><span style="color:red">{foo: 1}</span></code></pre>',
        };
      },
    });

    const { code: js } = mdxToJs("```js\nconst x = {foo: 1}\n```", {
      mdastPlugins: [plugin],
    });

    expect(js).toContain('"{"');
    expect(js).toContain('"}"');
    expect(js).toContain("foo: 1");
    expect(js).not.toContain("Could not parse");
    expect(js).toContain("shiki");
  });

  test("rawHtml with multiline shiki output preserves all content", () => {
    const shikiHtml = `<pre class="shiki github-dark" style="background-color:#24292e"><code><span class="line"><span style="color:#F97583">const</span><span style="color:#E1E4E8"> x = </span><span style="color:#B392F0">{</span></span>\n<span class="line"><span style="color:#E1E4E8">  foo: </span><span style="color:#79B8FF">1</span></span>\n<span class="line"><span style="color:#B392F0">}</span></span></code></pre>`;

    const plugin = defineMdastPlugin({
      name: "raw-html-shiki",
      code() {
        return { rawHtml: shikiHtml };
      },
    });

    const { code: js } = mdxToJs("```js\nconst x = {\n  foo: 1\n}\n```", {
      mdastPlugins: [plugin],
    });

    expect(js).toContain("const");
    expect(js).toContain("foo");
    expect(js).toContain("shiki");
    expect(js).not.toContain("Could not parse");
  });

  test("MDX expression in heading is preserved", () => {
    const { code: js } = mdxToJs("# {title}");
    expect(js).toContain("children: title");
  });

  test("MDX expression mixed with text in heading", () => {
    const { code: js } = mdxToJs("## Hello {name}");
    expect(js).toContain('"Hello "');
    expect(js).toContain("name");
  });

  test("MDX frontmatter expression in heading", () => {
    const { code: js } = mdxToJs("# {frontmatter.title}");
    expect(js).toContain("frontmatter.title");
  });

  test("sync HAST plugin works", () => {
    const plugin = defineHastPlugin({
      name: "class-adder",
      element: {
        filter: [],
        visit(node, ctx) {
          ctx.setProperty(node, "class", "added");
        },
      },
    });

    const { html } = markdownToHtml("# Hello", {
      hastPlugins: [plugin],
    });
    expect(html).toContain('class="added"');
  });

  test("filtered element visitor - single tag", () => {
    const plugin = defineHastPlugin({
      name: "link-class",
      element: {
        filter: ["a"],
        visit(node, ctx) {
          ctx.setProperty(node, "class", "link");
        },
      },
    });

    const { html } = markdownToHtml("# Hello\n\n[click](https://example.com)", {
      hastPlugins: [plugin],
    });
    expect(html).toContain('class="link"');
    expect(html).toContain("click");
    expect(html).toMatch(/<h1>Hello<\/h1>/);
  });

  test("filtered element visitor - multiple tags", () => {
    const plugin = defineHastPlugin({
      name: "heading-class",
      element: {
        filter: ["h1", "h2"],
        visit(node, ctx) {
          ctx.setProperty(node, "class", "heading");
        },
      },
    });

    const { html } = markdownToHtml("# One\n\n## Two\n\nParagraph", {
      hastPlugins: [plugin],
    });
    expect(html).toContain('<h1 class="heading">');
    expect(html).toContain('<h2 class="heading">');
    expect(html).not.toContain('<p class="heading">');
  });

  test("filtered element visitor - array of filter groups", () => {
    const plugin = defineHastPlugin({
      name: "multi-filter",
      element: [
        {
          filter: ["h1"],
          visit(node, ctx) {
            ctx.setProperty(node, "id", "title");
          },
        },
        {
          filter: ["a"],
          visit(node, ctx) {
            ctx.setProperty(node, "target", "_blank");
          },
        },
      ],
    });

    const { html } = markdownToHtml("# Title\n\n[link](https://example.com)", {
      hastPlugins: [plugin],
    });
    expect(html).toContain('id="title"');
    expect(html).toContain('target="_blank"');
  });

  test("filtered element visitors work alongside unfiltered text visitors", () => {
    const plugin = defineHastPlugin({
      name: "mixed",
      element: {
        filter: ["h1"],
        visit(node, ctx) {
          ctx.setProperty(node, "class", "heading");
        },
      },
      text() {},
    });

    const { html } = markdownToHtml("# Hello", {
      hastPlugins: [plugin],
    });
    expect(html).toContain('<h1 class="heading">Hello</h1>');
  });

  test("async MDAST visitor - replaces code block after await", async () => {
    const plugin = defineMdastPlugin({
      name: "async-code",
      async code() {
        await new Promise((r) => setTimeout(r, 1));
        return { rawHtml: "<pre>async-highlighted</pre>" };
      },
    });

    const result = mdxToJs("```js\ncode\n```", { mdastPlugins: [plugin] });
    expect(result).toBeInstanceOf(Promise);
    const { code: js } = await result;
    expect(js).toContain("async-highlighted");
  });

  test("sync MDAST plugins return synchronously", () => {
    const plugin = defineMdastPlugin({
      name: "sync-mdast",
      heading(node, ctx) {
        ctx.setProperty(node, "depth", 2);
      },
    });

    const result = mdxToJs("# Title", { mdastPlugins: [plugin] });
    expect(result).not.toBeInstanceOf(Promise);
  });

  test("async HAST visitor - replaces element after await", async () => {
    const plugin = defineHastPlugin({
      name: "async-replace",
      element: {
        filter: ["pre"],
        async visit(node, ctx) {
          await new Promise((r) => setTimeout(r, 1));
          ctx.replaceNode(node, { type: "raw", value: "<pre>highlighted</pre>" } as HastNode);
        },
      },
    });

    const result = markdownToHtml("```js\ncode\n```", { hastPlugins: [plugin] });
    expect(result).toBeInstanceOf(Promise);
    const { html } = await result;
    expect(html).toContain("highlighted");
  });

  test("async HAST visitor - multiple async visitors run in parallel", async () => {
    const order: string[] = [];
    const plugin = defineHastPlugin({
      name: "async-parallel",
      element: {
        filter: ["h1", "h2"],
        async visit(node, ctx) {
          const tag = node.tagName;
          order.push(`start:${tag}`);
          await new Promise((r) => setTimeout(r, tag === "h1" ? 10 : 1));
          order.push(`end:${tag}`);
          ctx.setProperty(node, "class", "processed");
        },
      },
    });

    const { html } = await markdownToHtml("# One\n\n## Two", { hastPlugins: [plugin] });
    expect(html).toContain('class="processed"');
    expect(order[0]).toBe("start:h1");
    expect(order[1]).toBe("start:h2");
  });

  test("mixed sync and async plugins - sync has zero overhead", async () => {
    const syncPlugin = defineHastPlugin({
      name: "sync-class",
      element: {
        filter: ["h1"],
        visit(node, ctx) {
          ctx.setProperty(node, "id", "sync");
        },
      },
    });

    const asyncPlugin = defineHastPlugin({
      name: "async-class",
      element: {
        filter: ["p"],
        async visit(node, ctx) {
          await new Promise((r) => setTimeout(r, 1));
          ctx.setProperty(node, "class", "async");
        },
      },
    });

    const result = markdownToHtml("# Title\n\nParagraph", {
      hastPlugins: [syncPlugin, asyncPlugin],
    });
    const { html } = await result;
    expect(html).toContain('id="sync"');
    expect(html).toContain('class="async"');
  });

  test("sync-only plugins return synchronously", () => {
    const plugin = defineHastPlugin({
      name: "sync-only",
      element: {
        filter: ["h1"],
        visit(node, ctx) {
          ctx.setProperty(node, "id", "test");
        },
      },
    });

    const result = markdownToHtml("# Hello", { hastPlugins: [plugin] });
    expect(result).not.toBeInstanceOf(Promise);
    if (result instanceof Promise) return;
    expect(result.html).toContain('id="test"');
  });

  test("mdast setProperty + returning same node preserves mutation", () => {
    const plugin = defineMdastPlugin({
      name: "bump-heading",
      heading(node, ctx) {
        if (node.depth < 6) {
          ctx.setProperty(node, "depth", (node.depth + 1) as 1 | 2 | 3 | 4 | 5 | 6);
        }
        return node;
      },
    });

    const { html } = markdownToHtml("# Hello", { mdastPlugins: [plugin] });
    expect(html).toContain("<h2>");
    expect(html).not.toContain("<h1>");
  });

  test("hast setProperty on text node updates value", () => {
    const plugin = defineHastPlugin({
      name: "uppercase-text",
      text(node, ctx) {
        ctx.setProperty(node, "value", node.value.toUpperCase());
      },
    });

    const { html } = markdownToHtml("hello world", { hastPlugins: [plugin] });
    expect(html).toContain("HELLO WORLD");
  });

  test("reading time plugin counts words across text nodes", () => {
    function createReadingTimePlugin() {
      let wordCount = 0;
      const plugin = defineMdastPlugin({
        name: "reading-time",
        text(node) {
          if (node.type === "text") {
            wordCount += node.value.split(/\s+/).length;
          }
        },
      });
      return {
        plugin,
        get minutes() {
          return Math.ceil(wordCount / 200);
        },
        get wordCount() {
          return wordCount;
        },
      };
    }

    const readingTime = createReadingTimePlugin();
    const { html } = markdownToHtml(
      "# Hello\n\nThis is a paragraph with some words in it.\n\nAnother paragraph here.",
      { mdastPlugins: [readingTime.plugin] },
    );
    expect(html).toContain("<h1>");
    expect(readingTime.wordCount).toBeGreaterThan(0);
    expect(readingTime.minutes).toBe(1);
  });

  test("spread node with override replaces correctly", () => {
    const plugin = defineMdastPlugin({
      name: "spread-replace",
      heading(node) {
        return { ...node, depth: 2 } as typeof node;
      },
    });

    const { html } = markdownToHtml("# Hello", { mdastPlugins: [plugin] });
    expect(html).toContain("<h2>");
    expect(html).toContain("Hello");
    expect(html).not.toContain("<h1>");
  });

  test("emoji shortcode replacement", () => {
    const emojis = defineMdastPlugin({
      name: "emojis",
      text(node, ctx) {
        if (node.type === "text" && node.value.includes(":wave:")) {
          ctx.setProperty(node, "value", node.value.replaceAll(":wave:", "\u{1F44B}"));
        }
      },
    });

    const { html } = markdownToHtml("Hello :wave: world :wave:", {
      mdastPlugins: [emojis],
    });
    expect(html).toContain("\u{1F44B}");
    expect(html).not.toContain(":wave:");
  });

  test("async shiki highlighting via mdast plugin", async () => {
    const { createHighlighter } = await import("shiki");
    const highlighter = await createHighlighter({ themes: ["github-dark"], langs: ["js"] });

    const asyncHighlight = defineMdastPlugin({
      name: "async-highlight",
      async code(node) {
        if (node.type === "code") {
          const html = await highlighter.codeToHtml(node.value, {
            lang: node.lang ?? "text",
            theme: "github-dark",
          });
          return { rawHtml: html };
        }
      },
    });

    const result = markdownToHtml("```js\nconsole.log(1)\n```", {
      mdastPlugins: [asyncHighlight],
    });
    expect(result).toBeInstanceOf(Promise);
    const { html } = await result;
    expect(html).toContain("shiki");
    expect(html).toContain("console");
    expect(html).not.toContain('<code class="language-js">');
  });

  test("unwrap images from paragraphs", () => {
    const unwrapImages = defineMdastPlugin({
      name: "unwrap-images",
      paragraph(node) {
        if (node.type === "paragraph") {
          const child = node.children[0];
          if (node.children.length === 1 && child?.type === "image") {
            return child;
          }
        }
      },
    });

    const { html } = markdownToHtml("![alt text](https://example.com/img.png)", {
      mdastPlugins: [unwrapImages],
    });
    expect(html).toContain('<img src="https://example.com/img.png" alt="alt text">');
    expect(html).not.toContain("<p>");
  });
});

describe("markdownToJs", () => {
  test("basic Markdown compilation", () => {
    const { code: js } = markdownToJs("# Hello\n\nWorld");
    expect(js).toContain("function MDXContent");
    expect(js).toContain("Hello");
  });

  test("curly braces stay literal text instead of becoming an expression", () => {
    const source = "Hello {xxx} world";
    const { code: js } = markdownToJs(source);
    expect(js).toContain('"Hello {xxx} world"');

    const { code: mdxJs } = mdxToJs(source);
    expect(mdxJs).not.toContain('"Hello {xxx} world"');
    expect(mdxJs).toContain("xxx");
  });

  test("import/export lines stay literal text instead of becoming ESM", () => {
    const { code: js } = markdownToJs("export const a = 1");
    expect(js).toContain('"export const a = 1"');
    expect(js).not.toContain("export const a = 1;");
  });

  test("returns frontmatter", () => {
    const { code: js, frontmatter } = markdownToJs("---\ntitle: Hi\n---\n# Body");
    expect(frontmatter).toEqual({ kind: "yaml", value: "title: Hi" });
    expect(js).toContain("Body");
  });

  test("raw HTML is dropped by default, keeping the inner text", () => {
    const { code: js } = markdownToJs("a <b>bold</b> word");
    expect(js).toContain("bold");
    expect(js).not.toContain('b: "b"');
    expect(js).not.toContain("<b>");
  });

  test("an HTML comment does not stop the compile", () => {
    const { code: js } = markdownToJs("<!-- prettier-ignore -->\n\nkept");
    expect(js).toContain("kept");
    expect(js).not.toContain("prettier-ignore");
  });

  test("raw HTML becomes real elements with rawHtml", () => {
    const { code: js } = markdownToJs("a <b>bold</b> word", { features: { rawHtml: true } });
    expect(js).toContain('b: "b"');
    expect(js).toContain("bold");
  });

  test("an mdast html node from a plugin is dropped too, unlike under mdxToJs", () => {
    const injectHtml = defineMdastPlugin({
      name: "inject-html",
      paragraph() {
        return { type: "html" as const, value: "<b>x</b>" } as MdastNode;
      },
    });

    expect(() => markdownToJs("p", { mdastPlugins: [injectHtml] })).not.toThrow();
    expect(() => mdxToJs("p", { mdastPlugins: [injectHtml] })).toThrow(/raw/);
  });

  test("MDAST plugin affects output", () => {
    const removeHeadings = defineMdastPlugin({
      name: "remove-headings",
      heading(node, ctx) {
        ctx.removeNode(node);
      },
    });

    const { code: js } = markdownToJs("# Gone\n\nKept {x}", {
      mdastPlugins: [removeHeadings],
    });
    expect(js).not.toContain("Gone");
    expect(js).toContain('"Kept {x}"');
  });

  test("HAST plugin affects output", () => {
    const addClass = defineHastPlugin({
      name: "add-class",
      element: {
        filter: ["p"],
        visit(node) {
          return {
            type: "element" as const,
            tagName: node.tagName,
            properties: { class: "prose" },
            children: node.children,
            data: undefined,
          } as HastNode;
        },
      },
    });

    const { code: js } = markdownToJs("Hello {x}", { hastPlugins: [addClass] });
    expect(js).toContain('class: "prose"');
    expect(js).toContain('"Hello {x}"');
  });

  // Each pipeline creates its arena separately, so every path must preserve the source format.
  describe("every pipeline path", () => {
    const src = "---\ntitle: T\n---\n\npara <b>x</b>\n";
    const noopMdast = defineMdastPlugin({ name: "noop-mdast", paragraph() {} });
    const noopHast = defineHastPlugin({
      name: "noop-hast",
      element: { filter: ["p"], visit() {} },
    });
    const mutatingHast = defineHastPlugin({
      name: "mutating-hast",
      element: {
        filter: ["p"],
        visit(node, ctx) {
          ctx.setProperty(node, "data-seen", "1");
        },
      },
    });
    const paths: Array<[string, MarkdownToJsOptions]> = [
      ["fast path", {}],
      ["mdast plugins only", { mdastPlugins: [noopMdast] }],
      ["hast plugins only", { hastPlugins: [noopHast] }],
      ["hast plugins with mutations", { hastPlugins: [mutatingHast] }],
      ["both plugin kinds", { mdastPlugins: [noopMdast], hastPlugins: [mutatingHast] }],
    ];

    for (const [name, options] of paths) {
      test(`${name}: returns frontmatter and drops raw HTML`, async () => {
        const { code: js, frontmatter } = await markdownToJs(src, options);
        expect(frontmatter).toEqual({ kind: "yaml", value: "title: T" });
        expect(js).toContain("para");
        expect(js).not.toContain('b: "b"');
        expect(js).not.toContain("<b>");
      });

      test(`${name}: applies rawHtml`, async () => {
        const { code: js } = await markdownToJs("a <b>x</b>", {
          ...options,
          features: { rawHtml: true },
        });
        expect(js).toContain('b: "b"');
      });
    }
  });

  describe("raw HTML and plugins", () => {
    test("a hast plugin sees raw nodes before they are dropped", () => {
      const seen: string[] = [];
      const spy = defineHastPlugin({
        name: "spy",
        raw(node) {
          seen.push(node.value);
        },
      });
      markdownToJs("a <b>x</b>", { hastPlugins: [spy] });
      expect(seen).toEqual(["<b>", "</b>"]);
    });

    test("a hast plugin can replace a raw node with an element", () => {
      const rewrite = defineHastPlugin({
        name: "rewrite-raw",
        raw(node) {
          return {
            type: "element" as const,
            tagName: "code",
            properties: {},
            children: [{ type: "text" as const, value: node.value }],
          } as HastNode;
        },
      });
      const { code: js } = markdownToJs("a <b>x</b>", { hastPlugins: [rewrite] });
      expect(js).toContain('code: "code"');
      expect(js).toContain('"<b>"');
    });

    test("a raw node a hast plugin returns is dropped like any other", () => {
      const inject = defineHastPlugin({
        name: "inject-raw",
        element: {
          filter: ["p"],
          visit() {
            return { type: "raw" as const, value: "<b>bold</b>" } as HastNode;
          },
        },
      });
      const { code: js } = markdownToJs("p", { hastPlugins: [inject] });
      expect(js).not.toContain("bold");
    });

    test("an mdast plugin's { raw } insertion keeps only its text", () => {
      const inject = defineMdastPlugin({
        name: "inject-raw",
        paragraph() {
          return { raw: "<b>bold</b>", mdxExpressions: false };
        },
      });
      const { code: js } = markdownToJs("p", { mdastPlugins: [inject] });
      expect(js).toContain("bold");
      expect(js).not.toContain('b: "b"');
    });

    test("an mdast plugin's { raw } insertion becomes elements with rawHtml", () => {
      const inject = defineMdastPlugin({
        name: "inject-raw",
        paragraph() {
          return { raw: "<b>bold</b>", mdxExpressions: false };
        },
      });
      const { code: js } = markdownToJs("p", {
        mdastPlugins: [inject],
        features: { rawHtml: true },
      });
      expect(js).toContain('b: "b"');
    });

    test.each(["raw", "rawHtml"] as const)(
      "%s replacing inline text does not add a paragraph wrapper",
      (kind) => {
        const replace = defineMdastPlugin({
          name: `replace-inline-text-with-${kind}`,
          text(node) {
            const value = `<mark>${node.value}</mark>`;
            return kind === "raw" ? { raw: value } : { rawHtml: value };
          },
        });

        const { html } = markdownToHtml("before target after", { mdastPlugins: [replace] });
        expect(html).toBe("<p><mark>before target after</mark></p>\n");
      },
    );

    test.each([
      ["heading", "# target", "<h1><mark>target</mark></h1>\n"],
      ["emphasis", "*target*", "<p><em><mark>target</mark></em></p>\n"],
      ["strong", "**target**", "<p><strong><mark>target</mark></strong></p>\n"],
      [
        "link",
        "[target](https://example.com)",
        '<p><a href="https://example.com"><mark>target</mark></a></p>\n',
      ],
    ])("raw text replacement stays inline in a %s", (_parent, source, expected) => {
      const replace = defineMdastPlugin({
        name: "replace-inline-text-with-raw",
        text(node) {
          return node.value === "target" ? { raw: `<mark>${node.value}</mark>` } : undefined;
        },
      });

      const { html } = markdownToHtml(source, { mdastPlugins: [replace] });
      expect(html).toBe(expected);
    });

    test.each(["insertBefore", "insertAfter"] as const)(
      "raw %s in phrasing content does not add a paragraph wrapper",
      (operation) => {
        const insert = defineMdastPlugin({
          name: `insert-raw-${operation}`,
          text(node, context) {
            if (node.value === "target") context[operation](node, { raw: "<mark>x</mark>" });
          },
        });

        const { html } = markdownToHtml("**target**", { mdastPlugins: [insert] });
        const mark = operation === "insertBefore" ? "<mark>x</mark>target" : "target<mark>x</mark>";
        expect(html).toBe(`<p><strong>${mark}</strong></p>\n`);
      },
    );

    test.each(["raw", "rawHtml"] as const)(
      "%s appendChild in phrasing content does not add a paragraph wrapper",
      (kind) => {
        const append = defineMdastPlugin({
          name: `append-${kind}-to-paragraph`,
          paragraph(node, context) {
            const content = "<mark>x</mark>";
            context.appendChild(node, kind === "raw" ? { raw: content } : { rawHtml: content });
          },
        });

        const { html } = markdownToHtml("before", { mdastPlugins: [append] });
        expect(html).toBe("<p>before<mark>x</mark></p>\n");
      },
    );

    test("appendChild adds text to the existing paragraph", () => {
      const append = defineMdastPlugin({
        name: "append-text-to-paragraph",
        paragraph(node, context) {
          context.appendChild(node, { type: "text", value: " and more" });
        },
      });

      const { html } = markdownToHtml("Existing", { mdastPlugins: [append] });
      expect(html).toBe("<p>Existing and more</p>\n");
    });

    test.each(["insertBefore", "insertAfter"] as const)(
      "raw %s on a paragraph inserts a sibling paragraph",
      (operation) => {
        const insert = defineMdastPlugin({
          name: `insert-raw-paragraph-${operation}`,
          paragraph(node, context) {
            context[operation](node, { raw: "Some Sentence" });
          },
        });

        const { html } = markdownToHtml("Existing", { mdastPlugins: [insert] });
        const expected =
          operation === "insertBefore"
            ? "<p>Some Sentence</p>\n<p>Existing</p>\n"
            : "<p>Existing</p>\n<p>Some Sentence</p>\n";
        expect(html).toBe(expected);
      },
    );

    test("raw prependChild in phrasing content does not add a paragraph wrapper", () => {
      const prepend = defineMdastPlugin({
        name: "prepend-raw-to-paragraph",
        paragraph(node, context) {
          context.prependChild(node, { raw: "<mark>x</mark>" });
        },
      });

      const { html } = markdownToHtml("before", { mdastPlugins: [prepend] });
      expect(html).toBe("<p><mark>x</mark>before</p>\n");
    });

    test("raw insertChildAt in phrasing content does not add a paragraph wrapper", () => {
      const insert = defineMdastPlugin({
        name: "insert-raw-at-index-in-paragraph",
        paragraph(node, context) {
          context.insertChildAt(node, 0, { raw: "<mark>x</mark>" });
        },
      });

      const { html } = markdownToHtml("before", { mdastPlugins: [insert] });
      expect(html).toBe("<p><mark>x</mark>before</p>\n");
    });

    test("raw block content passes through in phrasing content", () => {
      const insert = defineMdastPlugin({
        name: "insert-blocks-into-phrasing-content",
        text(node, context) {
          if (node.value === "target") context.insertBefore(node, { raw: "one\n\ntwo" });
        },
      });

      const { html } = markdownToHtml("**target**", { mdastPlugins: [insert] });
      expect(html).toBe("<p><strong><p>one</p><p>two</p>target</strong></p>\n");
    });

    test("raw appendChild in flow content keeps its paragraph wrapper", () => {
      const append = defineMdastPlugin({
        name: "append-raw-to-blockquote",
        blockquote(node, context) {
          context.appendChild(node, { raw: "<mark>x</mark>" });
        },
      });

      const { html } = markdownToHtml("> before", { mdastPlugins: [append] });
      expect(html).toBe("<blockquote>\n<p>before</p>\n<p><mark>x</mark></p>\n</blockquote>\n");
    });

    test("the mdxToJs error points at both escape hatches", () => {
      const injectHtml = defineMdastPlugin({
        name: "inject-html",
        paragraph() {
          return { type: "html" as const, value: "<b>x</b>" } as MdastNode;
        },
      });
      expect(() => mdxToJs("p", { mdastPlugins: [injectHtml] })).toThrow(/rawHtml/);
      expect(() => mdxToJs("p", { mdastPlugins: [injectHtml] })).toThrow(/mdxExpressions/);
    });

    test("optimizeStatic injects raw HTML verbatim instead of dropping it", () => {
      const { code: js } = markdownToJs("a <b>bold</b> word", {
        optimizeStatic: { component: "Fragment", prop: "set:html" },
      });
      expect(js).toContain('"set:html": "<p>a <b>bold</b> word</p>"');
    });
  });

  describe("JS output options", () => {
    test("compiles to an ES module by default", () => {
      const { code: js } = markdownToJs("# Hello");
      expect(js).toContain('import { jsx as _jsx } from "react/jsx-runtime"');
      expect(js).toContain("export default MDXContent;");
      expect(js).not.toContain("arguments[0]");
    });

    test("outputFormat: 'function-body' reads the runtime from arguments[0]", () => {
      const { code: js } = markdownToJs("# Hello", { outputFormat: "function-body" });
      expect(js).toContain("arguments[0]");
      expect(js).not.toContain("import {");
      expect(js).not.toContain("export default");
    });

    test("jsxImportSource selects the runtime module", () => {
      const { code: js } = markdownToJs("# Hello", { jsxImportSource: "preact" });
      expect(js).toContain('from "preact/jsx-runtime"');
    });

    test("jsxRuntime: 'classic' emits createElement calls", () => {
      const { code: js } = markdownToJs("# Hello", { jsxRuntime: "classic" });
      expect(js).toContain('import React from "react"');
      expect(js).toContain("React.createElement");
    });

    test("providerImportSource pulls components from the provider", () => {
      const { code: js } = markdownToJs("# Hello", { providerImportSource: "@mdx-js/react" });
      expect(js).toContain(
        'import { useMDXComponents as _provideComponents } from "@mdx-js/react"',
      );
      expect(js).toContain("_provideComponents()");
    });

    test("development uses the dev runtime and positions each element", () => {
      const { code: js } = markdownToJs("# Hello\n\nWorld", { development: true });
      expect(js).toContain('from "react/jsx-dev-runtime"');
      expect(js).toContain("_jsxDEV");
      expect(js).toContain('fileName: "<source.js>"');
      expect(js).toContain("lineNumber: 1");
      expect(js).toContain("lineNumber: 3");
    });

    test("jsx: true keeps JSX and names the runtime in pragma comments", () => {
      const { code: js } = markdownToJs("# Hello", { jsx: true, jsxImportSource: "preact" });
      expect(js).toContain("<_components.h1>");
      expect(js).not.toContain("_jsx(");
      expect(js.startsWith("/*@jsxRuntime automatic*/\n/*@jsxImportSource preact*/\n")).toBe(true);
    });

    test("pragma comments are left out once the JSX is compiled away", () => {
      const { code: js } = markdownToJs("# Hello", { jsxImportSource: "preact" });
      expect(js).not.toContain("@jsxRuntime");
      expect(js).toContain('from "preact/jsx-runtime"');
    });

    test("elementAttributeNameCase: 'html' emits HTML attribute names", () => {
      const { code: js } = markdownToJs("```js\nconsole.log(1);\n```\n", {
        elementAttributeNameCase: "html",
      });
      expect(js).toContain('class: "language-js"');
      expect(js).not.toContain("className:");
    });

    test("stylePropertyNameCase: 'css' keeps kebab-case keys", () => {
      const { code: js } = markdownToJs("| a | b |\n|:--|--:|\n| c | d |\n", {
        stylePropertyNameCase: "css",
      });
      expect(js).toContain('"text-align": "right"');
      expect(js).not.toContain("textAlign:");
    });

    test("optimizeStatic collapses a static subtree", () => {
      const { code: js } = markdownToJs("# Hello\n\nWorld", {
        optimizeStatic: { component: "Fragment", prop: "set:html" },
      });
      expect(js).toContain("set:html");
      expect(js).not.toContain('h1: "h1"');
    });
  });
});

describe("position: false", () => {
  const MD = "# Hi\n\nSome *text* with [a link](/u).\n";
  const MDX = '# Hi\n\n<Comp x="1" />\n';

  const cases: ReadonlyArray<readonly [string, () => TreeLike, () => TreeLike]> = [
    ["markdownToMdast", () => markdownToMdast(MD), () => markdownToMdast(MD, { position: false })],
    ["mdxToMdast", () => mdxToMdast(MDX), () => mdxToMdast(MDX, { position: false })],
    ["markdownToHast", () => markdownToHast(MD), () => markdownToHast(MD, { position: false })],
    ["mdxToHast", () => mdxToHast(MDX), () => mdxToHast(MDX, { position: false })],
  ];

  for (const [name, withPositions, without] of cases) {
    test(`${name} records positions by default and drops them on request`, () => {
      expect(hasAnyPosition(withPositions())).toBe(true);
      expect(hasAnyPosition(without())).toBe(false);
    });

    test(`${name} builds the same tree either way`, () => {
      expect(shape(without())).toEqual(shape(withPositions()));
    });
  }
});

describe("markdownToMdast", () => {
  test("returns an mdast root", () => {
    const tree = markdownToMdast("# Hello\n\nWorld");
    expect(tree.type).toBe("root");
    if (tree.type !== "root") return;
    expect(tree.children).toHaveLength(2);
    const heading = tree.children[0]!;
    expect(heading.type).toBe("heading");
    if (heading.type !== "heading") return;
    expect(heading.depth).toBe(1);
    expect(tree.children[1]!.type).toBe("paragraph");
  });

  test("code block has lang and value", () => {
    const tree = markdownToMdast("```js\nconsole.log(1)\n```");
    if (tree.type !== "root") return;
    const code = tree.children[0]!;
    expect(code.type).toBe("code");
    if (code.type !== "code") return;
    expect(code.lang).toBe("js");
    expect(code.value).toContain("console.log(1)");
  });
});

describe("mdxToMdast", () => {
  test("parses JSX elements", () => {
    const tree = mdxToMdast('<MyComponent foo="bar" />');
    expect(tree.type).toBe("root");
    if (tree.type !== "root") return;
    const jsx = tree.children[0]!;
    expect(jsx.type).toBe("mdxJsxFlowElement");
    if (jsx.type !== "mdxJsxFlowElement") return;
    expect(jsx.name).toBe("MyComponent");
  });
});

describe("markdownToHast", () => {
  test("returns a hast root", () => {
    const tree = markdownToHast("# Hello\n\nWorld");
    expect(tree.type).toBe("root");
    if (tree.type !== "root") return;
    expect(tree.children.length).toBeGreaterThan(0);
    const h1 = tree.children[0]!;
    expect(h1.type).toBe("element");
    if (h1.type !== "element") return;
    expect(h1.tagName).toBe("h1");
  });
});

describe("mdxToHast", () => {
  test("returns a hast root with MDX elements", () => {
    const tree = mdxToHast("<MyComponent />");
    expect(tree.type).toBe("root");
    if (tree.type !== "root") return;
    const jsx = tree.children[0]!;
    expect(jsx.type).toBe("mdxJsxFlowElement");
    if (jsx.type !== "mdxJsxFlowElement") return;
    expect(jsx.name).toBe("MyComponent");
  });
});

describe("smartPunctuation options", () => {
  const input = `"Hello," she said -- it was... unexpected.`;

  test("boolean true enables all smart punctuation", () => {
    const { html } = markdownToHtml(input, {
      features: { smartPunctuation: true },
    });
    expect(html).toContain("\u201c");
    expect(html).toContain("\u201d");
    expect(html).toContain("\u2013");
    expect(html).toContain("\u2026");
    expect(html).not.toContain("--");
    expect(html).not.toContain("...");
  });

  test("boolean false disables all smart punctuation", () => {
    const { html } = markdownToHtml(input, {
      features: { smartPunctuation: false },
    });
    expect(html).toContain('"');
    expect(html).toContain("--");
    expect(html).toContain("...");
  });

  test("quotes only", () => {
    const { html } = markdownToHtml(input, {
      features: { smartPunctuation: { quotes: true, dashes: false, ellipses: false } },
    });
    expect(html).toContain("\u201c");
    expect(html).toContain("--");
    expect(html).toContain("...");
  });

  test("dashes only", () => {
    const { html } = markdownToHtml(input, {
      features: { smartPunctuation: { quotes: false, dashes: true, ellipses: false } },
    });
    expect(html).toContain('"');
    expect(html).toContain("\u2013");
    expect(html).toContain("...");
  });

  test("ellipses only", () => {
    const { html } = markdownToHtml(input, {
      features: { smartPunctuation: { quotes: false, dashes: false, ellipses: true } },
    });
    expect(html).toContain('"');
    expect(html).toContain("--");
    expect(html).toContain("\u2026");
  });

  test("omitted fields default to true", () => {
    const { html } = markdownToHtml(input, {
      features: { smartPunctuation: { dashes: false } },
    });
    expect(html).toContain("\u201c");
    expect(html).toContain("--");
    expect(html).toContain("\u2026");
  });

  test("empty object enables all", () => {
    const { html: all } = markdownToHtml(input, {
      features: { smartPunctuation: true },
    });
    const { html: empty } = markdownToHtml(input, {
      features: { smartPunctuation: {} },
    });
    expect(empty).toBe(all);
  });

  test("granular options work with mdxToJs", () => {
    const { code: js } = mdxToJs(input, {
      features: { smartPunctuation: { dashes: false } },
    });
    expect(js).toContain("\u201c");
    expect(js).toContain("--");
    expect(js).toContain("\u2026");
  });

  test("curls quotes that surround an MDX expression", () => {
    // remark-smartypants curls text nodes independently; Sätteri also pairs quotes across expressions.
    const { code: js } = mdxToJs('exports: "{value}"\n', {
      features: { smartPunctuation: true },
    });
    expect(js).toContain("\u201c");
    expect(js).toContain("\u201d");
  });
});

describe("directive options", () => {
  const source = ":::note\nAt 10:30.\n:::\n\n::leaf\n\nA :abbr[HTML].\n";
  const all = ["containerDirective", "textDirective", "leafDirective", "textDirective"];

  function directiveTypes(directive: boolean | DirectiveOptions): string[] {
    const types: string[] = [];
    const visit = (node: MdastNode): void => {
      if (node.type.endsWith("Directive")) types.push(node.type);
      if ("children" in node) node.children.forEach(visit);
    };
    visit(markdownToMdast(source, { features: { directive } }));
    return types;
  }

  test.each([
    { directive: true, expected: all },
    { directive: {}, expected: all },
    { directive: { text: false }, expected: ["containerDirective", "leafDirective"] },
    { directive: { leaf: false, text: false }, expected: ["containerDirective"] },
    { directive: { container: false, text: false }, expected: ["leafDirective"] },
    { directive: { container: false, leaf: false }, expected: ["textDirective", "textDirective"] },
    { directive: false, expected: [] },
  ])("directive: $directive", ({ directive, expected }) => {
    expect(directiveTypes(directive)).toEqual(expected);
  });
});

describe("per-plugin position opt-in", () => {
  const SOURCE = "# Hello\n\nWorld";

  test("node.position is undefined when no plugin opts in", () => {
    let seen: unknown = "unset";
    markdownToHtml(SOURCE, {
      mdastPlugins: [
        defineMdastPlugin({
          name: "reader",
          heading(node) {
            seen = node.position;
          },
        }),
      ],
    });
    expect(seen).toBeUndefined();
  });

  test("node.position is populated when a plugin sets options.position", () => {
    let seen: { start: { line: number } } | undefined;
    markdownToHtml(SOURCE, {
      mdastPlugins: [
        defineMdastPlugin({
          name: "reader",
          options: { position: true },
          heading(node) {
            seen = node.position;
          },
        }),
      ],
    });
    expect(seen?.start.line).toBe(1);
  });

  test("one opted-in plugin enables positions for the whole pipeline", () => {
    let mdastRan = false;
    let mdastSeen: unknown;
    let hastSeen: { start: { line: number } } | undefined;
    markdownToHtml(SOURCE, {
      mdastPlugins: [
        defineMdastPlugin({
          name: "no-opt",
          heading(node) {
            mdastRan = true;
            mdastSeen = node.position;
          },
        }),
      ],
      hastPlugins: [
        defineHastPlugin({
          name: "opt-in",
          options: { position: true },
          element: {
            filter: ["h1"],
            visit(node) {
              hastSeen = node.position;
            },
          },
        }),
      ],
    });
    expect(mdastRan).toBe(true);
    expect(mdastSeen).toBeDefined();
    expect(hastSeen?.start.line).toBe(1);
  });

  test("mdast nodes spliced in from a raw string have no position", () => {
    const spliced: unknown[] = [];
    let headingSeen: { start: { line: number } } | undefined;
    markdownToHtml(SOURCE, {
      mdastPlugins: [
        defineMdastPlugin({
          name: "splice",
          paragraph() {
            return { raw: "**bold 😀 text**" };
          },
        }),
        defineMdastPlugin({
          name: "reader",
          options: { position: true },
          heading(node) {
            headingSeen = node.position;
          },
          paragraph(node) {
            spliced.push(node.position);
          },
          strong(node) {
            spliced.push(node.position);
          },
          text(node) {
            if (node.value === "bold 😀 text") spliced.push(node.position);
          },
        }),
      ],
    });
    expect(spliced).toHaveLength(3);
    expect(spliced.every((position) => position === undefined)).toBe(true);
    expect(headingSeen?.start.line).toBe(1);
  });

  test("hast elements converted from a raw splice have no position", () => {
    let strongSeen: unknown = "unset";
    let headingSeen: { start: { line: number } } | undefined;
    markdownToHtml(SOURCE, {
      mdastPlugins: [
        defineMdastPlugin({
          name: "splice",
          paragraph() {
            return { raw: "**bold 😀 text**" };
          },
        }),
      ],
      hastPlugins: [
        defineHastPlugin({
          name: "reader",
          options: { position: true },
          element: {
            filter: ["h1", "strong"],
            visit(node) {
              if (node.tagName === "strong") strongSeen = node.position;
              else headingSeen = node.position;
            },
          },
        }),
      ],
    });
    expect(strongSeen).toBeUndefined();
    expect(headingSeen?.start.line).toBe(1);
  });

  test("offsets after multibyte characters slice ctx.source and agree with line/column", () => {
    const doc = [
      "[baseline](https://example.com)",
      "",
      "❤️ [emoji](https://example.com)",
      "",
      "❤️你好αβγ [mixed](https://example.com)",
      "",
      "😀 [astral](https://example.com)",
    ].join("\n");
    let visits = 0;
    markdownToHtml(doc, {
      mdastPlugins: [
        defineMdastPlugin({
          name: "slice-check",
          options: { position: true },
          link(node, ctx) {
            visits++;
            const { start, end } = node.position!;
            const line = ctx.source.split("\n")[start.line - 1]!;
            const expected = line.slice(start.column - 1, end.column - 1);
            expect(ctx.source.slice(start.offset, end.offset)).toBe(expected);
            expect(expected.startsWith("[")).toBe(true);
            expect(expected.endsWith(")")).toBe(true);
          },
        }),
      ],
    });
    expect(visits).toBe(4);
  });
});

// These node types use value-only writes, so each needs coverage for its native property slot.
describe("value-only node swap fast path", () => {
  test("mdast inlineCode swap updates the rendered code", () => {
    const result = markdownToHtml("`abc`", {
      mdastPlugins: [
        defineMdastPlugin({
          name: "shout-code",
          inlineCode(node) {
            return { type: "inlineCode", value: node.value.toUpperCase() };
          },
        }),
      ],
    });
    if (result instanceof Promise) throw new Error("expected sync");
    expect(result.html).toContain("<code>ABC</code>");
  });

  test("mdast yaml swap is observed in post-mutation frontmatter", () => {
    const result = markdownToHtml("---\ntitle: Old\n---\n\n# H", {
      mdastPlugins: [
        defineMdastPlugin({
          name: "rewrite-yaml",
          yaml() {
            return { type: "yaml", value: "title: New" };
          },
        }),
      ],
    });
    if (result instanceof Promise) throw new Error("expected sync");
    expect(result.frontmatter).toEqual({ kind: "yaml", value: "title: New" });
  });

  test("hast text swap updates the rendered text", () => {
    const result = markdownToHtml("hello", {
      hastPlugins: [
        defineHastPlugin({
          name: "shout-text",
          text(node) {
            return { type: "text", value: node.value.toUpperCase() };
          },
        }),
      ],
    });
    if (result instanceof Promise) throw new Error("expected sync");
    expect(result.html).toContain("HELLO");
  });

  test("removing a definition node stops its references from resolving", () => {
    const src = "See [the docs][d].\n\n[d]: https://example.com/secret\n";
    const result = markdownToHtml(src, {
      mdastPlugins: [
        defineMdastPlugin({
          name: "remove-def",
          definition(node, ctx) {
            ctx.removeNode(node);
          },
        }),
      ],
    });
    if (result instanceof Promise) throw new Error("expected sync");
    expect(result.html).not.toContain("example.com/secret");
    expect(result.html).not.toContain("<a");
    expect(result.html).toContain("See the docs.");
  });

  test("replacing a footnoteDefinition renders the replacement body", () => {
    const src = "Read this[^n].\n\n[^n]: original body\n";
    const result = markdownToHtml(src, {
      mdastPlugins: [
        defineMdastPlugin({
          name: "redact-footnote",
          footnoteDefinition(node) {
            return {
              type: "footnoteDefinition",
              identifier: node.identifier,
              label: node.label,
              children: [{ type: "paragraph", children: [{ type: "text", value: "REDACTED" }] }],
            };
          },
        }),
      ],
    });
    if (result instanceof Promise) throw new Error("expected sync");
    expect(result.html).toContain("REDACTED");
    expect(result.html).not.toContain("original body");
  });
});

describe("MDX source positions without a position opt-in", () => {
  test("dev __source keeps lineNumber/columnNumber on the fast path", () => {
    const src = "# Title\n\n<Foo>bar</Foo>\n";
    const result = mdxToJs(src, { development: true });
    if (result instanceof Promise) throw new Error("expected sync");
    expect(result.code).toContain("lineNumber: 3");
    expect(result.code).toContain("columnNumber: 1");
  });

  test("dev __source survives a plugin pipeline with no position opt-in", () => {
    const src = "# Title\n\n<Foo>bar</Foo>\n";
    const result = mdxToJs(src, {
      development: true,
      hastPlugins: [defineHastPlugin({ name: "noop", element: { filter: [], visit() {} } })],
    });
    if (result instanceof Promise) throw new Error("expected sync");
    expect(result.code).toContain("lineNumber: 3");
    expect(result.code).toContain("columnNumber: 1");
  });

  test("dev __source reports no line for JSX built from a raw splice", () => {
    const src = "# Title\n\nsome `code` here\n";
    const result = mdxToJs(src, {
      development: true,
      mdastPlugins: [
        defineMdastPlugin({
          name: "splice",
          inlineCode() {
            return { raw: "**bold 😀 text**" };
          },
        }),
      ],
    });
    if (result instanceof Promise) throw new Error("expected sync");
    expect(result.code).toContain("_components.strong");
    const emitted = [...result.code.matchAll(/lineNumber: (\d+)/g)].map((m) => Number(m[1]));
    expect(emitted.length).toBeGreaterThan(0);
    expect(Math.max(...emitted)).toBeLessThanOrEqual(src.trimEnd().split("\n").length);
  });

  test("MDX parse errors report line:col (not a byte offset) on the fast path", () => {
    const src = "# Title\n\nSome text.\n\n{invalid ++ ++ syntax}\n";
    let message = "";
    try {
      mdxToJs(src);
    } catch (err) {
      message = (err as Error).message;
    }
    expect(message).toMatch(/^5:\d+:/);
    expect(message).not.toMatch(/byte \d+/);
  });
});

describe("nodes kept from another compile", () => {
  function keepFirstParagraph(source: string): MdastNode {
    let kept: MdastNode | undefined;
    const capture = defineMdastPlugin({
      name: "capture-paragraph",
      paragraph(node) {
        kept ??= node;
      },
    });
    markdownToHtml(source, { mdastPlugins: [capture] });
    if (kept === undefined) throw new Error("no paragraph was visited");
    return kept;
  }

  test("removeNode on a node kept from an identically shaped document is rejected", () => {
    const kept = keepFirstParagraph("Document A paragraph.");
    const edit = defineMdastPlugin({
      name: "remove-kept",
      paragraph(_node, ctx) {
        ctx.removeNode(kept);
      },
    });

    expect(() => markdownToHtml("Document B paragraph.", { mdastPlugins: [edit] })).toThrow(
      /is not in the tree being edited/,
    );
  });

  test("replaceNode on a node kept from a differently shaped document is rejected", () => {
    const kept = keepFirstParagraph("Alpha.\n\nBravo.\n\n- one\n- two\n\nCharlie.");
    const edit = defineMdastPlugin({
      name: "replace-kept",
      heading(_node, ctx) {
        ctx.replaceNode(kept, {
          type: "paragraph",
          children: [{ type: "text", value: "injected" }],
        });
      },
    });

    expect(() =>
      markdownToHtml("# Title\n\n> Quoted line.\n\nTail paragraph.", { mdastPlugins: [edit] }),
    ).toThrow(/is not in the tree being edited/);
  });

  test("setProperty on a node kept from a previous compile is rejected", () => {
    const kept = keepFirstParagraph("Document A paragraph.");
    const edit = defineMdastPlugin({
      name: "set-property-on-kept",
      paragraph(_node, ctx) {
        ctx.setProperty(kept, "data", { hName: "section" });
      },
    });

    expect(() => markdownToHtml("Document B paragraph.", { mdastPlugins: [edit] })).toThrow(
      /is not in the tree being edited/,
    );
  });

  test("a hast element kept from a previous compile is rejected", () => {
    let kept: HastNode | undefined;
    const capture = defineHastPlugin({
      name: "capture-element",
      element: {
        filter: ["p"],
        visit(node) {
          kept ??= node;
        },
      },
    });
    markdownToHtml("Document A paragraph.", { hastPlugins: [capture] });
    if (kept === undefined) throw new Error("no element was visited");
    const foreign = kept;

    const edit = defineHastPlugin({
      name: "remove-kept-element",
      element: {
        filter: ["p"],
        visit(_node, ctx) {
          ctx.removeNode(foreign);
        },
      },
    });

    expect(() => markdownToHtml("Document B paragraph.", { hastPlugins: [edit] })).toThrow(
      /is not in the tree being edited/,
    );
  });

  test("an mdast node handed to a hast plugin is rejected", () => {
    let captured: MdastNode | undefined;
    const capture = defineMdastPlugin({
      name: "capture-for-hast",
      paragraph(node) {
        captured ??= node;
      },
    });
    const edit = defineHastPlugin({
      name: "remove-mdast-node",
      element: {
        filter: ["p"],
        visit(_node, ctx) {
          // @ts-expect-error an mdast node is not a hast node; the runtime guard is what is tested
          const foreign: HastNode = captured;
          ctx.removeNode(foreign);
        },
      },
    });

    expect(() =>
      markdownToHtml("A paragraph.", { mdastPlugins: [capture], hastPlugins: [edit] }),
    ).toThrow(/is not in the tree being edited/);
  });

  test("a kept node that is only read still reads as the tree looked in its pass", () => {
    let kept: MdastNode | undefined;
    const capture = defineMdastPlugin({
      name: "capture-and-read",
      paragraph(node) {
        kept ??= node;
        const first = node.children[0];
        if (first?.type === "text") void first.value;
      },
    });
    markdownToHtml("Kept paragraph text.", { mdastPlugins: [capture] });
    markdownToHtml("A later, unrelated compile.", {
      mdastPlugins: [defineMdastPlugin({ name: "noop", paragraph() {} })],
    });

    if (kept?.type !== "paragraph") throw new Error("expected a paragraph");
    const first = kept.children[0];
    expect(first?.type).toBe("text");
    expect(first?.type === "text" ? first.value : "").toBe("Kept paragraph text.");
  });
});

describe("plugins on the tree functions", () => {
  const noopMdast = defineMdastPlugin({ name: "noop-mdast", before() {} });
  const noopHast = defineHastPlugin({ name: "noop-hast", before() {} });
  const source = "# Title\n\nsome *text*\n";

  test("markdownToMdast runs mdast plugins", () => {
    let seen = 0;
    const counter = defineMdastPlugin({
      name: "counter",
      heading() {
        seen++;
      },
    });
    const tree = markdownToMdast(source, { mdastPlugins: [counter] });
    expect(seen).toBe(1);
    expect(tree.type).toBe("root");
  });

  test("markdownToHast runs hast plugins", () => {
    const setId = defineHastPlugin({
      name: "set-id",
      element: { filter: ["h1"], visit: (node, ctx) => ctx.setProperty(node, "id", "intro") },
    });
    const tree = markdownToHast(source, { hastPlugins: [setId] });
    if (tree.type !== "root") throw new Error("expected a root");
    const first = tree.children[0];
    expect(first?.type === "element" ? first.properties.id : undefined).toBe("intro");
  });

  test("markdownToHast runs mdast plugins before hast plugins", () => {
    const order: string[] = [];
    const tree = markdownToHast(source, {
      mdastPlugins: [
        defineMdastPlugin({
          name: "m",
          heading() {
            order.push("mdast");
          },
        }),
      ],
      hastPlugins: [
        defineHastPlugin({
          name: "h",
          element: {
            filter: [],
            visit: () => {
              order.push("hast");
            },
          },
        }),
      ],
    });
    expect(order[0]).toBe("mdast");
    expect(order).toContain("hast");
    expect(tree.type).toBe("root");
  });

  test("an async plugin makes the tree functions return a promise", async () => {
    const data: Record<string, unknown> = {};
    const slow = defineMdastPlugin({
      name: "slow",
      async heading(_node, ctx) {
        await Promise.resolve();
        ctx.data.ran = true;
      },
    });
    const pending = markdownToMdast(source, { mdastPlugins: [slow], data });
    expect(pending).toBeInstanceOf(Promise);
    expect((await pending).type).toBe("root");
    expect(data.ran).toBe(true);
  });

  test("the plugin-free fast path matches the plugin path", () => {
    const options = { features: { gfm: true, math: true } } satisfies Parameters<
      typeof markdownToMdast
    >[1];
    expect(markdownToMdast(source, options)).toEqual(
      markdownToMdast(source, { ...options, mdastPlugins: [noopMdast] }),
    );
    expect(markdownToHast(source, options)).toEqual(
      markdownToHast(source, { ...options, mdastPlugins: [noopMdast] }),
    );
    expect(markdownToHast(source, options)).toEqual(
      markdownToHast(source, { ...options, hastPlugins: [noopHast] }),
    );
  });

  test("the mdx tree functions take plugins too", () => {
    let seen = 0;
    const counter = defineMdastPlugin({
      name: "mdx-counter",
      heading() {
        seen++;
      },
    });
    expect(mdxToMdast("# x\n", { mdastPlugins: [counter] }).type).toBe("root");
    expect(mdxToHast("# x\n", { mdastPlugins: [counter] }).type).toBe("root");
    expect(seen).toBe(2);
    expect(mdxToMdast("# x\n")).toEqual(mdxToMdast("# x\n", { mdastPlugins: [noopMdast] }));
    expect(mdxToHast("# x\n")).toEqual(mdxToHast("# x\n", { mdastPlugins: [noopMdast] }));
  });

  test("position: false is honoured on the plugin path", () => {
    const tree = markdownToMdast(source, { position: false, mdastPlugins: [noopMdast] });
    expect(tree.position).toBeUndefined();
  });
});
