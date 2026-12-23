import AxeBuilder from "@axe-core/playwright";
import { expect, type Page } from "@playwright/test";

/** A picture of the page at both widths, with nothing wider than the screen and nothing axe objects to. */
export async function sound(page: Page, name: string) {
  await expect(page.locator(".loading")).toHaveCount(0);
  for (const width of [1440, 390]) {
    await page.setViewportSize({ width, height: 900 });
    await page.screenshot({ path: `shots/joining-online-${name.replaceAll(" ", "-")}-${width}.png`, fullPage: true });
    expect.soft(await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth), `sideways scroll at ${width}`).toBeLessThanOrEqual(0);
    const { violations } = await new AxeBuilder({ page }).analyze();
    expect.soft(violations.map((v) => `${width}: ${v.id} ${v.nodes[0]?.html.slice(0, 160)}`)).toEqual([]);
  }
}
