import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

/** The outer selectors of a style sheet, also of those inside @media. */
function outer(sheet) {
  const found = [], inside = [];
  let words = "";
  for (const c of sheet.replace(/\/\*[\s\S]*?\*\//g, "")) {
    if (c === "{") {
      const own = words.trim();
      // The steps of a movement style nothing by themselves.
      if (!own.startsWith("@") && inside.every((s) => s.startsWith("@") && !s.startsWith("@keyframes"))) found.push(...own.split(/,(?![^(]*\))/).map((s) => s.trim()));
      inside.push(own);
      words = "";
    } else if (c === "}" || c === ";") {
      if (c === "}") inside.pop();
      words = "";
    } else words += c;
  }
  return found;
}

test("the member's pages style nothing of the staff's, since every page has both sheets", () => {
  for (const name of ["member", "phone"]) {
    const all = outer(readFileSync(new URL(`../src/pages/member/${name}.css`, import.meta.url), "utf8"));
    assert.ok(all.length > 10, name);
    assert.deepEqual(all.filter((s) => !/\.my\b|\.m-|\[data-beside\]/.test(s)), [], `${name}.css: begin its own names with m-`);
  }
});
