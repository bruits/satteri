import type { Root } from "mdast";
import { encodeHastDocument } from "./hast/hast-visitor.js";
import { featuresToNative, mdxOptionsToNative } from "./compile-options.js";
import type {
  CompileOptions,
  EvaluateOptions,
  Frontmatter,
  HastTreeOptions,
  HtmlToHastOptions,
  MarkdownToHtmlResult,
  MarkdownToJsOptions,
  MarkdownToJsResult,
  MdastTreeOptions,
  MdxCompileOptions,
  MdxHastTreeOptions,
  MdxMdastTreeOptions,
  MdxToJsResult,
  ResultFor,
} from "./compile-types.js";
import type { HastHandle, MdastHandle } from "./handles.js";
import {
  createHastHandleFromMdast,
  EMPTY_COMMAND_BUFFER,
  releaseHandle,
  runHastPluginsCollectLast,
  runMdastPluginsOnHandle,
  warnIfDroppedEdits,
  type CollectedHastCommands,
  type HastWithFrontmatter,
  type MdastPipelineResult,
} from "./plugin-pipeline.js";
export { DEFAULT_PARSE_OPTIONS, featuresToNative } from "./compile-options.js";
export type {
  CompileOptions,
  DirectiveOptions,
  EvaluateOptions,
  Features,
  FootnoteBackrefCallback,
  FootnoteOptions,
  Frontmatter,
  GfmOptions,
  HastTreeOptions,
  HtmlToHastOptions,
  MarkdownToHtmlResult,
  MarkdownToJsOptions,
  MarkdownToJsResult,
  MathOptions,
  MdastTreeOptions,
  MdxCompileOptions,
  MdxHastTreeOptions,
  MdxMdastTreeOptions,
  MdxOnlyOptions,
  MdxToJsResult,
  MdxTreeOptions,
  OptimizeStaticConfig,
  SmartPunctuationOptions,
  TreeOptions,
} from "./compile-types.js";

import {
  applyCommandsAndCompileHandle,
  applyCommandsAndRenderHandle,
  applyCommandsToHandle,
  applyMdastCommandsAndConvertAndCompile,
  applyMdastCommandsAndConvertAndRender,
  compileHandle,
  createHastHandleFromHtml,
  createMdastHandle,
  createMdxMdastHandle,
  markdownToHtmlFast,
  markdownToJsFast,
  mdxToJsFast,
  parseHastWire,
  parseMdastWire,
  renderHandle,
  renderHastOpstream,
  serializeHandle,
} from "#binding";
import { materializeHastTree } from "./hast/hast-materializer.js";
import { HastReader } from "./hast/hast-reader.js";
import { materializeMdastTree } from "./mdast/mdast-materializer.js";
import { withEstree } from "./mdx-estree.js";
import { MdastReader } from "./mdast/mdast-reader.js";
import { withPluginErrors } from "./visitor-shared.js";
import { normalizePlugins } from "./plugin.js";
import type { HastNode, SourceFormat } from "./types.js";

// One char above U+00FF widens the whole string to UTF-16, which napi transcodes far slower than encodeInto.
const sourceEncoder = new TextEncoder();
// Below this, encoding costs more than it saves on one-byte strings.
const ENCODE_SOURCE_FROM_LENGTH = 512;
const SOURCE_SCRATCH_MAX_BYTES = 8 * 1024 * 1024;
// Power-of-two sizes: the wasm binding copies a whole scratch buffer on every call.
const sourceScratchBySize: (Uint8Array | undefined)[] = [];

function withNativeSource<T>(source: string, run: (source: string | Uint8Array) => T): T {
  if (source.length < ENCODE_SOURCE_FROM_LENGTH) return run(source);
  const worstCaseBytes = source.length * 3;
  if (worstCaseBytes > SOURCE_SCRATCH_MAX_BYTES) return run(sourceEncoder.encode(source));
  const sizeClass = 32 - Math.clz32(worstCaseBytes - 1);
  const scratch = sourceScratchBySize[sizeClass] ?? new Uint8Array(1 << sizeClass);
  // Checked out while native code borrows it, since a footnote callback can re-enter.
  sourceScratchBySize[sizeClass] = undefined;
  try {
    const { written } = sourceEncoder.encodeInto(source, scratch);
    return run(scratch.subarray(0, written));
  } finally {
    sourceScratchBySize[sizeClass] = scratch;
  }
}

export function markdownToHtml(source: string): MarkdownToHtmlResult;
export function markdownToHtml<O extends CompileOptions>(
  source: string,
  options?: O,
): ResultFor<O, MarkdownToHtmlResult>;
export function markdownToHtml(
  source: string,
  options: CompileOptions = {},
): MarkdownToHtmlResult | Promise<MarkdownToHtmlResult> {
  const { features, fileURL, data = {} } = options;
  const mdastPlugins = normalizePlugins(
    options.mdastPlugins ?? [],
    "mdastPlugins",
    source,
    fileURL,
    "markdown",
    data,
    features,
  );
  const hastPlugins = normalizePlugins(
    options.hastPlugins ?? [],
    "hastPlugins",
    source,
    fileURL,
    "markdown",
    data,
    features,
  );
  const hastMayHaveStubs = hastPlugins.length > 0;
  const { parseOptions, convertOptions: nativeConvertOptions } = featuresToNative(features);

  // Without plugins, one NAPI call avoids the handle lifecycle’s extra boundary crossings.
  if (mdastPlugins.length === 0 && hastPlugins.length === 0) {
    const { html, frontmatter } = withNativeSource(source, (nativeSource) =>
      markdownToHtmlFast(nativeSource, parseOptions, nativeConvertOptions),
    );
    return { html, frontmatter: (frontmatter as Frontmatter | null | undefined) ?? null, data };
  }

  // Skip position tracking unless requested to avoid line-index construction and per-node lookups.
  const trackPositions =
    mdastPlugins.some((p) => p.options?.position) || hastPlugins.some((p) => p.options?.position);

  // Without HAST plugins, fuse apply, conversion, and rendering to avoid extra NAPI crossings.
  if (hastPlugins.length === 0) {
    const mdastHandle = createMdastHandle(source, parseOptions, trackPositions);
    try {
      const mdastResult = runMdastPluginsOnHandle(
        mdastHandle,
        mdastPlugins,
        fileURL,
        data,
        "markdown",
        true,
      );
      const finishMdast = (r: MdastPipelineResult): MarkdownToHtmlResult => {
        try {
          const commands = r.pendingCommands ?? EMPTY_COMMAND_BUFFER;
          const { html, frontmatter, droppedEdits } = withPluginErrors(r.lastPlugin, () =>
            applyMdastCommandsAndConvertAndRender(r.handle, commands, nativeConvertOptions),
          );
          warnIfDroppedEdits(droppedEdits, r.lastPlugin);
          return {
            html,
            frontmatter: (frontmatter as Frontmatter | null | undefined) ?? null,
            data,
          };
        } finally {
          releaseHandle(r.handle, true);
        }
      };
      if (mdastResult instanceof Promise) {
        return mdastResult.then(finishMdast, (err) => {
          releaseHandle(mdastHandle, true);
          throw err;
        });
      }
      return finishMdast(mdastResult);
    } catch (err) {
      releaseHandle(mdastHandle, true);
      throw err;
    }
  }

  const result = createHastHandleFromMdast(
    source,
    mdastPlugins,
    false,
    fileURL,
    parseOptions,
    nativeConvertOptions,
    data,
    trackPositions,
  );

  const runHastThenRender = (
    r: HastWithFrontmatter,
  ): MarkdownToHtmlResult | Promise<MarkdownToHtmlResult> => {
    let collected: CollectedHastCommands | Promise<CollectedHastCommands>;
    try {
      collected = runHastPluginsCollectLast(
        r.hastHandle,
        hastPlugins,
        source,
        fileURL,
        data,
        "markdown",
      );
    } catch (err) {
      releaseHandle(r.hastHandle, hastMayHaveStubs);
      throw err;
    }
    if (collected instanceof Promise) {
      return collected.then(
        (c) => finishHastRender(r.hastHandle, c, r.frontmatter),
        (err) => {
          releaseHandle(r.hastHandle, hastMayHaveStubs);
          throw err;
        },
      );
    }
    return finishHastRender(r.hastHandle, collected, r.frontmatter);
  };

  const finishHastRender = (
    h: HastHandle,
    collected: CollectedHastCommands,
    frontmatter: Frontmatter | null,
  ): MarkdownToHtmlResult => {
    try {
      let html: string;
      if (collected.commands.length > 0) {
        const transformed = withPluginErrors(collected.lastPlugin, () =>
          applyCommandsAndRenderHandle(h, collected.commands),
        );
        warnIfDroppedEdits(transformed.droppedEdits, collected.lastPlugin);
        html = transformed.html;
      } else {
        html = renderHandle(h);
      }
      return { html, frontmatter, data };
    } finally {
      releaseHandle(h, hastMayHaveStubs);
    }
  };

  if (result instanceof Promise) return result.then(runHastThenRender);
  return runHastThenRender(result);
}

export function mdxToJs(source: string): MdxToJsResult;
export function mdxToJs<O extends MdxCompileOptions>(
  source: string,
  options?: O,
): ResultFor<O, MdxToJsResult>;
export function mdxToJs(
  source: string,
  options: MdxCompileOptions = {},
): MdxToJsResult | Promise<MdxToJsResult> {
  return toJsImpl(source, options, true);
}

/**
 * Compile plain Markdown to a JavaScript module: like {@link mdxToJs}, but
 * without MDX syntax: `{...}` expressions, JSX tags, and `import`/`export`
 * lines are ordinary Markdown. HTML has no JSX representation and is dropped;
 * enable `features: { rawHtml: true }` to parse it into real elements instead.
 */
export function markdownToJs(source: string): MarkdownToJsResult;
export function markdownToJs<O extends MarkdownToJsOptions>(
  source: string,
  options?: O,
): ResultFor<O, MarkdownToJsResult>;
export function markdownToJs(
  source: string,
  options: MarkdownToJsOptions = {},
): MarkdownToJsResult | Promise<MarkdownToJsResult> {
  return toJsImpl(source, options, false);
}

function toJsImpl(
  source: string,
  options: MdxCompileOptions,
  mdx: boolean,
): MdxToJsResult | Promise<MdxToJsResult> {
  const {
    mdastPlugins: mdastInput = [],
    hastPlugins: hastInput = [],
    features,
    fileURL,
    data = {},
    ...mdxFields
  } = options;
  const sourceFormat: SourceFormat = mdx ? "mdx" : "markdown";
  const mdastPlugins = normalizePlugins(
    mdastInput,
    "mdastPlugins",
    source,
    fileURL,
    sourceFormat,
    data,
    features,
  );
  const hastPlugins = normalizePlugins(
    hastInput,
    "hastPlugins",
    source,
    fileURL,
    sourceFormat,
    data,
    features,
  );
  const hastMayHaveStubs = hastPlugins.length > 0;
  const mdxOptions = mdxOptionsToNative(mdxFields);
  const { parseOptions, convertOptions: nativeConvertOptions } = featuresToNative(features);

  // Without plugins, one NAPI call avoids the handle lifecycle’s extra boundary crossings.
  if (mdastPlugins.length === 0 && hastPlugins.length === 0) {
    const { code, frontmatter } = withNativeSource(source, (nativeSource) =>
      (mdx ? mdxToJsFast : markdownToJsFast)(
        nativeSource,
        parseOptions,
        mdxOptions,
        nativeConvertOptions,
      ),
    );
    return { code, frontmatter: (frontmatter as Frontmatter | null | undefined) ?? null, data };
  }

  const trackPositions =
    mdastPlugins.some((p) => p.options?.position) || hastPlugins.some((p) => p.options?.position);

  // Without HAST plugins, fuse apply, conversion, and compilation to avoid extra NAPI crossings.
  if (hastPlugins.length === 0) {
    const mdastHandle = mdx
      ? createMdxMdastHandle(source, parseOptions, trackPositions)
      : createMdastHandle(source, parseOptions, trackPositions);
    try {
      const mdastResult = runMdastPluginsOnHandle(
        mdastHandle,
        mdastPlugins,
        fileURL,
        data,
        mdx ? "mdx" : "markdown",
        true,
      );
      const finishMdast = (r: MdastPipelineResult): MdxToJsResult => {
        try {
          const commands = r.pendingCommands ?? EMPTY_COMMAND_BUFFER;
          const { code, frontmatter, droppedEdits } = withPluginErrors(r.lastPlugin, () =>
            applyMdastCommandsAndConvertAndCompile(
              r.handle,
              commands,
              mdxOptions,
              nativeConvertOptions,
            ),
          );
          warnIfDroppedEdits(droppedEdits, r.lastPlugin);
          return {
            code,
            frontmatter: (frontmatter as Frontmatter | null | undefined) ?? null,
            data,
          };
        } finally {
          releaseHandle(r.handle, true);
        }
      };
      if (mdastResult instanceof Promise) {
        return mdastResult.then(finishMdast, (err) => {
          releaseHandle(mdastHandle, true);
          throw err;
        });
      }
      return finishMdast(mdastResult);
    } catch (err) {
      releaseHandle(mdastHandle, true);
      throw err;
    }
  }

  const result = createHastHandleFromMdast(
    source,
    mdastPlugins,
    mdx,
    fileURL,
    parseOptions,
    nativeConvertOptions,
    data,
    trackPositions,
  );

  const runHastThenCompile = (r: HastWithFrontmatter): MdxToJsResult | Promise<MdxToJsResult> => {
    let collected: CollectedHastCommands | Promise<CollectedHastCommands>;
    try {
      collected = runHastPluginsCollectLast(
        r.hastHandle,
        hastPlugins,
        source,
        fileURL,
        data,
        mdx ? "mdx" : "markdown",
      );
    } catch (err) {
      releaseHandle(r.hastHandle, hastMayHaveStubs);
      throw err;
    }
    if (collected instanceof Promise) {
      return collected.then(
        (c) => finishHastCompile(r.hastHandle, c, r.frontmatter),
        (err) => {
          releaseHandle(r.hastHandle, hastMayHaveStubs);
          throw err;
        },
      );
    }
    return finishHastCompile(r.hastHandle, collected, r.frontmatter);
  };

  const finishHastCompile = (
    h: HastHandle,
    collected: CollectedHastCommands,
    frontmatter: Frontmatter | null,
  ): MdxToJsResult => {
    try {
      let code: string;
      if (collected.commands.length > 0) {
        const transformed = withPluginErrors(collected.lastPlugin, () =>
          applyCommandsAndCompileHandle(h, collected.commands, mdxOptions),
        );
        warnIfDroppedEdits(transformed.droppedEdits, collected.lastPlugin);
        code = transformed.code;
      } else {
        code = compileHandle(h, mdxOptions);
      }
      return { code, frontmatter, data };
    } finally {
      releaseHandle(h, hastMayHaveStubs);
    }
  };

  if (result instanceof Promise) return result.then(runHastThenCompile);
  return runHastThenCompile(result);
}

/**
 * Compile and evaluate MDX in one step.
 *
 * Returns the module's exports, including `default` (the MDX component).
 * Returns a Promise when async plugins are used, otherwise returns synchronously.
 *
 * ```ts
 * import * as runtime from "react/jsx-runtime";
 * const { default: Content } = evaluate("# Hello", { ...runtime });
 * ```
 */
export function evaluate(
  source: string,
  options: EvaluateOptions,
): Record<string, unknown> | Promise<Record<string, unknown>> {
  const { Fragment, jsx, jsxs, jsxDEV, useMDXComponents, ...compileOpts } = options;
  const runtime = { Fragment, jsx, jsxs, jsxDEV, useMDXComponents };
  const result = mdxToJs(source, { ...compileOpts, outputFormat: "function-body" });
  if (result instanceof Promise) {
    return result.then((resolved) => new Function(resolved.code)(runtime));
  }
  return new Function(result.code)(runtime);
}

function materializeMdastHandle(handle: MdastHandle): Root {
  try {
    return materializeMdastTree(new MdastReader(serializeHandle(handle)));
  } finally {
    releaseHandle(handle, true);
  }
}

function materializeHastHandle(handle: HastHandle, invalidateStubs: boolean): HastNode {
  try {
    return materializeHastTree(new HastReader(serializeHandle(handle)));
  } finally {
    releaseHandle(handle, invalidateStubs);
  }
}

function applyCollectedHastCommands(
  handle: HastHandle,
  collected: CollectedHastCommands,
  invalidateStubs: boolean,
): HastNode {
  if (collected.commands.length > 0) {
    try {
      const dropped = withPluginErrors(collected.lastPlugin, () =>
        applyCommandsToHandle(handle, collected.commands),
      );
      warnIfDroppedEdits(dropped, collected.lastPlugin);
    } catch (err) {
      releaseHandle(handle, invalidateStubs);
      throw err;
    }
  }
  return materializeHastHandle(handle, invalidateStubs);
}

function toMdastImpl(
  source: string,
  options: MdastTreeOptions,
  mdx: boolean,
): Root | Promise<Root> {
  const { features, fileURL, data = {} } = options;
  const sourceFormat: SourceFormat = mdx ? "mdx" : "markdown";
  const mdastPlugins = normalizePlugins(
    options.mdastPlugins ?? [],
    "mdastPlugins",
    source,
    fileURL,
    sourceFormat,
    data,
    features,
  );
  const { parseOptions } = featuresToNative(features);

  if (mdastPlugins.length === 0) {
    const wire = parseMdastWire(source, parseOptions, mdx, options.position);
    return materializeMdastTree(new MdastReader(wire));
  }

  // Tree callers control positions independently of plugin requirements.
  const trackPositions = options.position ?? true;
  const handle = mdx
    ? createMdxMdastHandle(source, parseOptions, trackPositions)
    : createMdastHandle(source, parseOptions, trackPositions);

  try {
    const result = runMdastPluginsOnHandle(handle, mdastPlugins, fileURL, data, sourceFormat);
    if (result instanceof Promise) {
      return result.then(
        (r) => materializeMdastHandle(r.handle),
        (err) => {
          releaseHandle(handle, true);
          throw err;
        },
      );
    }
    return materializeMdastHandle(result.handle);
  } catch (err) {
    releaseHandle(handle, true);
    throw err;
  }
}

function toHastImpl(
  source: string,
  options: HastTreeOptions,
  mdx: boolean,
): HastNode | Promise<HastNode> {
  const { features, fileURL, data = {} } = options;
  const sourceFormat: SourceFormat = mdx ? "mdx" : "markdown";
  const mdastPlugins = normalizePlugins(
    options.mdastPlugins ?? [],
    "mdastPlugins",
    source,
    fileURL,
    sourceFormat,
    data,
    features,
  );
  const hastPlugins = normalizePlugins(
    options.hastPlugins ?? [],
    "hastPlugins",
    source,
    fileURL,
    sourceFormat,
    data,
    features,
  );
  const { parseOptions, convertOptions } = featuresToNative(features);

  if (mdastPlugins.length === 0 && hastPlugins.length === 0) {
    const wire = parseHastWire(source, parseOptions, convertOptions, mdx, options.position);
    return materializeHastTree(new HastReader(wire));
  }

  const trackPositions = options.position ?? true;
  const hastMayHaveStubs = hastPlugins.length > 0;

  const runHastPluginsAndMaterialize = (handle: HastHandle): HastNode | Promise<HastNode> => {
    if (hastPlugins.length === 0) return materializeHastHandle(handle, hastMayHaveStubs);

    let collected: CollectedHastCommands | Promise<CollectedHastCommands>;
    try {
      collected = runHastPluginsCollectLast(
        handle,
        hastPlugins,
        source,
        fileURL,
        data,
        sourceFormat,
      );
    } catch (err) {
      releaseHandle(handle, hastMayHaveStubs);
      throw err;
    }
    if (collected instanceof Promise) {
      return collected.then(
        (c) => applyCollectedHastCommands(handle, c, hastMayHaveStubs),
        (err) => {
          releaseHandle(handle, hastMayHaveStubs);
          throw err;
        },
      );
    }
    return applyCollectedHastCommands(handle, collected, hastMayHaveStubs);
  };

  const result = createHastHandleFromMdast(
    source,
    mdastPlugins,
    mdx,
    fileURL,
    parseOptions,
    convertOptions,
    data,
    trackPositions,
  );
  if (result instanceof Promise)
    return result.then((r) => runHastPluginsAndMaterialize(r.hastHandle));
  return runHastPluginsAndMaterialize(result.hastHandle);
}

/** Parse Markdown source into a materialized mdast tree. */
export function markdownToMdast(source: string): Root;
export function markdownToMdast<O extends MdastTreeOptions>(
  source: string,
  options?: O,
): ResultFor<O, Root>;
export function markdownToMdast(
  source: string,
  options: MdastTreeOptions = {},
): Root | Promise<Root> {
  return toMdastImpl(source, options, false);
}

/** Parse MDX source into a materialized mdast tree. */
export function mdxToMdast(source: string): Root;
export function mdxToMdast<O extends MdxMdastTreeOptions>(
  source: string,
  options?: O,
): ResultFor<O, Root>;
export function mdxToMdast(
  source: string,
  options: MdxMdastTreeOptions = {},
): Root | Promise<Root> {
  return withEstree(toMdastImpl(source, options, true), options);
}

/** Convert Markdown source to a materialized hast tree. */
export function markdownToHast(source: string): HastNode;
export function markdownToHast<O extends HastTreeOptions>(
  source: string,
  options?: O,
): ResultFor<O, HastNode>;
export function markdownToHast(
  source: string,
  options: HastTreeOptions = {},
): HastNode | Promise<HastNode> {
  return toHastImpl(source, options, false);
}

/** Convert MDX source to a materialized hast tree. */
export function mdxToHast(source: string): HastNode;
export function mdxToHast<O extends MdxHastTreeOptions>(
  source: string,
  options?: O,
): ResultFor<O, HastNode>;
export function mdxToHast(
  source: string,
  options: MdxHastTreeOptions = {},
): HastNode | Promise<HastNode> {
  return withEstree(toHastImpl(source, options, true), options);
}

/**
 * Parse an HTML string into a materialized hast tree: a `root` whose children
 * are the doctype (if any) and the implied `<html>` subtree, or the string's
 * own top-level nodes with `{ fragment: true }`. Only available in builds that
 * include the `from-html` feature.
 */
export function htmlToHast(html: string, options: HtmlToHastOptions = {}): HastNode {
  const handle = createHastHandleFromHtml(html, options.fragment, options.space);
  try {
    return materializeHastTree(new HastReader(serializeHandle(handle)));
  } finally {
    releaseHandle(handle, true);
  }
}

/**
 * Serialize a HAST tree to an HTML string: a `root` renders its children, any
 * other node renders itself, and a list renders in order. MDX nodes have no
 * HTML representation and are skipped; `raw` nodes are emitted verbatim.
 *
 * The result is the tree's exact serialization, with no trailing newline (the
 * one `markdownToHtml` ends its document with).
 */
export function hastToHtml(tree: HastNode | readonly HastNode[]): string {
  return encodeHastDocument(documentNodes(tree), renderHastOpstream);
}

/** A `root` contributes its children, wherever it sits, so a list of trees
 *  serializes as the concatenation of what each renders alone. */
function documentNodes(tree: HastNode | readonly HastNode[]): readonly HastNode[] {
  if (!Array.isArray(tree)) {
    const node = tree as HastNode;
    return node.type === "root" ? (node.children ?? []) : [node];
  }
  const nodes = tree as readonly HastNode[];
  return nodes.some((node) => node.type === "root")
    ? nodes.flatMap((node) => (node.type === "root" ? (node.children ?? []) : [node]))
    : nodes;
}
