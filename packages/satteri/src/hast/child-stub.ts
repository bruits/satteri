import {
  flatByTag,
  installStubDescriptors,
  stubDescriptors,
  type StubDescriptorEntry,
} from "../child-stub.js";
import type { LazyChildResolver } from "../lazy-child-resolver.js";
import type { HastNode } from "../types.js";
import type { HastReader } from "./hast-reader.js";
import { NAME_TO_TYPE, TYPE_NAMES } from "./generated/node-types.js";
import { HAST_CONTAINER_TYPES } from "./hast-materializer.js";
import type { NodeRefs } from "../visitor-shared.js";

type HastResolver = LazyChildResolver<HastReader, HastNode>;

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

const TYPE_NAME_BY_TAG = flatByTag(TYPE_NAMES);

const HAST_STUB_DESCRIPTORS: (readonly StubDescriptorEntry[] | undefined)[] = [];
for (const tag of Object.keys(HAST_STUB_FIELDS)) {
  const nodeType = Number(tag);
  const fields = [...HAST_STUB_FIELDS[nodeType]!];
  if (HAST_CONTAINER_TYPES.has(nodeType)) fields.push("children");
  HAST_STUB_DESCRIPTORS[nodeType] = stubDescriptors(fields);
}

const FALLBACK_DESCRIPTORS = stubDescriptors([]);

export class HastChildStub {
  readonly #resolver: HastResolver;
  readonly #id: number;
  type: string;

  constructor(resolver: HastResolver, id: number, nodeType: number) {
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

  /** Only templates have one, so it is read on demand instead of installed on every element stub. */
  get content(): HastNode | undefined {
    return (this._materialize() as { content?: HastNode }).content;
  }

  /** @internal */
  _materialize(): object {
    const real = this.#resolver.materializeOne(this.#id) as { content?: HastNode };
    if (real.content !== undefined && !Object.hasOwn(this, "content")) {
      // Own and enumerable, so a spread of a template stub keeps its content.
      Object.defineProperty(this, "content", {
        value: real.content,
        writable: false,
        enumerable: true,
        configurable: false,
      });
    }
    return real;
  }
}
