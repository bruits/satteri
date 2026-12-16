import { describe, test, expect } from "vitest";
import { unified } from "unified";
import remarkParse from "remark-parse";
import remarkRehype from "remark-rehype";
import rehypeRaw from "rehype-raw";
import rehypeStringify from "rehype-stringify";
import { h } from "hastscript";
import type { Element, Root } from "hast";
import { defineHastPlugin, markdownToHast, markdownToHtml } from "../src/index.js";
import type { HastVisitorContext } from "../src/index.js";
import type { HastNode } from "../src/hast/hast-materializer.js";

const referenceProcessor = unified()
  .use(remarkParse)
  .use(remarkRehype, { allowDangerousHtml: true })
  .use(rehypeRaw)
  .use(rehypeStringify);

const referenceTree = (md: string): HastNode =>
  referenceProcessor.runSync(referenceProcessor.parse(md)) as unknown as HastNode;

const stringify = (tree: HastNode): string =>
  unified()
    .use(rehypeStringify)
    .stringify(tree as never);

function clean(node: HastNode): unknown {
  const out: Record<string, unknown> = { type: node.type };
  if (node.type === "element") {
    out.tagName = node.tagName;
    out.properties = { ...node.properties };
  }
  if ((node.type === "text" || node.type === "comment" || node.type === "raw") && "value" in node) {
    out.value = node.value;
  }
  if ("children" in node && node.children) {
    out.children = (node.children as HastNode[]).map(clean);
  }
  // Only a template's content is ever rendered, so an inert one left on a renamed element is ignored.
  if (node.type === "element" && node.tagName === "template" && node.content) {
    out.content = clean(node.content);
  }
  return out;
}

const cases: Array<{ name: string; md: string }> = [
  { name: "block element wrapping markdown", md: `<div class="note">\n\ntext **bold**\n\n</div>` },
  { name: "inline html", md: `A <span id="s">x</span> and text` },
  {
    name: "normalized attributes",
    md: `<img src="a.png" width="10" disabled class="a b">`,
  },
  { name: "data + aria attributes", md: `<div data-foo-bar="1" aria-label="x"></div>` },
  { name: "comment", md: `<div><!--note--></div>` },
  { name: "tag split across raw blocks", md: `<div class="wrap">\n\n# Heading\n\n</div>` },
  { name: "misnested tags (adoption agency)", md: `<b>1<p>2</b>3</p>` },
  { name: "table with implied tbody", md: `<table><tr><td>y</td></tr></table>` },
  { name: "void + boolean attrs", md: `<input type="checkbox" checked>` },
  { name: "heading then raw", md: `# Hi\n\n<p class="x">para</p>` },
  { name: "boolean with false value", md: `<input disabled="false">` },
  { name: "boolean with zero value", md: `<input checked="0">` },
  { name: "boolean repeating its name", md: `<option selected="selected">x</option>` },
  { name: "boolean repeating its name uppercase", md: `<input disabled="DISABLED">` },
  { name: "overloaded boolean repeating its name", md: `<a download="download">x</a>` },
  { name: "overloaded boolean with empty value", md: `<a download="">e</a>` },
  { name: "overloaded boolean with a filename", md: `<a download="f.txt">x</a>` },
  { name: "hidden repeating its name", md: `<div hidden="hidden">y</div>` },
  { name: "itemscope", md: `<div itemscope>x</div>` },
  {
    name: "boolean-ish values stay strings",
    md: `<div contenteditable="true" draggable="false" spellcheck aria-hidden="true">x</div>`,
  },
  { name: "number simple", md: `<img width="3">` },
  { name: "number float", md: `<img width="3.5">` },
  { name: "number exponent", md: `<img width="1e3">` },
  { name: "number leading dot", md: `<img width=".5">` },
  { name: "number signed", md: `<img width="+5"><img height="-0">` },
  { name: "number surrounding whitespace", md: `<img width=" 3 ">` },
  { name: "number hex", md: `<img width="0x10">` },
  { name: "number binary", md: `<img width="0b101">` },
  { name: "number octal", md: `<img width="0o17">` },
  { name: "number Infinity", md: `<img width="Infinity"><img height="-Infinity">` },
  { name: "number rejects Rust-only spellings", md: `<img width="inf"><img height="NaN">` },
  { name: "number rejects units and separators", md: `<img width="12px"><img height="1_000">` },
  { name: "number empty stays string", md: `<img width="">` },
  { name: "negative tabindex", md: `<div tabindex="-1">x</div>` },
  { name: "aria number", md: `<div aria-valuenow="5">x</div>` },
  { name: "space-separated with mixed whitespace", md: `<div class="a\tb\nc  d ">x</div>` },
  { name: "space-separated empty", md: `<div class="">x</div>` },
  { name: "comma-separated with spaces", md: `<input accept=".png, .jpg">` },
  { name: "comma-separated trailing comma", md: `<input accept=".png,">` },
  { name: "comma-separated interior empty item", md: `<input accept=".png,,.jpg">` },
  { name: "coords items become numbers", md: `<area coords="1,2, 3">` },
  { name: "data attribute with digit segment", md: `<div data-x-1="y">z</div>` },
  { name: "data attribute multi segment", md: `<div data-a-b-c="1">x</div>` },
  { name: "bare data attribute", md: `<div data-foo>x</div>` },
  { name: "unknown attributes pass through", md: `<div foo="bar" my-attr="1">x</div>` },
  {
    name: "svg attributes keep casing",
    md: `<svg viewBox="0 0 10 10"><path fill-rule="evenodd" stroke-width="2"/></svg>`,
  },
  { name: "svg dasharray", md: `<svg><path stroke-dasharray="1, 2 3"/></svg>` },
  {
    name: "svg foreignObject",
    md: `<svg><foreignObject><div class="a">x</div></foreignObject></svg>`,
  },
  {
    name: "svg xlink sprite",
    md: `<svg xmlns:xlink="http://www.w3.org/1999/xlink"><use xlink:href="#icon" xml:lang="en" foo:bar="x"/></svg>`,
  },
  { name: "bare td", md: `<td headers=" h1  h2 ">x</td>` },
  { name: "bare tr", md: `<tr><td>a</td><td>b</td></tr>` },
  { name: "bare thead", md: `<thead><tr><th>h</th></tr></thead>` },
  { name: "bare caption", md: `<caption>c</caption>` },
  { name: "bare colgroup", md: `<colgroup><col span="2"></colgroup>` },
  { name: "bare options", md: `<option>a</option><option>b</option>` },
  { name: "bare li", md: `<li>a</li>` },
  { name: "bare dt dd", md: `<dt>t</dt><dd>d</dd>` },
  {
    name: "stray content foster-parented out of table",
    md: `<table><b>x</b><tr><td>y</td></tr></table>`,
  },
  { name: "unclosed paragraphs", md: `<p>a<p>b` },
  { name: "select with option", md: `<select><option>a</option></select>` },
  { name: "image alias becomes img", md: `<image src="a.png">` },
  { name: "meta then content", md: `<meta charset="utf-8"><p>x</p>` },
  { name: "body tag content", md: `<body class="b"><p>x</p></body>` },
  { name: "html tag content", md: `<html lang="en"><p>x</p></html>` },
  { name: "frameset", md: `<frameset><frame></frameset>` },
  { name: "nested forms", md: `<form><form><input></form></form>` },
  { name: "inline svg in paragraph", md: `<p><svg><circle r="1"/></svg>after</p>` },
  { name: "mathml", md: `<math><mi>x</mi></math>` },
  { name: "raw block interrupts paragraph", md: `before <div>inside</div> after` },
  { name: "formatting crosses paragraphs", md: `before <b>bold\n\nnext</b>` },
  { name: "coalesced raw and Markdown text", md: `before <span>raw &amp; text</span> after` },
  { name: "Unicode surrounding raw HTML", md: `# 👋 héllo\n\n<div>raw</div>\n\nA [café](x) here.` },
  { name: "escaped Markdown text", md: `# a & b < c\n\n<div>raw</div>\n\nx & y` },
  { name: "multiple raw elements", md: `<div>a</div><div>b</div>` },
  { name: "ignored suffix after void raw element", md: `<input checked></div>` },
  { name: "ignored raw wrapper", md: `<body><div>a</div></body>` },
  {
    name: "raw element swallowing Markdown",
    md: `<script>\n\n# swallowed\n\n</script>\n\n# survivor`,
  },
  { name: "template", md: `<template><p>Hi</p></template>` },
  { name: "empty template", md: `<template></template>` },
  { name: "template around markdown", md: `<template>\n\n**bold** text\n\n</template>\n\nafter` },
  { name: "inline template", md: `a <template>b *c*</template> d` },
  { name: "nested templates", md: `<template><template><b>x</b></template>y</template>` },
  {
    name: "template with text and comments",
    md: `<template>text <!-- c --> more<p>x</p></template>`,
  },
];

describe("rawHtml conformance vs rehype-raw", () => {
  for (const { name, md } of cases) {
    test(`serialized HTML matches: ${name}`, () => {
      const ours = markdownToHast(md, { features: { rawHtml: true } });
      expect(stringify(ours)).toBe(stringify(referenceTree(md)));
    });

    test(`hast tree matches: ${name}`, () => {
      const ours = markdownToHast(md, { features: { rawHtml: true } });
      expect(clean(ours)).toEqual(clean(referenceTree(md)));
    });
  }
});

/** Flatten to `path → span`, so two trees compare node position by node position. */
function spans(node: HastNode, path = "", out: Array<[string, string | null]> = []) {
  const p = node.position;
  out.push([path, p ? `${p.start.offset}..${p.end ? p.end.offset : "?"}` : null]);
  if ("children" in node && node.children) {
    (node.children as HastNode[]).forEach((child, i) => spans(child, `${path}/${i}`, out));
  }
  return out;
}

// The root is excluded: rehype-raw collapses it to a zero-width span at 1:1.
describe("rawHtml position conformance vs rehype-raw", () => {
  for (const { name, md } of cases) {
    test(`every position kept matches the reference: ${name}`, () => {
      const reference = new Map(spans(referenceTree(md)));
      for (const [path, span] of spans(markdownToHast(md, { features: { rawHtml: true } }))) {
        if (path === "" || span === null) continue;
        expect([path, span]).toEqual([path, reference.get(path)]);
      }
    });
  }

  test("nodes that came from Markdown keep their positions", () => {
    const md = "# Hi\n\n<div>raw</div>\n\nA [link](x) here.\n";
    const reference = new Map(spans(referenceTree(md)));
    const kept = spans(markdownToHast(md, { features: { rawHtml: true } })).filter(
      ([path, span]) => path !== "" && span !== null,
    );
    expect(kept.length).toBeGreaterThan(4);
    for (const [path, span] of kept) expect([path, span]).toEqual([path, reference.get(path)]);
  });

  test("a raw block that is one element gets that element's span", () => {
    const md = "text\n\n<div><em>x</em></div>\n";
    const reference = new Map(spans(referenceTree(md)));
    const ours = new Map(spans(markdownToHast(md, { features: { rawHtml: true } })));
    expect(ours.get("/2")).toBe(reference.get("/2"));
    expect(ours.get("/2")).toBe("6..27");
  });

  // Spans within a raw block need per-token offsets, which html5ever does not expose.
  test("nodes nested inside raw HTML carry no position", () => {
    const tree = markdownToHast("text\n\n<div><em>x</em></div>\n", {
      features: { rawHtml: true },
    });
    const inner = spans(tree).filter(([path]) => path.startsWith("/2/"));
    expect(inner.length).toBeGreaterThan(0);
    for (const [, span] of inner) expect(span).toBeNull();
  });
});

const findTemplate = (node: Root | Element): Element | undefined => {
  for (const child of node.children) {
    if (child.type !== "element") continue;
    if (child.tagName === "template") return child;
    const found = findTemplate(child);
    if (found) return found;
  }
  return undefined;
};

const italic = (): Element => h("i", "x");

type TemplateEdit = (template: Readonly<Element>, ctx: HastVisitorContext) => void;

const templateEdits: Array<{
  name: string;
  ours: TemplateEdit;
  reference: (template: Element) => void;
}> = [
  {
    name: "setting a template's children keeps its content",
    ours: (template, ctx) => ctx.setField(template, "children", [italic()]),
    reference: (template) => {
      template.children = [italic()];
    },
  },
  {
    name: "setting a template's children keeps edits to its content",
    ours: (template, ctx) => {
      if (template.content) ctx.appendChild(template.content, italic());
      ctx.setField(template, "children", [italic()]);
    },
    reference: (template) => {
      template.content?.children.push(italic());
      template.children = [italic()];
    },
  },
  {
    name: "appending to a template adds a child, not content",
    ours: (template, ctx) => ctx.appendChild(template, italic()),
    reference: (template) => {
      template.children.push(italic());
    },
  },
  {
    name: "prepending to a template adds a child, not content",
    ours: (template, ctx) => ctx.prependChild(template, italic()),
    reference: (template) => {
      template.children.unshift(italic());
    },
  },
  {
    name: "inserting into a template's content",
    ours: (template, ctx) => {
      if (template.content) ctx.insertChildAt(template.content, 0, italic());
    },
    reference: (template) => {
      template.content?.children.unshift(italic());
    },
  },
  {
    name: "replacing a template's content",
    ours: (template, ctx) =>
      ctx.setField(template, "content", { type: "root", children: [italic()] }),
    reference: (template) => {
      template.content = { type: "root", children: [italic()] };
    },
  },
  {
    name: "appending to a template, then replacing its content",
    ours: (template, ctx) => {
      ctx.appendChild(template, italic());
      ctx.setField(template, "content", { type: "root", children: [italic()] });
    },
    reference: (template) => {
      template.children.push(italic());
      template.content = { type: "root", children: [italic()] };
    },
  },
  {
    name: "setting a template's properties, then replacing its content",
    ours: (template, ctx) => {
      ctx.setField(template, "properties", { id: "t" });
      ctx.setField(template, "content", { type: "root", children: [italic()] });
    },
    reference: (template) => {
      template.properties = { id: "t" };
      template.content = { type: "root", children: [italic()] };
    },
  },
  {
    name: "replacing a template's content with its old nodes and a new one",
    ours: (template, ctx) => {
      const old = template.content?.children ?? [];
      ctx.setField(template, "content", { type: "root", children: [...old, italic()] });
    },
    reference: (template) => {
      const old = template.content?.children ?? [];
      template.content = { type: "root", children: [...old, italic()] };
    },
  },
  {
    name: "removing a template's content",
    ours: (template, ctx) => {
      if (template.content) ctx.removeNode(template.content);
    },
    reference: (template) => {
      delete template.content;
    },
  },
  {
    name: "removing a node from a template's content",
    ours: (template, ctx) => {
      const first = template.content?.children[0];
      if (first) ctx.removeNode(first);
    },
    reference: (template) => {
      template.content?.children.shift();
    },
  },
  {
    name: "setting a template's properties keeps its content",
    ours: (template, ctx) => ctx.setField(template, "properties", { id: "t" }),
    reference: (template) => {
      template.properties = { id: "t" };
    },
  },
  {
    name: "replacing a template with a spread copy keeps its content",
    ours: (template, ctx) => ctx.replaceNode(template, { ...template, properties: { id: "t" } }),
    reference: (template) => {
      template.properties = { id: "t" };
    },
  },
  {
    name: "renaming a template stops rendering its content",
    ours: (template, ctx) => ctx.setField(template, "tagName", "section"),
    reference: (template) => {
      template.tagName = "section";
    },
  },
];

const reaches = [
  {
    name: "matched",
    plugin: (edit: TemplateEdit) =>
      defineHastPlugin({ name: "edit", element: { filter: ["template"], visit: edit } }),
  },
  {
    name: "through its parent",
    plugin: (edit: TemplateEdit) =>
      defineHastPlugin({
        name: "edit",
        element: {
          filter: ["div"],
          visit: (div, ctx) => {
            const template = div.children[0];
            if (template?.type === "element") edit(template, ctx);
          },
        },
      }),
  },
];

describe("template edits in HAST plugins vs rehype", () => {
  const md = "<div><template><p>Hi</p></template></div>";
  for (const { name, ours, reference: edit } of templateEdits) {
    for (const reach of reaches) {
      test(`${name} (template ${reach.name})`, () => {
        const options = { features: { rawHtml: true }, hastPlugins: [reach.plugin(ours)] };
        const expected = referenceTree(md) as Root;
        const template = findTemplate(expected);
        expect(template).toBeDefined();
        if (template) edit(template);
        expect(markdownToHtml(md, options).html.trim()).toBe(stringify(expected));
        expect(clean(markdownToHast(md, options))).toEqual(clean(expected));
      });
    }
  }
});
