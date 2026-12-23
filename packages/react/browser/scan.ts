import { type Page, expect } from "@playwright/test";
import { readBarcodes } from "zxing-wasm/reader";
import { writeBarcode } from "zxing-wasm/writer";

export const NUMBER = "0004217";
export const CODES = [["card", /^HB2[A-Z2-7]{135}$/], ["card-barcode", new RegExp(`^${NUMBER}$`)]] as const;

/** What a reader that is not ours finds in a picture of the page. */
export async function scan(page: Page): Promise<string[]> {
  return (await readBarcodes(new Uint8Array(await page.screenshot()), { formats: ["QRCode", "Code128"] })).map((r) => r.text);
}

/** The whole screen as a scanner may see it. On the body alone, the page around it would stay bright. */
export const seen = (page: Page, filter: string) => page.evaluate((f) => void (document.documentElement.style.filter = f), filter);

/**
 * Only the white box of the code is dim and the page around it glares, which is harder than a dim screen.
 * A bar code that the reading library drew itself stands in the same box, so what is asked of ours is what
 * a standard one can do. Both are read at 0.4 of the brightness, and neither at 0.35.
 */
export async function glare(page: Page, box: string) {
  const read: Record<string, boolean[]> = { ours: [], standard: [] };
  const { symbol } = await writeBarcode(NUMBER, { format: "Code128", scale: 1, addQuietZones: false });
  const row = [...symbol.data.slice(0, symbol.width)].map((light) => light < 128);
  const levels = [1, 0.6, 0.5, 0.4, 0.35, 0.25];
  for (const which of ["ours", "standard"] as const) {
    if (which === "standard") {
      await page.locator(`${box} svg`).evaluate((svg, dark) => {
        svg.setAttribute("viewBox", `-10 0 ${dark.length + 20} 1`);
        svg.innerHTML = `<path fill="#000" d="${dark.map((on, x) => (on ? `M${x} 0h1v1h-1z` : "")).join("")}"/>`;
      }, row);
    }
    for (const level of levels) {
      await page.locator(box).evaluate((e, v) => void ((e as HTMLElement).style.filter = `brightness(${v})`), level);
      read[which]!.push((await scan(page)).includes(NUMBER));
    }
  }
  expect(read.standard, `a standard bar code at ${levels.join(", ")}`).toEqual([true, true, true, true, false, false]);
  expect(read.ours, `ours at ${levels.join(", ")}`).toEqual(read.standard);
}
