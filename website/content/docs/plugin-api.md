---
title: "Plugin API"
description: "Visitor shapes, supported node types, and the mutation context passed to every plugin."
section: "reference"
order: 10
---

See [Plugins](/docs/plugins/) for a walkthrough.

## Plugin definition

Wrap a plugin with `defineMdastPlugin` or `defineHastPlugin` for type inference on its visitors. Both return the plugin unchanged.

A plugin is an object with a `name` and one visitor per node type you want to handle:

```js
const plugin = defineMdastPlugin({
  name: "my-plugin",
  heading(node, ctx) {
    /* ... */
  },
  link(node, ctx) {
    /* ... */
  },
});
```

### Passing plugins

`mdastPlugins` and `hastPlugins` take a list of entries. An entry is a definition, a factory returning one, a bundle of entries, or a skip value:

```ts
type MdastPluginEntry = MdastPluginDefinition | ((ctx: PluginFactoryContext) => MdastPluginEntry) | readonly MdastPluginEntry[] | null | undefined | false;
type MdastPluginList = readonly MdastPluginEntry[];
```

`HastPluginEntry` and `HastPluginList` are the HAST-side equivalents. The shapes compose: a factory may return a bundle, a bundle may contain factories, and a skip value is accepted wherever an entry is.

**A definition** is used as-is for every document. Reach for one whenever the plugin keeps no state between compiles.

**A factory** is a function called once per compile, so anything it closes over resets for each document. It may return a bundle as well as a single plugin, which is how a preset gives its plugins state that they share with each other but that still resets per document:

```js
const headingAnchors = () => {
  const slugs = new Set(); // one set per compile, shared by both plugins below
  return [collectSlugs(slugs), linkSlugs(slugs)];
};

markdownToHtml(source, { mdastPlugins: [headingAnchors] });
```

**A bundle** is an array of entries, nested as deeply as you like, so a package can export a group of plugins that is passed without spreading:

```js
import { typography } from "some-package"; // an array of plugins

markdownToHtml(source, { mdastPlugins: [typography, myPlugin] });
```

The bundle's plugins run in their own order, at the bundle's position, so the list above is equivalent to spreading `typography` in place.

**A skip value** (`null`, `undefined` or `false`) leaves that entry out, so a condition can go straight in the list:

```js
markdownToHtml(source, { mdastPlugins: [isDev && debugPlugin, myPlugin] });
```

Only those three are skipped. Any other value that is not a plugin, a factory or a list is rejected with an error naming the option, so a condition that yields `0` or `""` is caught rather than silently dropped.

A factory can return a skip value too, which is how one plugin runs on some documents and not others. Every factory is handed a context describing the document about to be compiled:

```ts
interface PluginFactoryContext {
  readonly fileURL: URL | undefined;
  readonly sourceFormat: "markdown" | "mdx";
  readonly source: string;
  readonly data: Data;
  readonly features: Features;
}
```

```js
const onlyChangelogs = (ctx) => (ctx.fileURL?.pathname.endsWith("/CHANGELOG.md") ? rewriteVersions : null);

markdownToHtml(source, { mdastPlugins: [onlyChangelogs, myPlugin] });
```

Only what is known before parsing is available: there is no tree and no frontmatter yet. `source` is the unparsed document, meant for cheap checks such as "does this contain a code fence at all", not for parsing Markdown by hand. `data` is the same bag the visitors later read and write through `ctx.data`, so a factory can seed it for the plugins that run after it. `features` is the `features` option as given (or `{}`, the defaults), so a plugin that compiles a fragment of its own can parse it with the same syntax as the document: `markdownToMdast(fragment, { features: ctx.features })`.

Skipping here rather than returning early inside a visitor is what makes it worth doing: a plugin that is never added registers no visitors, and the pipeline picks its parsing and rendering strategy from the plugins that remain. A document that skips every plugin is compiled by the same fast path as one that was passed no plugins, and position tracking is skipped unless a plugin that actually runs asks for it. A factory returning a skip value drops the whole bundle it would otherwise have returned, so a preset can enable or disable itself as a unit. Factories still run once per compile even when they skip, so keep them cheap.

### Source positions

Visitors read `node.position` (the `{ start, end }` source range) only when the plugin opts in with `options: { position: true }`. Tracking positions adds a measurable parsing cost (~15% of parse), so it is off by default. `node.position` is `undefined` unless some plugin in the pipeline requests it.

```js
const plugin = defineMdastPlugin({
  name: "needs-source-range",
  options: { position: true },
  heading(node) {
    console.log(node.position); // { start, end } instead of undefined
  },
});
```

A single opted-in plugin enables positions for the whole pipeline, so a later plugin sees them too.

## MDAST visitors

An MDAST plugin maps node types to visitor functions. Each visitor receives the node (as `Readonly`) and a `ctx` object.

```ts
type MdastVisitorFn<N> = (node: Readonly<N>, ctx: MdastVisitorContext) => MdastVisitorResult | Promise<MdastVisitorResult>;

type MdastVisitorResult =
  | MdastNode // replace with this node
  | { raw: string; mdxExpressions?: boolean } // splice in a string, re-parsed as Markdown
  | { rawHtml: string } // deprecated — see below
  | undefined
  | null
  | void; // keep node, apply ctx mutations
```

To inject HTML, return `{ raw: "<span>…</span>", mdxExpressions: false }` rather than an mdast `html` node (`{ type: "html", value }`) — the latter renders under `markdownToHtml` but throws under `mdxToJs`. Under `markdownToJs` neither form survives: HTML has no JSX representation there, so it is dropped along with any HTML the document itself contains. Enable [`features: { rawHtml: true }`](/docs/entry-points/#reparsing-raw-html-rawhtml) to have injected HTML parsed into real elements. See [Return value semantics](#return-value-semantics).

`MdastVisitorFn` is exported from `satteri`, so a visitor shared by several node types can be typed once for all of them:

```ts
import type { Blockquote, ListItem, Paragraph } from "mdast";
import { defineMdastPlugin, type MdastVisitorFn } from "satteri";

const visitParent: MdastVisitorFn<Paragraph | Blockquote | ListItem> = (node, ctx) => {
  /* ... */
};

const plugin = defineMdastPlugin({
  name: "my-plugin",
  paragraph: visitParent,
  blockquote: visitParent,
  listItem: visitParent,
});
```

### Supported visitor keys

Keys without a feature note are always available. Feature-gated keys only fire when the corresponding flag is enabled in `features`.

| Key                  | Feature          |
| -------------------- | ---------------- |
| `paragraph`          | —                |
| `heading`            | —                |
| `thematicBreak`      | —                |
| `blockquote`         | —                |
| `list`               | —                |
| `listItem`           | —                |
| `html`               | —                |
| `code`               | —                |
| `definition`         | —                |
| `text`               | —                |
| `emphasis`           | —                |
| `strong`             | —                |
| `inlineCode`         | —                |
| `break`              | —                |
| `link`               | —                |
| `image`              | —                |
| `linkReference`      | —                |
| `imageReference`     | —                |
| `custom`             | —                |
| `table`              | `gfm`            |
| `tableRow`           | `gfm`            |
| `tableCell`          | `gfm`            |
| `delete`             | `gfm`            |
| `footnoteDefinition` | `gfm`            |
| `footnoteReference`  | `gfm`            |
| `math`               | `math`           |
| `inlineMath`         | `math`           |
| `yaml`               | `frontmatter`    |
| `toml`               | `frontmatter`    |
| `containerDirective` | `directive`      |
| `leafDirective`      | `directive`      |
| `textDirective`      | `directive`      |
| `superscript`        | `superscript`    |
| `subscript`          | `subscript`      |
| `descriptionList`    | `definitionList` |
| `descriptionTerm`    | `definitionList` |
| `descriptionDetails` | `definitionList` |
| `mdxJsxFlowElement`  | MDX entry        |
| `mdxJsxTextElement`  | MDX entry        |
| `mdxFlowExpression`  | MDX entry        |
| `mdxTextExpression`  | MDX entry        |
| `mdxjsEsm`           | MDX entry        |

MDX visitor keys only fire when the document is compiled via the MDX entry point (`mdxToJs` or `.mdx` imports), not from `markdownToHtml` or `markdownToJs` — those parse MDX syntax as ordinary Markdown text, so the nodes never exist.

### Custom nodes

Plugins aren't limited to the built-in node types. Return a node whose `type` is any string not in the table above and it becomes a **custom node**: it round-trips through the pipeline, later plugins still visit its content, and it renders to HTML as a real element. A container directive is the alternative, but it renders nothing at all unless a plugin gives it an `hName`, which takes its whole subtree with it.

A custom node renders as either shape:

- a **parent** (with `children`) becomes an element through `data.hName` (defaulting to `<div>`), with `data.hProperties` merged onto it and its children rendered;
- a **leaf** (with a non-empty `value`, and no `children` or `data.h*`) becomes an HTML text node.

```js
// A sectionizing wrapper: swap a block for a <section> holding its children.
paragraph(node, ctx) {
  ctx.replaceNode(node, {
    type: "section",
    data: { hName: "section", hProperties: { className: ["note"] } },
    children: node.children,
  });
}
```

A node carrying both `children` and a `value` renders as a parent; the `value` is ignored. Only `children`, `value`, `data` and `position` survive the round trip, so per-node metadata belongs in `data`:

```js
ctx.replaceNode(node, {
  type: "section",
  data: { hName: "section", depth: 2 }, // `depth` on the node itself would be dropped
  children: node.children,
});
```

The `custom` visitor key fires for every user-defined node, whatever its `type`; discriminate on `node.type` inside the visitor.

```js
const inspect = defineMdastPlugin({
  name: "inspect",
  custom(node) {
    if (node.type === "section") {
      /* ... */
    }
  },
});
```

There is no per-type visitor key: a `section(node) {}` key is not a subscription and never fires. And because any string is a valid custom `type`, a misspelled built-in (`paragrph`) is a custom node rather than an error — it renders as a `<div>` instead of failing.

## HAST visitors

HAST plugins come in two shapes depending on the node type.

### Filtered visitors

`element` and MDX JSX nodes carry a tag/component name, so their visitors take an explicit filter and only run for matching nodes.

```ts
type HastFilteredVisitor<N> = {
  filter: string[];
  visit(node: Readonly<N>, ctx: HastVisitorContext): HastNode | void | Promise<HastNode | void>;
};
```

`filter` is required. The filter is matched against `element.tagName` for `element` and against `name` for MDX JSX nodes (case-sensitive). An empty filter (`filter: []`) matches every node of that type — handy for sweeping passes, but it can get expensive on large documents, so name tags when you can.

To register multiple filtered visitors for the same node type, pass an array:

```ts
const plugin = defineHastPlugin({
  name: "headings-and-links",
  element: [
    {
      filter: ["h1", "h2", "h3"],
      visit(node, ctx) {
        /* headings */
      },
    },
    {
      filter: ["a"],
      visit(node, ctx) {
        /* links */
      },
    },
  ],
});
```

| Key                 | Filtered on  |
| ------------------- | ------------ |
| `element`           | `tagName`    |
| `mdxJsxFlowElement` | `name` (JSX) |
| `mdxJsxTextElement` | `name` (JSX) |

### Bare visitors

Leaf and value nodes don't carry a name, so they take a plain function that fires for every node of that type.

```ts
type HastVisitorFn<N> = (node: Readonly<N>, ctx: HastVisitorContext) => HastNode | void | Promise<HastNode | void>;
```

Like `MdastVisitorFn`, `HastVisitorFn` is exported from `satteri` for typing a visitor shared by several of these keys.

| Key                 | Notes                           |
| ------------------- | ------------------------------- |
| `text`              | —                               |
| `comment`           | —                               |
| `raw`               | Pass-through HTML chunks        |
| `doctype`           | —                               |
| `mdxFlowExpression` | Has `.parseExpression()` helper |
| `mdxTextExpression` | Has `.parseExpression()` helper |
| `mdxjsEsm`          | Has `.parseExpression()` helper |

### MDX expression helper

MDX expression and ESM nodes get a `parseExpression()` method attached that returns the value parsed as an ESTree `Program`, or `null` if the value is missing.

```js
mdxFlowExpression(node) {
  const tree = node.parseExpression();
  // tree is an ESTree Program
},
```

## Lifecycle hooks

Besides visitors, both plugin kinds accept two lifecycle hooks. Each runs **exactly once per document**, whether or not any of the plugin's visitors match, and receives the document root plus the usual `ctx`:

- `before(root, ctx)` runs before any of the plugin's visitors, to seed `ctx.data` or closure state they read, or to reshape the tree they are about to walk.
- `after(root, ctx)` runs after all of the plugin's visitors have settled (async ones included), so it can emit output built from state they collected, against the tree they left behind.

`after` is the place for per-document work that must not depend on any particular node existing, such as injecting an ESM export:

```js
// A factory, so the collected headings reset for each document.
const toc = () => {
  const headings = [];
  return defineMdastPlugin({
    name: "toc",
    heading(node, ctx) {
      headings.push(ctx.textContent(node));
    },
    after(root, ctx) {
      ctx.appendChild(root, {
        type: "mdxjsEsm",
        value: `export const toc = ${JSON.stringify(headings)};`,
      });
    },
  });
};
```

The child operations (`appendChild`, `prependChild`, `insertChildAt`, `removeChildAt`) work on the root as they do on any node, as do `removeNode`, `setField` and `wrapNode`. The sibling ones do not: the root has no siblings, so `insertBefore` and `insertAfter` throw on it.

`replaceNode` works on the root too, and it is how a hook swaps the whole document for a tree it built itself. The root is the one place a `root` node is accepted as content. That and the `{ raw }` escape hatch, which parses to a root of its own, are all it accepts: a document headed by anything else stops firing hooks. Children taken from the old root are reused as they are, rather than rebuilt:

```js
after(root, ctx) {
  ctx.replaceNode(root, {
    type: "root",
    children: [{ type: "mdxjsEsm", value: "export const toc = [];" }, ...root.children],
  });
},
```

Hooks are procedures, not transformers: their return values are ignored (an async hook is awaited), so mutate via `ctx`. Each hook is its own pass, applied before the next one starts, so the ordering is the one the names imply: whatever `before` queues is already in the tree the plugin's visitors walk, and `root.children` in `after` reflects what those visitors did.

## Node lifetime

In order to avoid very expensive serialization costs between Rust and JS, Sätteri keeps both mdast and hast trees exclusively in Rust, exposing nodes to JavaScript plugins only as thin references when possible.

This means that ergonomics are slightly different than one might expect from a plain JavaScript tree, and understanding of reference vs copy semantics is important to avoid bugs.

A node kept past its visitor pass reads as the tree looked _during that pass_: later plugins' mutations are never reflected in it. That applies to reads only. Handing the same node back to a context method splices it as it stands now, so a node can read as its old self and still arrive in the tree carrying a later plugin's changes; pass `structuredClone(node)` when you need the two to agree. Reads on a retained node keep working as long as its pass's snapshot is recoverable, which is the case when node content was resolved from the tree during the pass (this pins the pass snapshot for every node handed out in it), or when nothing has mutated or freed the tree yet by the time of the first read. Resolving means reading a child node's field or calling `ctx.parent()`/`ctx.indexOf()`; a child's `type` and a child element's `tagName` are read without the snapshot, and eagerly decoded fields such as an element's `tagName` or `properties` come with the node, so none of these pin anything. The one unrecoverable case throws: a node whose content was never resolved in-pass, first read after the tree has changed or the pipeline has ended. The error says exactly that.

Node objects are shared, not copied: the same underlying node reached again through the same path (`ctx.parent()` twice, a later pass over an unchanged tree) is the same JavaScript object, and it is frozen: assigning to its fields, `position`, `properties`, or `attributes` throws a `TypeError` rather than corrupting what later plugins see. Go through the context methods for changes, or copy first (`structuredClone(node)`) and edit the copy. A visited node and the entry for it in its parent's `children` are not the same object, so use `ctx.indexOf(node)` rather than `parent.children.indexOf(node)`, which returns `-1`.

Retaining a node keeps its whole pass snapshot alive in memory until the node is garbage collected. To keep just a node's data beyond the visit, prefer an explicit copy of it and its subtree. For example, to collect all headings in a document:

```js
const headings = [];

defineHastPlugin({
  name: "collect-headings",
  element: {
    filter: ["h1", "h2"],
    visit(node) {
      headings.push(structuredClone(node));
    },
  },
});
```

Use `structuredClone(node)` for a deep, fully independent copy of the node and its subtree, or `{ ...node }` for a cheaper shallow copy when you only need this node's own fields. A shallow copy's `children` are still the original nodes, so inserting the copy elsewhere moves them out of the original. Nested references resolve with edits from the current pass; references from another document, or an mdast node in a hast plugin, cannot be inserted. Make a detached copy **during the original pass** if you need to reuse content later (an unread lazy node may no longer be readable after the tree changes).

To get a plain JavaScript tree of the whole document, use [`markdownToMdast` or `markdownToHast`](/docs/entry-points/#trees-without-compiling):

```js
import { markdownToMdast } from "satteri";

const tree = markdownToMdast(source); // plain objects, yours to keep
```

Note that keeping nodes in Rust is one of Sätteri's main performance advantages: the more data you copy into JavaScript, the more expensive your plugin becomes.

## Mutation context

MDAST and HAST contexts share the same shape (with small differences in `setProperty` and `textContent`). Mutations are buffered and applied in the order you make them once the walk completes, so it's safe to mutate while iterating. See [How transforms compose](#how-transforms-compose) for how they combine.

Mutate through the context, not the node. A node is a read-only view over the Rust-side tree, so a direct write like `node.depth = 2` has no effect (and is a TypeScript error). Go through the context instead:

```ts
heading(node, ctx) {
  // node.depth = 2;              // ignored
  ctx.setField(node, "depth", 2); // do this
}
```

### Properties

| Property | Type | Notes |
| --- | --- | --- |
| `source` | `string` | Original markdown source. |
| `fileURL` | `URL \| undefined` | URL of the document being processed, or `undefined` when none given. |
| `data` | `Data` | Document-scoped data bag shared across every plugin in the pipeline. Survives the mdast→hast boundary. Returned to the caller as `result.data`. Kept on the JS side, so any value is allowed (functions, class instances, etc.). |
| `sourceFormat` | `"markdown" \| "mdx"` | Which kind of file the plugin is currently running on. |

Keys on `data` are typed as `unknown` by default. Register a key's type by augmenting `DataMap`:

```ts
declare module "satteri" {
  interface DataMap {
    headings: string[];
  }
}
```

### Tree mutation

| Method                                  | Effect                                                    |
| --------------------------------------- | --------------------------------------------------------- |
| `removeNode(node)`                      | Remove the node; nothing later in the pass brings it back |
| `replaceNode(node, newNode)`            | Swap the node for a different one, or for several         |
| `insertBefore(node, newNode)`           | Insert a sibling before the node                          |
| `insertAfter(node, newNode)`            | Insert a sibling after the node                           |
| `wrapNode(node, parentNode)`            | Wrap the node in `parentNode` (becomes its first child)   |
| `prependChild(node, childNode)`         | Insert `childNode` as the first child of `node`           |
| `appendChild(node, childNode)`          | Insert `childNode` as the last child of `node`            |
| `insertChildAt(node, index, childNode)` | Insert `childNode` as the `index`-th child of `node`      |
| `removeChildAt(node, index)`            | Remove the `index`-th child of `node`                     |
| `setField(node, key, value)`            | Replace one field on the node itself                      |
| `setAttribute(node, name, value)`       | Set one entry in the node's `attributes`                  |
| `setProperty(node, key, value)`         | Set one entry in a HAST element's `properties`            |

An existing node passed to an insert or a replacement moves there, and its old place loses it; pass `structuredClone(node)` to insert a copy instead.

`insertChildAt` and `removeChildAt` read `index` the way arrays do: a negative one counts from the end, as in `splice` and `at`. An `index` out of range makes `insertChildAt` insert at the nearer end and `removeChildAt` do nothing.

`wrapNode` places the wrapped node as `parentNode`'s **first** child. If `parentNode` declares its own children, they are kept after it. Wrapping a heading in a `<div>` that holds an anchor link yields `<div><h2>…</h2><a>…</a></div>`. To put the node at an arbitrary position instead, return a replacement from the visitor.

`wrapNode` wraps the node where it is when the wrap applies, including after a replacement by one new node. Calling it twice on one node nests the wrappers, the first one outermost. Removing the node after wrapping it leaves the wrapper empty, and a wrap made after the node is removed is dropped with a warning.

`parentNode` must be a new node, not one read from the tree, so pass `structuredClone(node)` to wrap in a copy of an existing one. It must also be a node type that can hold children: a HAST element, an MDX JSX element, an MDAST container like `blockquote`, or a [custom node](#custom-nodes) declaring a `children` array. Leaf nodes (`html`, `text`, …) and leaf-shaped custom nodes have no slot for the wrapped node, so `wrapNode` rejects them. A void HAST element (`img`, `br`, …) is rejected for the same reason: it renders as a lone tag, so its children would never reach the output.

`wrapNode` also takes the `{ raw }` string shape the other mutations take. The string is parsed at apply time and must yield exactly one wrapper: an HTML fragment holding one non-void element in a HAST plugin, one block that can hold children in an MDAST plugin. Its own children are kept after the wrapped node, and anything else (no block, several blocks, a leaf) fails the compile.

```ts
ctx.wrapNode(node, { raw: '<div class="callout"></div>' }); // hast
ctx.wrapNode(node, { raw: "> " }); // mdast: a blockquote
```

The deprecated `{ rawHtml }` still works and behaves like `{ raw, mdxExpressions: false }`. No MDAST block wraps a node in a pair of raw HTML tags (`<div></div>` parses to a leaf `html` node), so surround the node with the tag halves instead:

```ts
ctx.replaceNode(node, [{ type: "html", value: "<div>" }, node, { type: "html", value: "</div>" }]);
```

`replaceNode`, `insertBefore`, `insertAfter`, `prependChild`, `appendChild`, and `insertChildAt` each accept either a single node or an array of nodes. An array is inserted in order at the target position, so `replaceNode(node, [a, b])` leaves `a` and `b` where `node` was. Each insert lands right next to its anchor, as in the DOM, so two `insertAfter(node, …)` calls leave the second one first; pass an array to insert several in order. Passing `replaceNode` an empty array removes the node.

A HAST `<template>` element keeps its content in `content`, a `root` outside its `children`, and only that content is rendered. Visitors don't enter it and `textContent` leaves it out. Edit it through `node.content` with the child operations, replace it with `setField(node, "content", root)`, or drop it with `removeNode(node.content)`. The content isn't a child, so `replaceNode`, `insertBefore`, `insertAfter` and `wrapNode` throw on it, as does passing it where a node goes. Renaming the template to another tag drops its content.

The three setters address three different places, and which one you want depends on where the value lives rather than on which tree you are in.

`setField` writes a scalar field of the node itself. `key` must be a supported string, number, boolean, or nullable scalar field of the node type, and `value` must match that field's type, on both MDAST and HAST. This is how you rename a node: `setField(node, "tagName", "App.Link")` turns a HAST `<a>` into `<App.Link>`, and `setField(node, "name", "warning")` renames an MDX JSX element or a directive. An MDX JSX `name` also accepts `null` to create a fragment. `children` and `data` have dedicated `setField` overloads; `data` is an open bag serialized to JSON, and `null` clears it. `attributes`, `align` and `properties` take the whole list at once, leaving the rest of the node and your other edits to it as they are: an MDX JSX element's attribute array or a directive's object of strings, a table's `align` with `"left"`, `"right"`, `"center"` or `null` per column, an element's `properties` object. A heading's `depth` is a whole number from 1 to 6. `type` and `position` cannot be set; replace the node to give it another type.

`setAttribute` writes one entry in a node's `attributes`: MDX JSX elements in either tree, and MDAST directives. Names are stored and emitted verbatim, so an intrinsic element takes React prop names (`className`, not `class`) and a component takes whatever prop it declares. Directive attributes hold only strings; a boolean or number is rejected rather than stringified. An MDX JSX attribute takes a string, `null` or `true` for a boolean attribute, or `{ type: "mdxJsxAttributeValueExpression", value: "..." }` for an expression. Spread attributes (`{...props}`) have no name, so they are not reachable this way; rebuild the node with `replaceNode` for those. Other nodes have no attributes, so `setAttribute` on them throws.

`setProperty` writes one entry in a HAST element's `properties`, using HAST property names (`"className"`, `"htmlFor"`, `"href"`). Only `element` has that container. A property takes a string, number, boolean, `null`, or an array of strings and numbers; an object or a function throws.

A value is checked the same way whichever way it arrives: through a setter, as a whole list through `setField`, or inside a node you build, return, or put in `data.hProperties`. One that breaks these rules throws when you make the call, with your plugin's name in the message.

For now `setProperty` still accepts node fields and MDX JSX attribute names as well, so existing plugins keep working, but those uses are deprecated and will be removed. `setProperty` on MDAST is deprecated outright, since MDAST has no property container and the key was always a field.

### Inspection

| Method                                | Effect                                                                                             |
| ------------------------------------- | -------------------------------------------------------------------------------------------------- |
| `textContent(node, options?)` (MDAST) | Concatenated text of the subtree. Options: `{ includeImageAlt?: boolean, includeHtml?: boolean }`. |
| `textContent(node)` (HAST)            | Concatenated text of the subtree. Mirrors DOM `textContent`.                                       |
| `parent(node)`                        | The node's parent, or `undefined` at the root.                                                     |
| `indexOf(node)`                       | Index of the node in its parent's children, or `undefined` at the root.                            |

### Diagnostics

| Method                                  | Effect                                                                                                    |
| --------------------------------------- | --------------------------------------------------------------------------------------------------------- |
| `report({ message, node?, severity? })` | Push a diagnostic. `severity` defaults to `"error"`; allowed values are `"error" \| "warning" \| "info"`. |
| `getDiagnostics()`                      | Return all diagnostics collected so far.                                                                  |

`report` doesn't abort the plugin; diagnostics are collected and returned with the compile result.

## Return value semantics

| Returned                                 | MDAST                                                         | HAST    |
| ---------------------------------------- | ------------------------------------------------------------- | ------- |
| `undefined` / `null` / `void`            | Keep node, apply `ctx` mutations                              | Same    |
| The same node object                     | Same (no-op replace)                                          | Same    |
| A different node                         | Replace the visited node                                      | Replace |
| An array of nodes                        | Replace the visited node with them, in order; `[]` removes it | Same    |
| `{ raw: string }`                        | Splice a string, re-parsed as Markdown                        | N/A     |
| `{ raw: string, mdxExpressions: false }` | Same, but keep MDX `{…}` literal                              | N/A     |

A returned value is the visitor's last edit: it applies after the `ctx` calls the visitor made, and an async visitor's when it settles.

`{ raw }` takes a string and re-parses it as Markdown, splicing the result in place of the node.

The `mdxExpressions` option (default `true`) controls how MDX curly braces in the string are treated. With the default, `{…}` is a live MDX expression. Set `mdxExpressions: false` to keep `{` and `}` as **literal text** — necessary when you inject generated HTML whose braces are not expressions, e.g. a Mermaid decision node `C{JWT valid?}` or KaTeX/Shiki output. When the source is plain Markdown (`markdownToHtml`, `markdownToJs`) the option has no effect — the spliced string re-parses as Markdown, where there are no MDX expressions — so `{ raw }` and `{ raw, mdxExpressions: false }` are identical there.

## Async plugins

Any visitor may return a `Promise`. Sync and async visitors can be mixed freely. If any visitor in the pipeline is async, `markdownToHtml`, `mdxToJs`, and `markdownToJs` return a `Promise`; otherwise they return synchronously.

The return type is decided from the plugins the types can see, so a factory that may return an async plugin types the compile as a `Promise` even on a document where it skips and the result comes back synchronously. Use `await` on the result rather than calling `.then()` on it.

For performance, prefer sync visitors where you can: awaiting per match adds up, especially for a visitor that matches many nodes.

## Execution order

Plugins run in array order. MDAST plugins run first against the parsed MDAST tree. Sätteri then converts to HAST and runs the HAST plugins. Each plugin sees the tree as left by the previous one.

To share state across visits within a document, close over a variable in the surrounding scope. To reset that state between documents, pass a factory instead of a definition.

## How transforms compose

Each Sätteri plugin walks the tree **once**, with no re-walk until the tree stops changing. Within that single pass:

- **Edits apply in the order you make them.** Each context call queues an edit, and once the walk ends Sätteri applies them in call order, each to the tree the earlier ones left. A visitor's return value is its last edit. Reads during the pass still show the tree as it was when the pass started, so a node you read does not reflect edits queued before you read it.
- **A node is in one place.** Naming a node read from the tree, in a context method or in content a visitor returns, moves it there from wherever it is by then, and its old place loses it. Naming it in two edits moves it twice, so it ends up where the last one put it. To put a node somewhere new and keep it where it was, insert `structuredClone(node)`, a detached copy frozen at the moment you read it. A replacement that keeps the original children, as `{ ...node, children: [...node.children] }` does, moves those children into it, so a transform a later visitor makes on one of them still applies. This is what lets a single `containerDirective` visitor turn both an outer `:::note` and a nested `:::tip` into asides in one go.
- **A node replaced by one new node keeps taking edits.** `replaceNode(node, newNode)`, or returning `newNode`, turns `node` into `newNode` where it stands, so later `setField`, `setAttribute`, `setProperty`, wraps, inserts and child edits on `node` apply to the replacement. A field edit the replacement has no such field for, as `setField(node, "value", …)` after a text node became an emphasis, is dropped with a warning. Edits made before the replacement go with the node it replaced, since the replacement was built from the node as you read it. A node replaced by several nodes, by raw content, or by a node from the tree leaves the tree.
- **A removed node stays removed.** Once `removeNode` has removed a node, nothing later in the pass brings it back: content that names it leaves it out. To move a node, insert it without calling `removeNode`. A warning is logged when a plugin inserts a node it also removes, or names one it had already removed in a replacement or `children` list; passing a parent's children on as they are, as `{ ...node }` does, doesn't count.
- **An edit on a node that has left the tree is dropped.** A node leaves the tree when it or one of its ancestors is removed, or replaced by content that leaves it out. An edit on it after that does nothing, and a warning is logged; removing it is the exception, since it is already gone. Usually that's intended, as for a transform inside a subtree another visitor replaced; the warning catches the cases where it isn't. Warnings can be silenced with `options: { warnings: false }` for the plugin in question.
- **A plugin's own freshly-built nodes are not re-walked by that plugin.** A brand-new node a visitor returns isn't visited again by the same plugin. Produce its final shape directly, or hand it to a later plugin — every plugin runs over the fully materialized output of the ones before it. A `before` hook is the exception: it lands before the walk, so nodes it builds _are_ visited.
- **Nodes from another document throw.** Handing a context method a node kept from a previous compile — or an mdast node inside a hast plugin — fails the compile. Keep nodes around within a document freely; don't carry them across.
- **Impossible placements throw.** Content that names the same node twice (an array passed to one call counts as one piece of content), content that contains the node you are inserting it next to or into (as `insertAfter(node, ctx.parent(node))` does), adding children to a node that cannot hold any (text, an `hr` or other void element, or a node replaced by one), and inserting a sibling next to the root. These errors are reported when Sätteri applies the queued edits, after the visitor returns, and name the plugin and the nodes involved with their line and column; catch them around the processing call, not around an individual context method. Replacing, removing, or wrapping the root itself, say via `ctx.parent()` on a top-level node, works fine.

Since edits apply one after another, they combine as DOM edits do. To swap two siblings, move one with `insertAfter(b, a)`; replacing `a` with `b` and then `b` with `a` moves `a` back into its place and leaves `b` out.
