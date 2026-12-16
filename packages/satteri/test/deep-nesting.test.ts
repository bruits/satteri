import { spawnSync } from "node:child_process";
import { describe, test, expect } from "vitest";

// A file URL rather than a path: Node cannot import a Windows path (`C:\…`).
const entry = new URL("../dist/index.js", import.meta.url).href;

// A stack overflow kills the whole process, so the compile has to run out of band.
function compileNestedBlockquotes(depth: number, marker = ">") {
  const script = `
    import { markdownToHtml } from ${JSON.stringify(entry)};
    const result = markdownToHtml(${JSON.stringify(marker)}.repeat(${depth}) + " hi");
    process.stdout.write(String(result.html.split("<blockquote>").length - 1));
  `;
  return spawnSync(process.execPath, ["--input-type=module", "-e", script], {
    encoding: "utf8",
  });
}

describe("deeply nested documents", () => {
  test("compiles a shallow blockquote nest", () => {
    const result = compileNestedBlockquotes(5);
    expect(result.signal).toBeNull();
    expect(result.status).toBe(0);
    expect(result.stdout).toBe("5");
  });

  test("compiles a 25000 deep blockquote nest without crashing", () => {
    const result = compileNestedBlockquotes(25000);
    expect(result.signal).toBeNull();
    expect(result.status).toBe(0);
    expect(result.stdout).toBe("25000");
  }, 30_000);

  test("compiles a 100000 deep directive label nest without crashing", () => {
    const script = `
      import { markdownToHtml } from ${JSON.stringify(entry)};
      const md = ":a[".repeat(100000) + "x" + "]".repeat(100000);
      markdownToHtml(md, { features: { directive: true } });
      process.stdout.write("ok");
    `;
    const result = spawnSync(process.execPath, ["--input-type=module", "-e", script], {
      encoding: "utf8",
    });
    expect(result.signal).toBeNull();
    expect(result.stdout).toBe("ok");
  });

  test("compiles a 100000 deep blockquote and list nest in linear time", () => {
    const result = compileNestedBlockquotes(100000, "> - ");
    expect(result.signal).toBeNull();
    expect(result.status).toBe(0);
    expect(result.stdout).toBe("100000");
  });
});
