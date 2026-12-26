import { parseEsm, parseExpression } from "#binding";
import type { Program } from "estree-jsx";
import type { Root } from "mdast";
import type { Position } from "unist";
import type { MdxTreeOptions } from "./compile-types.js";
import type { HastNode } from "./hast/hast-materializer.js";
import type { MdxJsxAttributeUnion } from "./types.js";

type TreeNode = Root | Root["children"][number] | HastNode;

type JsNode = { data?: { estree?: Program | undefined } | undefined };

function setEstree(node: JsNode, json: string | null, position: Position | undefined): void {
  if (json === null) {
    const place = position ? `${position.start.line}:${position.start.column}: ` : "";
    throw new Error(`${place}Could not parse the JavaScript of an MDX node`);
  }
  node.data = { ...node.data, estree: JSON.parse(json) as Program };
}

function setAttributeEstree(attribute: MdxJsxAttributeUnion, position: Position | undefined): void {
  if (attribute.type === "mdxJsxExpressionAttribute") {
    // A spread is only valid within an object.
    setEstree(attribute, parseExpression(`{${attribute.value}}`), position);
  } else if (typeof attribute.value === "object" && attribute.value !== null) {
    setEstree(attribute.value, parseExpression(attribute.value.value), position);
  }
}

function attachEstree<T extends TreeNode>(tree: T): T {
  const nodes: TreeNode[] = [tree];

  // The loop also visits the children it adds; recursion could overflow on deep trees.
  for (const node of nodes) {
    switch (node.type) {
      case "mdxjsEsm":
        setEstree(node, parseEsm(node.value), node.position);
        break;
      case "mdxFlowExpression":
      case "mdxTextExpression":
        setEstree(node, parseExpression(node.value), node.position);
        break;
      case "mdxJsxFlowElement":
      case "mdxJsxTextElement":
        // Attributes have no position of their own.
        for (const attribute of node.attributes) setAttributeEstree(attribute, node.position);
        break;
    }
    if ("children" in node) {
      for (const child of node.children) nodes.push(child);
    }
  }

  return tree;
}

/** Apply the `estree` option to a tree, keeping synchronous results synchronous. */
export function withEstree<T extends TreeNode>(
  tree: T | Promise<T>,
  { estree }: MdxTreeOptions,
): T | Promise<T> {
  if (!estree) return tree;
  return tree instanceof Promise ? tree.then(attachEstree) : attachEstree(tree);
}
