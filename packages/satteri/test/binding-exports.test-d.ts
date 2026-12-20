import type * as browserBinding from "../src/binding.browser.js";
import type * as nodeBinding from "../src/binding.js";
import type * as workerdBinding from "../src/binding.workerd.js";

type Expect<T extends true> = T;
type Equals<A, B> =
  (<T>() => T extends A ? 1 : 2) extends <T>() => T extends B ? 1 : 2 ? true : false;

// Only the default binding is checked against its uses, so the other lists must match it.
export type _Browser = Expect<Equals<keyof typeof browserBinding, keyof typeof nodeBinding>>;
export type _Workerd = Expect<Equals<keyof typeof workerdBinding, keyof typeof nodeBinding>>;
