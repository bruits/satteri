import { describe, test } from "vitest";
import { assertHtmlConformance } from "./helpers.js";

describe("HTML conformance: list spread detection", () => {
  test("nested blockquote ordered list with blank continuation", () => {
    assertHtmlConformance("   > > 1.  one\n>>\n>>     two\n");
  });

  test("list item with sublist and trailing content becomes loose", () => {
    assertHtmlConformance("* foo\n  * bar\n\n  baz\n");
  });
});

describe("HTML conformance: HTML block in list item", () => {
  test("code block followed by HTML block in list item", () => {
    assertHtmlConformance("*\n      <div>\n     <div>\n");
  });
});

describe("HTML conformance: leading BOM", () => {
  test("a leading BOM never renders", () => {
    assertHtmlConformance("\u{feff}# h\n\ntext\n");
    assertHtmlConformance("\u{feff}- one\n- two\n");
  });
});

describe("HTML conformance: U+0000", () => {
  test("U+0000 renders as U+FFFD, links included", () => {
    assertHtmlConformance("a\u{0}b [g\u{0}](h\u{0})\n\n```\nc\u{0}\n```\n");
  });
});
