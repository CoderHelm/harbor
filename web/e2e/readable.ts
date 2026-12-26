import AxeBuilder from "@axe-core/playwright";
import { expect, type Page } from "@playwright/test";

/**
 * What axe finds on the page, or in one part of it. Whatever is read again or worked out again is paler until it is
 * there, and fades back, so it is looked at once nothing is.
 */
export async function problems(page: Page, within?: string) {
  await expect(page.locator('.loading, .wait, .shape, .old, [aria-busy="true"]').filter({ visible: true })).toHaveCount(0);
  await page.waitForFunction(() => document.getAnimations().every((a) => a.playState !== "running" || a.effect?.getComputedTiming().endTime === Infinity));
  const axe = new AxeBuilder({ page }), { violations } = await (within ? axe.include(within) : axe).analyze();
  return violations.map((v) => `${v.id} ${v.nodes[0]?.html.slice(0, 160)}`);
}
