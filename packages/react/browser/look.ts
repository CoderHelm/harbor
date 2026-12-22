import AxeBuilder from "@axe-core/playwright";
import { type Page, expect } from "@playwright/test";

const shots = process.env.SHOTS;

/** Both themes and each width: nothing scrolls sideways, and axe finds nothing, colors included. */
export async function look(page: Page, name: string, widths: [number, number][] = [[1440, 900], [390, 844]]) {
  for (const [width, height] of widths) {
    await page.setViewportSize({ width, height });
    for (const colorScheme of ["dark", "light"] as const) {
      // Without motion, or the picture shows a color on its way to the next.
      await page.emulateMedia({ colorScheme, reducedMotion: "reduce" });
      expect(await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth), `${name} at ${width} scrolls sideways`).toBe(0);
      if (shots) await page.screenshot({ path: `${shots}/${name}-${width}-${colorScheme}.png`, fullPage: true });
      // The heading of the page belongs to the page the component is put on.
      const found = await new AxeBuilder({ page }).disableRules(["page-has-heading-one"]).analyze();
      expect(found.violations.map((v) => `${v.id}: ${v.nodes.map((n) => n.target.join(" ")).join(", ")}`), `${name} at ${width}, ${colorScheme}`).toEqual([]);
    }
  }
}

export async function open(page: Page, show: string, more = "") {
  await page.goto(`/browser/index.html?show=${show}${more}`);
  await page.evaluate(() => document.fonts.ready);
}
