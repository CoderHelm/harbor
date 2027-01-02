import type { Page } from "@playwright/test";

/** Goes through a day from its first column to its last, as somebody does who scrolls sideways: only the columns in sight are in the page. Ends at once when `stop` is found. */
export async function across(page: Page, stop?: string): Promise<Set<string>> {
  const grid = page.locator(".cal-grid"), found = new Set<string>();
  await grid.evaluate((e) => { e.scrollLeft = 0; });
  for (;;) {
    await page.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done))));
    for (const id of await grid.locator(".cal-column [data-id]").evaluateAll((all) => all.map((e) => (e as HTMLElement).dataset.id!))) found.add(id);
    if (stop && found.has(stop)) return found;
    const more = await grid.evaluate((e) => { const was = e.scrollLeft; e.scrollLeft += e.clientWidth / 2; return e.scrollLeft > was; });
    if (!more) return found;
  }
}
