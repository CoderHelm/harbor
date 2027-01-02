import assert from "node:assert/strict";
import { registerHooks } from "node:module";
import { test } from "node:test";

// The reader names its own files without an ending, as the builder of the pages allows.
registerHooks({
  resolve(name, from, next) {
    try { return next(name, from); } catch (e) {
      if (name.startsWith("@zxing/library/esm/") || from.parentURL?.includes("/@zxing/library/esm/")) return next(`${name}.js`, from);
      throw e;
    }
  },
});
const { ANGLES, codeIn } = await import("../src/pages/desk/codes.ts");
const { seen } = await import("../e2e/codes.ts");

const LETTERS = "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
/** A made-up code as long as that of a member, always the same for one number. */
function code(number) {
  let text = "HB1", at = number;
  while (text.length < 138) { at = (Math.imul(at, 1_103_515_245) + 12_345) >>> 0; text += LETTERS[at >>> 27]; }
  return text;
}
/** The square in the middle of what the camera sees, as the page looks at it. */
function picture(kind, text, upright) {
  const { width, height, light } = seen(kind, text, upright), data = new Uint8ClampedArray(height * height * 4), left = (width - height) / 2;
  for (let y = 0; y < height; y++) for (let x = 0; x < height; x++) data.fill(light[y * width + left + x], (y * height + x) * 4, (y * height + x) * 4 + 4);
  return { data, width: height, height };
}
const round = (of) => ANGLES.map((angle) => codeIn(of, angle)?.text).filter((text) => text !== undefined);

/** Codes that the reader finds neither straight nor from the side. */
const HARD = [31, 33, 69, 159, 202, 272, 483, 506];

test("a code that is held still is read within one round, also where the reader misses it straight and from the side", () => {
  for (const number of HARD) {
    const read = round(picture("qr", code(number)));
    assert.notEqual(read.length, 0, `code ${number} is not read`);
    for (const text of read) assert.equal(text, code(number));
  }
});
test("bars are read lying and standing, and never as anything else", () => {
  for (const [kind, text] of [["code128", "TW40718265"], ["code39", "TW40718265"], ["ean13", "4006381333931"]]) for (const upright of [false, true]) {
    assert.deepEqual(new Set(round(picture(kind, text, upright))), new Set([text]), `${kind}${upright ? ", standing" : ""}`);
  }
});
