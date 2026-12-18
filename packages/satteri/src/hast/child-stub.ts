import {
  builtNode,
  flatByTag,
  installStubDescriptors,
  settleStubField,
  stubDescriptors,
  type StubDescriptorEntry,
} from "../child-stub.js";
import { HAST_ELEMENT } from "./hast-reader.js";
import type { HastLazyChildResolver } from "./hast-walk.js";
import { NAME_TO_TYPE, TYPE_NAMES } from "./generated/node-types.js";
import { HAST_CONTAINER_TYPES } from "./hast-materializer.js";
import { TEMPLATE_CHILD_FLAG } from "../generated/wire-constants.js";
import type { NodeRefs } from "../visitor-shared.js";

const N = NAME_TO_TYPE;

// Stub fields must match the fields populated by materializeHastNode.
const HAST_STUB_FIELDS: Readonly<Record<number, readonly string[]>> = {
  [N.root!]: [],
  [N.element!]: ["tagName", "properties"],
  [N.text!]: ["value"],
  [N.comment!]: ["value"],
  [N.doctype!]: [],
  [N.raw!]: ["value"],
  [N.mdxJsxFlowElement!]: ["name", "attributes"],
  [N.mdxJsxTextElement!]: ["name", "attributes"],
  [N.mdxFlowExpression!]: ["value"],
  [N.mdxTextExpression!]: ["value"],
  [N.mdxjsEsm!]: ["value"],
};

const TEMPLATE_CHILD = HAST_ELEMENT | TEMPLATE_CHILD_FLAG;

const TYPE_NAME_BY_TAG = flatByTag({ ...TYPE_NAMES, [TEMPLATE_CHILD]: "element" });

function stubFields(nodeType: number): string[] {
  const fields = [...(HAST_STUB_FIELDS[nodeType] ?? [])];
  if (HAST_CONTAINER_TYPES.has(nodeType)) fields.push("children");
  return fields;
}

// An element's kind is its tagName, so reading it skips the snapshot and node build the other fields need.
function tagNameGetter(this: HastChildStub): unknown {
  const real = builtNode(this);
  const value = real === undefined ? this._readTagName() : real.tagName;
  settleStubField(this, "tagName", value);
  return value;
}

const ARENA_READ_GETTERS = { tagName: tagNameGetter };

const HAST_STUB_DESCRIPTORS: (readonly StubDescriptorEntry[] | undefined)[] = [];
for (const tag of Object.keys(HAST_STUB_FIELDS)) {
  const nodeType = Number(tag);
  HAST_STUB_DESCRIPTORS[nodeType] = stubDescriptors(stubFields(nodeType), ARENA_READ_GETTERS);
}
HAST_STUB_DESCRIPTORS[TEMPLATE_CHILD] = stubDescriptors(
  [...stubFields(HAST_ELEMENT), "content"],
  ARENA_READ_GETTERS,
);

const FALLBACK_DESCRIPTORS = stubDescriptors([]);

export class HastChildStub {
  readonly #resolver: HastLazyChildResolver;
  readonly #id: number;
  type: string;

  constructor(resolver: HastLazyChildResolver, id: number, nodeType: number) {
    this.#resolver = resolver;
    this.#id = id;
    this.type = TYPE_NAME_BY_TAG[nodeType] ?? `unknown(${nodeType})`;
    installStubDescriptors(this, HAST_STUB_DESCRIPTORS[nodeType] ?? FALLBACK_DESCRIPTORS);
  }

  /** @internal */
  get _refs(): NodeRefs {
    return this.#resolver.refs;
  }

  /** @internal */
  get _id(): number {
    return this.#id;
  }

  /** @internal */
  _materialize(): object {
    return this.#resolver.materializeOne(this.#id);
  }

  /** @internal */
  _readTagName(): string | null {
    return this.#resolver.tagNameOf(this.#id);
  }
}
